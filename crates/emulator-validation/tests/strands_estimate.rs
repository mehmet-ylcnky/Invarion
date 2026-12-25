//! Spec 04 task D3 (R8.4): spec 03 D4's orchestrator with 3 Strands sub-agents as tools, each
//! with a small ledger that tops up from the orchestrator's. It runs twice, each time until the
//! orchestrator is denied: once with every budget plugin holding the worst case, once holding
//! nothing (Agensh's rule). Run: cargo test -p emulator-validation --test strands_estimate

use emulator_validation::ledger::{Ledgers, TopUp};
use emulator_validation::strands_plugin::{BudgetPlugin, Hold};
use emulator_validation::{Checks, Emulator, sdk_config, setup};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use strands::agent::AgentAsToolOptions;
use strands::models::bedrock::BedrockModel;
use strands::models::streaming::{ModelStreamEvent, Usage};
use strands::models::{BaseModelConfig, BoxStream, Model, ModelRequest};
use strands::testing::{MockModel, MockTurn};
use strands::types::{ContentBlock, JsonObject, JsonValue, ToolUseBlock};
use strands::{Agent, async_trait};

const SUBS: usize = 3;
const ORCH: &str = "orchestrator";
/// µ$, as spec 03 D4.
const SUB_START: i64 = 4_000;
const TOP_UP: i64 = 3_000;
const THRESHOLD: i64 = 4_000;
const ORCH_BUDGET: i64 = 60_000;
const MAX_TOKENS: u64 = 64;
const MAX_ROUNDS: usize = 200;

/// Counts the requests a model is asked to send, independently of the plugin.
struct Counting {
    inner: BedrockModel,
    sent: Arc<AtomicU64>,
}

#[async_trait]
impl Model for Counting {
    fn stream(&self, request: ModelRequest) -> BoxStream<'static, strands::Result<ModelStreamEvent>> {
        self.sent.fetch_add(1, Ordering::SeqCst);
        self.inner.stream(request)
    }

    fn get_config(&self) -> BaseModelConfig {
        self.inner.get_config()
    }

    fn update_config(&self, config: BaseModelConfig) -> strands::Result<()> {
        self.inner.update_config(config)
    }
}

fn main() -> ExitCode {
    let (emu, rt) = match setup() {
        Ok(x) => x,
        Err(e) => {
            println!("FAIL setup: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("emulator at {}, table {}", emu.endpoint, emu.table());
    let checks = rt.block_on(async {
        let mut c = Checks::default();
        for hold in [Hold::Worst, Hold::Nothing] {
            run(&emu, hold, &mut c).await;
        }
        c
    });
    drop(emu);
    checks.exit_code("strands_estimate")
}

fn tool_name(i: usize) -> String {
    format!("worker_{i}")
}

/// One orchestrator round: call every sub-agent, then answer.
fn round_turns(round: usize) -> [MockTurn; 2] {
    let calls = (0..SUBS).map(|i| {
        let mut input = JsonObject::new();
        input.insert("input".into(), JsonValue::String(format!("Round {round}: reply with one short sentence.")));
        ContentBlock::from(ToolUseBlock::new(tool_name(i), format!("r{round}-c{i}"), JsonValue::Object(input)))
    });
    [
        MockTurn::content(calls.collect::<Vec<_>>()).with_usage(Usage::new(120, 40, 160)),
        MockTurn::text(format!("round {round} done")).with_usage(Usage::new(400, 20, 420)),
    ]
}

async fn run(emu: &Emulator, hold: Hold, c: &mut Checks) {
    let tag = if hold == Hold::Worst { "worst case" } else { "nothing" };
    let name = |check: &str| format!("D3 hold {tag}: {check}");
    let config = sdk_config(emu).await;
    let l = match Ledgers::create(aws_sdk_dynamodb::Client::new(&config), &format!("{}-{}", emu.table(), if hold == Hold::Worst { "w" } else { "n" })).await {
        Ok(l) => l,
        Err(e) => return c.check(&name("create table"), Err(e)),
    };
    let opened = async {
        l.open(ORCH, ORCH_BUDGET).await?;
        for i in 0..SUBS {
            l.open(&tool_name(i), SUB_START).await?;
        }
        Ok::<_, String>(())
    };
    if let Err(e) = opened.await {
        return c.check(&name("open ledgers"), Err(e));
    }
    let model_id = std::env::var("BEDROCK_MODEL_ID").unwrap_or_else(|_| "us.amazon.nova-micro-v1:0".into());
    let orch_model = MockModel::new();
    if let Err(e) = orch_model.update_config(BaseModelConfig::builder().max_tokens(MAX_TOKENS).build()) {
        return c.check(&name("orchestrator model"), Err(e.to_string()));
    }
    let orch_plugin = BudgetPlugin::with_hold(l.clone(), ORCH, hold);
    let subs: Vec<(BudgetPlugin, Arc<AtomicU64>)> = (0..SUBS).map(|i| (BudgetPlugin::with_hold(l.clone(), tool_name(i), hold), Arc::default())).collect();
    let (mut rounds, mut orch_denied, mut grants) = (0, false, 0);
    let mut errors: Vec<String> = Vec::new();
    while rounds < MAX_ROUNDS && !orch_denied && errors.is_empty() {
        rounds += 1;
        for (i, (p, _)) in subs.iter().enumerate() {
            let topped = async {
                if l.balance(p.ledger()).await?.avail < THRESHOLD {
                    let token = format!("d3e-{}-{}-r{rounds}-s{i}", emu.run_id, if hold == Hold::Worst { "w" } else { "n" });
                    return Ok::<_, String>(l.top_up(ORCH, p.ledger(), TOP_UP, &token).await? == TopUp::Granted);
                }
                Ok(false)
            };
            match topped.await {
                Ok(g) => grants += u64::from(g),
                Err(e) => errors.push(format!("round {rounds}, top-up of {}: {e}", tool_name(i))),
            }
        }
        let mut tools = Vec::new();
        for (i, (p, sent)) in subs.iter().enumerate() {
            let model = Counting {
                inner: BedrockModel::builder().model_id(model_id.clone()).max_tokens(MAX_TOKENS).sdk_config(config.clone()).build(),
                sent: sent.clone(),
            };
            match Agent::builder().model(model).name(tool_name(i)).description("Does one piece of work").printer(false).build() {
                Ok(agent) => {
                    p.attach(&agent);
                    tools.push(agent.as_tool(AgentAsToolOptions::default()));
                }
                Err(e) => errors.push(e.to_string()),
            }
        }
        for t in round_turns(rounds) {
            orch_model.add_turn(t);
        }
        let mut orch = match Agent::builder().model(orch_model.clone()).tools(tools).printer(false).build() {
            Ok(a) => a,
            Err(e) => {
                errors.push(e.to_string());
                break;
            }
        };
        orch_plugin.attach(&orch);
        match orch.invoke("Delegate this round's work to every worker.").await {
            Ok(_) => {}
            Err(e) if e.to_string().contains("budget denied") => orch_denied = true,
            Err(e) => errors.push(format!("round {rounds}: {e}")),
        }
    }
    c.check(&name("rounds ran without errors until the orchestrator was denied"), if errors.is_empty() && orch_denied {
        Ok(format!("{rounds} rounds, {grants} top-ups"))
    } else {
        Err(format!("{rounds} rounds, denied {orch_denied}, errors {errors:?}"))
    });
    let all = match l.all().await {
        Ok(a) => a,
        Err(e) => return c.check(&name("scan"), Err(e)),
    };
    let budget = ORCH_BUDGET + SUB_START * SUBS as i64;
    let (spent, reserved, total): (i64, i64, i64) = all.iter().fold((0, 0, 0), |(a, r, t), (_, b)| (a + b.spent, r + b.reserved, t + b.total()));
    c.check(&name("conservation, nothing left reserved"), if total == budget && reserved == 0 { Ok(format!("spent {spent} of {budget}")) } else { Err(format!("{all:?}")) });
    let plugins: Vec<&BudgetPlugin> = std::iter::once(&orch_plugin).chain(subs.iter().map(|(p, _)| p)).collect();
    // Each agent has one call in flight at a time, so its ledger can be overdrawn by at most
    // its most expensive call.
    let overdrawn: Vec<(String, i64, i64)> = all
        .iter()
        .filter(|(_, b)| b.avail < 0)
        .map(|(pk, b)| (pk.clone(), -b.avail, plugins.iter().find(|p| p.ledger() == pk).map_or(0, |p| p.stats().max_settled)))
        .collect();
    match hold {
        Hold::Worst => c.check(&name("no overshoot, no ledger overdrawn"), if spent <= budget && overdrawn.is_empty() { Ok(format!("spent {spent} of {budget}")) } else { Err(format!("{overdrawn:?}")) }),
        Hold::Nothing => c.check(&name("ledgers are overdrawn, each by at most one call of its agent"), if !overdrawn.is_empty() && overdrawn.iter().all(|(_, o, max)| o <= max) {
            Ok(format!("(ledger, overdraft, largest call) {overdrawn:?}; team overshoot {} µ$", (spent - budget).max(0)))
        } else {
            Err(format!("(ledger, overdraft, largest call) {overdrawn:?}"))
        }),
    }
    c.check(&name("each agent's spend is on its own ledger"), {
        let bad: Vec<_> = plugins.iter().filter(|p| all.iter().find(|(pk, _)| pk == p.ledger()).map_or(-1, |(_, b)| b.spent) != p.stats().spent).map(|p| p.ledger().to_string()).collect();
        if bad.is_empty() { Ok(format!("{} ledgers", all.len())) } else { Err(format!("{bad:?}")) }
    });
    c.check(&name("model calls sent = successful reservations, per agent"), {
        let mut rows = vec![(ORCH.to_string(), orch_model.requests().len() as u64, orch_plugin.stats().reservations)];
        rows.extend(subs.iter().map(|(p, s)| (p.ledger().to_string(), s.load(Ordering::SeqCst), p.stats().reservations)));
        if rows.iter().all(|(_, a, b)| a == b) { Ok(format!("{rows:?}")) } else { Err(format!("{rows:?}")) }
    });
}
