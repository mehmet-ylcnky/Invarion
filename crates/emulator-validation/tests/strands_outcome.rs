//! Spec 05 task D3 (R8.4): study 04 D3's orchestrator with 3 Strands sub-agents as tools, each
//! with a small ledger that tops up from the orchestrator's, run once per unknown-outcome policy
//! until the orchestrator is denied. A wrapper model makes every 4th sub-agent call for real
//! (the provider bills it and logs its usage) and then fails it with a network error, and fails
//! the call after that one before sending it. strands' default retry sends failed calls again.
//! After each round a reconciler applies the provider's log. Run:
//! cargo test -p emulator-validation --test strands_outcome

use emulator_validation::ledger::{Ledgers, TopUp};
use emulator_validation::llm::{Llm, Sent, cost};
use emulator_validation::strands_plugin::{BudgetPlugin, Hold, Unknown};
use emulator_validation::{Checks, Emulator, sdk_config, setup};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use strands::agent::AgentAsToolOptions;
use strands::models::bedrock::BedrockModel;
use strands::models::streaming::{ModelStreamEvent, Usage};
use strands::models::{BaseModelConfig, BoxStream, Model, ModelRequest};
use strands::testing::{MockModel, MockTurn};
use strands::types::{ContentBlock, JsonObject, JsonValue, ToolUseBlock};
use strands::{Agent, Error, ModelNetworkError, async_trait};

const SUBS: usize = 3;
const ORCH: &str = "orchestrator";
/// µ$, as spec 03 D4.
const SUB_START: i64 = 4_000;
const TOP_UP: i64 = 3_000;
const THRESHOLD: i64 = 4_000;
const ORCH_BUDGET: i64 = 60_000;
const MAX_TOKENS: u64 = 64;
const MAX_ROUNDS: usize = 200;

/// The provider's side of one sub-agent: per failed call, in order, its bill if it ran.
type ProviderLog = Arc<Mutex<Vec<Option<i64>>>>;

/// Counts the requests sent through Bedrock, and fails some calls: every 4th call is sent
/// with the AWS SDK (billed and logged) and its reply replaced by a network error; the one after
/// it fails before anything is sent.
struct Dropping {
    inner: BedrockModel,
    sent: Arc<AtomicU64>,
    calls: Arc<AtomicU64>,
    llm: Arc<Llm>,
    fail: MockModel,
    log: ProviderLog,
}

#[async_trait]
impl Model for Dropping {
    fn stream(&self, request: ModelRequest) -> BoxStream<'static, strands::Result<ModelStreamEvent>> {
        let k = self.calls.fetch_add(1, Ordering::SeqCst);
        if k % 4 == 3 || (k.is_multiple_of(4) && k > 0) {
            let bill = if k % 4 == 3 {
                // The provider runs the call and bills it; its reply never reaches the agent.
                let text = request.messages.iter().map(|m| m.text()).collect::<Vec<_>>().join("\n");
                let llm = self.llm.clone();
                let sent = tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(llm.converse(None, &text, MAX_TOKENS)));
                match sent {
                    Ok(Sent::Reply { input_tokens, output_tokens, .. }) => Some(cost(input_tokens, output_tokens)),
                    _ => None,
                }
            } else {
                None // the connection failed before the request was sent
            };
            self.log.lock().expect("log").push(bill);
            self.fail.add_turn(MockTurn::error(|| Error::ModelNetwork(ModelNetworkError::new("reply lost: connection reset"))));
            return self.fail.stream(request);
        }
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
        for p in [Unknown::Release, Unknown::Worst, Unknown::Reconcile, Unknown::ReleaseCorrect] {
            run(&emu, p, &mut c).await;
        }
        c
    });
    drop(emu);
    checks.exit_code("strands_outcome")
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

async fn run(emu: &Emulator, p: Unknown, c: &mut Checks) {
    let tag = ["rel", "wor", "rec", "rco"][p as usize];
    let name = |check: &str| format!("D3 {p:?}: {check}");
    let config = sdk_config(emu).await;
    let l = match Ledgers::create(aws_sdk_dynamodb::Client::new(&config), &format!("{}-{tag}", emu.table())).await {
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
    let llm = Arc::new(Llm::new(aws_sdk_bedrockruntime::Client::new(&config), model_id.clone()));
    let orch_model = MockModel::new();
    if let Err(e) = orch_model.update_config(BaseModelConfig::builder().max_tokens(MAX_TOKENS).build()) {
        return c.check(&name("orchestrator model"), Err(e.to_string()));
    }
    let orch_plugin = BudgetPlugin::new(l.clone(), ORCH);
    struct Sub {
        plugin: BudgetPlugin,
        sent: Arc<AtomicU64>,
        calls: Arc<AtomicU64>,
        log: ProviderLog,
        applied: usize,
    }
    let mut subs: Vec<Sub> = (0..SUBS)
        .map(|i| Sub { plugin: BudgetPlugin::with_policies(l.clone(), tool_name(i), Hold::Worst, p), sent: Arc::default(), calls: Arc::default(), log: Arc::default(), applied: 0 })
        .collect();
    let (mut rounds, mut orch_denied, mut grants) = (0, false, 0);
    let mut errors: Vec<String> = Vec::new();
    // Reconciler: the provider's records of the failed calls, in order, against the holds the
    // plugin left (Reconcile: still reserved; ReleaseCorrect: released).
    let reconcile = |l: &Ledgers, s: &mut Sub| {
        let holds = s.plugin.take_unknown();
        let records: Vec<Option<i64>> = s.log.lock().expect("log")[s.applied..s.applied + holds.len()].to_vec();
        s.applied += holds.len();
        let (l, pk) = (l.clone(), s.plugin.ledger().to_string());
        async move {
            for (w, bill) in holds.into_iter().zip(records) {
                match (p, bill) {
                    (Unknown::Reconcile, Some(a)) => l.settle(&pk, w, a).await?,
                    (Unknown::Reconcile, None) => l.release(&pk, w).await?, // deadline: no record
                    (Unknown::ReleaseCorrect, Some(a)) => l.settle_over(&pk, 0, a).await?, // late charge
                    _ => {}
                }
            }
            Ok::<_, String>(())
        }
    };
    while rounds < MAX_ROUNDS && !orch_denied && errors.is_empty() {
        rounds += 1;
        for (i, s) in subs.iter_mut().enumerate() {
            if let Err(e) = reconcile(&l, s).await {
                errors.push(format!("round {rounds}, reconcile {}: {e}", tool_name(i)));
            }
            let topped = async {
                if l.balance(s.plugin.ledger()).await?.avail < THRESHOLD {
                    let token = format!("d3o-{}-{tag}-r{rounds}-s{i}", emu.run_id);
                    return Ok::<_, String>(l.top_up(ORCH, s.plugin.ledger(), TOP_UP, &token).await? == TopUp::Granted);
                }
                Ok(false)
            };
            match topped.await {
                Ok(g) => grants += u64::from(g),
                Err(e) => errors.push(format!("round {rounds}, top-up of {}: {e}", tool_name(i))),
            }
        }
        let mut tools = Vec::new();
        for (i, s) in subs.iter().enumerate() {
            let model = Dropping {
                inner: BedrockModel::builder().model_id(model_id.clone()).max_tokens(MAX_TOKENS).sdk_config(config.clone()).build(),
                sent: s.sent.clone(),
                calls: s.calls.clone(),
                llm: llm.clone(),
                fail: MockModel::new(),
                log: s.log.clone(),
            };
            match Agent::builder().model(model).name(tool_name(i)).description("Does one piece of work").printer(false).build() {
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
    }
    for (i, s) in subs.iter_mut().enumerate() {
        if let Err(e) = reconcile(&l, s).await {
            errors.push(format!("final reconcile {}: {e}", tool_name(i)));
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
    let (charged, reserved, total): (i64, i64, i64) = all.iter().fold((0, 0, 0), |(a, r, t), (_, b)| (a + b.spent, r + b.reserved, t + b.total()));
    // The provider's bill: every call that reported usage, plus every failed call that ran.
    let failed: Vec<Option<i64>> = subs.iter().flat_map(|s| s.log.lock().expect("log").clone()).collect();
    let ran: i64 = failed.iter().flatten().sum();
    let known: i64 = orch_plugin.stats().spent + subs.iter().map(|s| s.plugin.stats().spent - s.plugin.stats().unknown_charged).sum::<i64>();
    let billed = known + ran;
    c.check(&name("conservation, nothing left reserved"), if total == budget && reserved == 0 { Ok(format!("{} failed calls, {} of them ran", failed.len(), failed.iter().flatten().count())) } else { Err(format!("{all:?}")) });
    let text = format!("billed {billed}, charged {charged}, B {budget}");
    match p {
        Unknown::Worst => c.check(&name("worst case: the ledger charges at least the bill, within B"), if charged >= billed && billed <= budget { Ok(text) } else { Err(text) }),
        Unknown::Reconcile => c.check(&name("reconcile: the ledger charges exactly the bill, within B"), if charged == billed && billed <= budget { Ok(text) } else { Err(text) }),
        Unknown::Release => c.check(&name("release: the ledger charges less than the bill"), if charged < billed { Ok(text) } else { Err(text) }),
        Unknown::ReleaseCorrect => c.check(&name("release then correct: the ledger ends charging exactly the bill"), if charged == billed { Ok(text) } else { Err(text) }),
    }
    c.check(&name("every call either reported usage or failed; model calls sent through Bedrock + failed calls = reservations"), {
        let rows: Vec<_> = subs.iter().map(|s| (s.plugin.ledger().to_string(), s.sent.load(Ordering::SeqCst), s.log.lock().expect("log").len() as u64, s.plugin.stats().reservations)).collect();
        if rows.iter().all(|(_, sent, failed, res)| sent + failed == *res) && rows.iter().any(|(_, _, f, _)| *f > 0) { Ok(format!("(agent, sent, failed, reservations) {rows:?}")) } else { Err(format!("{rows:?}")) }
    });
}
