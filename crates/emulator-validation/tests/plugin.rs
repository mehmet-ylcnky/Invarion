//! Spec 01 task D6: the Strands budget plugin against the emulator's DynamoDB, with
//! strands' MockModel scripting the usage of each call, so every settle rule is
//! checked exactly and "no request sent" is observed through the model's request log.
//! Run: cargo test -p emulator-validation --test plugin

use emulator_validation::ledger::{Balance, Ledgers};
use emulator_validation::llm::cost;
use emulator_validation::strands_plugin::BudgetPlugin;
use emulator_validation::{Checks, Emulator, sdk_config, setup};
use std::process::ExitCode;
use strands::models::streaming::Usage;
use strands::models::{BaseModelConfig, Model};
use strands::testing::{MockModel, MockTurn};
use strands::types::StopReason;
use strands::{Agent, Error};

type R = Result<String, String>;
const START: i64 = 1_000_000;
const MAX_TOKENS: u64 = 64;

fn main() -> ExitCode {
    let (emu, rt) = match setup() {
        Ok(x) => x,
        Err(e) => {
            println!("FAIL setup: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("emulator at {}, table {}", emu.endpoint, emu.table());
    let checks = rt.block_on(run(&emu));
    drop(emu);
    checks.exit_code("plugin")
}

/// An agent on a MockModel with `turns` and max_tokens 64, its plugin bound to ledger `pk`.
async fn agent(l: &Ledgers, pk: &str, start: i64, turns: Vec<MockTurn>) -> Result<(Agent, MockModel, BudgetPlugin), String> {
    l.open(pk, start).await?;
    let model = MockModel::from_turns(turns);
    model.update_config(BaseModelConfig::builder().max_tokens(MAX_TOKENS).build()).map_err(|e| e.to_string())?;
    let agent = Agent::builder().model(model.clone()).printer(false).build().map_err(|e| e.to_string())?;
    let plugin = BudgetPlugin::new(l.clone(), pk);
    plugin.attach(&agent);
    Ok((agent, model, plugin))
}

fn usage(input: u64, output: u64) -> Usage {
    Usage::new(input, output, input + output)
}

/// The ledger matches what the plugin settled, nothing stays reserved, and every
/// request the model received was reserved first.
async fn consistent(l: &Ledgers, plugin: &BudgetPlugin, model: &MockModel, start: i64) -> R {
    let b = l.balance(plugin.ledger()).await?;
    let st = plugin.stats();
    let sent = model.requests().len() as u64;
    let want = Balance { avail: start - st.spent, reserved: 0, spent: st.spent };
    if b == want && sent == st.reservations {
        Ok(format!("{b:?}, requests {sent} = reservations, {st:?}"))
    } else {
        Err(format!("{b:?} vs {want:?}, requests {sent}, {st:?}"))
    }
}

async fn run(emu: &Emulator) -> Checks {
    let mut c = Checks::default();
    let client = aws_sdk_dynamodb::Client::new(&sdk_config(emu).await);
    let l = match Ledgers::create(client, &emu.table()).await {
        Ok(l) => l,
        Err(e) => {
            c.check("D6 create table", Err(e));
            return c;
        }
    };

    c.check("D6 two calls settle at the reported usage", async {
        let turns = vec![MockTurn::text("one").with_usage(usage(100, 20)), MockTurn::text("two").with_usage(usage(150, 30))];
        let (mut a, m, p) = agent(&l, "normal", START, turns).await?;
        a.invoke("first").await.map_err(|e| e.to_string())?;
        a.invoke("second").await.map_err(|e| e.to_string())?;
        let st = p.stats();
        if st.settled_usage != 2 || st.spent != cost(100, 20) + cost(150, 30) {
            return R::Err(format!("{st:?}"));
        }
        consistent(&l, &p, &m, START).await
    }.await);

    c.check("D6 denied reservation: no request sent, invocation fails, ledger unchanged", async {
        let (mut a, m, p) = agent(&l, "poor", 10, vec![MockTurn::text("never").with_usage(usage(1, 1))]).await?;
        let result = a.invoke("hi").await;
        let b = l.balance("poor").await?;
        let st = p.stats();
        let ok = m.requests().is_empty()
            && result.as_ref().is_err_and(|e| e.to_string().contains("budget denied"))
            && st.denials == 1
            && b == (Balance { avail: 10, reserved: 0, spent: 0 });
        let d = format!("requests {}, {:?}, {b:?}, {st:?}", m.requests().len(), result.map(|r| r.to_string()).map_err(|e| e.to_string()));
        if ok { R::Ok(d) } else { R::Err(d) }
    }.await);

    c.check("D6 output cut at max_tokens: settled at the partial message's usage", async {
        let turn = MockTurn::text("cut").with_stop_reason(StopReason::MaxTokens).with_usage(usage(100, MAX_TOKENS));
        let (mut a, m, p) = agent(&l, "cut", START, vec![turn]).await?;
        let result = a.invoke("hi").await;
        let st = p.stats();
        if !matches!(result, Err(Error::MaxTokens(_))) || st.settled_partial != 1 || st.spent != cost(100, MAX_TOKENS) {
            return R::Err(format!("{:?}, {st:?}", result.map(|r| r.to_string())));
        }
        consistent(&l, &p, &m, START).await
    }.await);

    c.check("D6 failed call: settled at the worst case", async {
        let turn = MockTurn::error(|| Error::other("provider failed"));
        let (mut a, m, p) = agent(&l, "failing", START, vec![turn]).await?;
        let result = a.invoke("hi").await;
        let st = p.stats();
        if result.is_ok() || st.settled_worst_case == 0 || st.settled_worst_case != st.reservations {
            return R::Err(format!("{:?}, {st:?}", result.map(|r| r.to_string())));
        }
        consistent(&l, &p, &m, START).await
    }.await);

    c.check("D6 usage above the bound: reported, settled at the worst case", async {
        let turn = MockTurn::text("huge").with_usage(usage(10_000_000, 20));
        let (mut a, m, p) = agent(&l, "violation", START, vec![turn]).await?;
        let _ = a.invoke("hi").await;
        let st = p.stats();
        if st.violations != 1 || st.spent == cost(10_000_000, 20) {
            return R::Err(format!("{st:?}"));
        }
        consistent(&l, &p, &m, START).await
    }.await);

    c.check("D6 model without max_tokens: refused, no request sent", async {
        l.open("unbounded", START).await?;
        let model = MockModel::from_turns([MockTurn::text("never")]);
        let mut a = Agent::builder().model(model.clone()).printer(false).build().map_err(|e| e.to_string())?;
        let p = BudgetPlugin::new(l.clone(), "unbounded");
        p.attach(&a);
        let result = a.invoke("hi").await;
        let b = l.balance("unbounded").await?;
        let ok = model.requests().is_empty() && result.is_err() && b.spent == 0 && b.reserved == 0;
        let d = format!("requests {}, {:?}, {b:?}", model.requests().len(), result.map(|r| r.to_string()).map_err(|e| e.to_string()));
        if ok { R::Ok(d) } else { R::Err(d) }
    }.await);
    c
}
