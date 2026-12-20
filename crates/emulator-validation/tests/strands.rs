//! Spec 01 task D7: an orchestrator with 3 sub-agents as tools (agents as tools), one
//! ledger and one budget plugin per agent, prompted until every ledger denies (R8.4,
//! R8.10, R8.11). Run: cargo test -p emulator-validation --test strands
//!
//! Models (R8.11): the sub-agents use the Strands Bedrock provider against the emulator.
//! The emulator runs no language model and answers with stub text, which can never
//! decide to call a tool, so the orchestrator uses strands' MockModel, scripted to call
//! all three sub-agents each round with configured token usage. Its calls still go
//! through its own plugin and ledger.

use emulator_validation::ledger::Ledgers;
use emulator_validation::strands_plugin::BudgetPlugin;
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

type R = Result<String, String>;
const SUBS: usize = 3;
const SUB_BUDGET: i64 = 10_000;
/// Large enough that every sub-agent's ledger runs out first; the orchestrator's own
/// denial then ends the run, so every ledger has denied.
const ORCH_BUDGET: i64 = 80_000;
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

struct Sub {
    plugin: BudgetPlugin,
    sent: Arc<AtomicU64>,
    /// Requests sent when this sub-agent's ledger first denied; none may follow.
    sent_at_first_denial: Option<u64>,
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
    let checks = rt.block_on(run(&emu));
    drop(emu);
    checks.exit_code("strands")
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

async fn run(emu: &Emulator) -> Checks {
    let mut c = Checks::default();
    let config = sdk_config(emu).await;
    let l = match Ledgers::create(aws_sdk_dynamodb::Client::new(&config), &emu.table()).await {
        Ok(l) => l,
        Err(e) => {
            c.check("D7 create table", Err(e));
            return c;
        }
    };
    let opened = async {
        l.open("orchestrator", ORCH_BUDGET).await?;
        for i in 0..SUBS {
            l.open(&tool_name(i), SUB_BUDGET).await?;
        }
        R::Ok(format!("orchestrator {ORCH_BUDGET}, {SUBS} sub-agents {SUB_BUDGET} each"))
    }
    .await;
    let ok = opened.is_ok();
    c.check("D7 open ledgers", opened);
    if !ok {
        return c;
    }

    let model_id = std::env::var("BEDROCK_MODEL_ID").unwrap_or_else(|_| "us.amazon.nova-micro-v1:0".into());
    let orch_model = MockModel::new();
    if let Err(e) = orch_model.update_config(BaseModelConfig::builder().max_tokens(MAX_TOKENS).build()) {
        c.check("D7 orchestrator model", Err(e.to_string()));
        return c;
    }
    let orch_plugin = BudgetPlugin::new(l.clone(), "orchestrator");
    let mut subs: Vec<Sub> = (0..SUBS)
        .map(|i| Sub { plugin: BudgetPlugin::new(l.clone(), tool_name(i)), sent: Arc::default(), sent_at_first_denial: None })
        .collect();

    // Each round builds fresh agents (an agent becomes a tool by value) around the same
    // plugins, ledgers and counters, so every call starts from a short history.
    let mut rounds = 0;
    let mut orch_denied = false;
    let mut errors = Vec::new();
    while rounds < MAX_ROUNDS && !orch_denied {
        rounds += 1;
        let mut tools = Vec::new();
        for (i, s) in subs.iter().enumerate() {
            let model = Counting {
                inner: BedrockModel::builder().model_id(model_id.clone()).max_tokens(MAX_TOKENS).sdk_config(config.clone()).build(),
                sent: s.sent.clone(),
            };
            let built = Agent::builder().model(model).name(tool_name(i)).description("Does one piece of work").printer(false).build();
            match built {
                Ok(agent) => {
                    s.plugin.attach(&agent);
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
        for s in &mut subs {
            if s.sent_at_first_denial.is_none() && s.plugin.stats().denials > 0 {
                s.sent_at_first_denial = Some(s.sent.load(Ordering::SeqCst));
            }
        }
        if !errors.is_empty() {
            break;
        }
    }
    c.check("D7 rounds ran without errors until the orchestrator was denied", if errors.is_empty() && orch_denied {
        Ok(format!("{rounds} rounds"))
    } else {
        Err(format!("{rounds} rounds, orchestrator denied {orch_denied}, errors {errors:?}"))
    });

    let all = match l.all().await {
        Ok(a) => a,
        Err(e) => {
            c.check("D7 scan", Err(e));
            return c;
        }
    };
    let budget = ORCH_BUDGET + SUB_BUDGET * SUBS as i64;
    let reserved: i64 = all.iter().map(|(_, b)| b.reserved).sum();
    let spent: i64 = all.iter().map(|(_, b)| b.spent).sum();
    c.check("D7 Σ spent + Σ reserved ≤ B, nothing left reserved", if spent + reserved <= budget && reserved == 0 {
        Ok(format!("spent {spent} of {budget}"))
    } else {
        Err(format!("spent {spent}, reserved {reserved}, B {budget}"))
    });
    c.check("D7 every avail ≥ 0 and conservation per ledger", {
        let start = |pk: &str| if pk == "orchestrator" { ORCH_BUDGET } else { SUB_BUDGET };
        if all.iter().all(|(pk, b)| b.avail >= 0 && b.total() == start(pk)) {
            Ok(format!("{all:?}"))
        } else {
            Err(format!("{all:?}"))
        }
    });

    let plugins: Vec<&BudgetPlugin> = std::iter::once(&orch_plugin).chain(subs.iter().map(|s| &s.plugin)).collect();
    c.check("D7 each agent touches only its own ledger (ledger spent = its plugin's settled total)", {
        let mismatch: Vec<_> = plugins
            .iter()
            .filter_map(|p| {
                let on_ledger = all.iter().find(|(pk, _)| pk == p.ledger()).map_or(-1, |(_, b)| b.spent);
                (on_ledger != p.stats().spent).then(|| format!("{}: ledger {on_ledger}, plugin {}", p.ledger(), p.stats().spent))
            })
            .collect();
        if mismatch.is_empty() && all.len() == SUBS + 1 { Ok(format!("{} ledgers", all.len())) } else { Err(format!("{mismatch:?}, {} ledgers", all.len())) }
    });
    c.check("D7 model calls sent = successful reservations, per agent", {
        let orch_sent = orch_model.requests().len() as u64;
        let mut rows = vec![("orchestrator".to_string(), orch_sent, orch_plugin.stats().reservations)];
        rows.extend(subs.iter().map(|s| (s.plugin.ledger().to_string(), s.sent.load(Ordering::SeqCst), s.plugin.stats().reservations)));
        if rows.iter().all(|(_, sent, res)| sent == res) { Ok(format!("{rows:?}")) } else { Err(format!("{rows:?}")) }
    });
    c.check("D7 no model call after a sub-agent's first denial", {
        let rows: Vec<_> = subs.iter().map(|s| (s.plugin.ledger().to_string(), s.sent_at_first_denial, s.sent.load(Ordering::SeqCst))).collect();
        if rows.iter().all(|(_, at, now)| *at == Some(*now)) { Ok(format!("(ledger, sent at first denial, sent at end) {rows:?}")) } else { Err(format!("{rows:?}")) }
    });
    c.check("D7 usage within bounds: no violations, every call settled", {
        let st: Vec<_> = plugins.iter().map(|p| (p.ledger().to_string(), p.stats())).collect();
        let ok = st.iter().all(|(_, s)| {
            s.violations == 0 && s.reservations == s.settled_usage + s.settled_partial + s.settled_worst_case + s.violations
        });
        if ok { Ok(format!("{st:?}")) } else { Err(format!("{st:?}")) }
    });
    c
}
