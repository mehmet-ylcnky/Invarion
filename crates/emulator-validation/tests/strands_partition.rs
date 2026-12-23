//! Spec 02 task D4 (R8.4): spec 01 D7's orchestrator with 3 sub-agents as tools, where each
//! sub-agent starts with a small ledger and tops up from the orchestrator's ledger through
//! `PartitionedLedger`. Sub-agent 1 is cut off from the orchestrator's ledger for the middle
//! rounds: it keeps answering on its own ledger, is denied rather than overspending when that
//! runs low, and tops up again after heal. Run: cargo test -p emulator-validation --test strands_partition
//!
//! Models as in spec 01 D7: sub-agents use the Strands Bedrock provider against the emulator;
//! the orchestrator uses strands' MockModel, scripted to call all three sub-agents each round.
//! A sub-agent's top-up step runs before each round, in its own client (worker and ledger are
//! co-located, R2.2); the budget plugin admits and settles on the sub-agent's own ledger.

use emulator_validation::ledger::{Ledgers, TopUp};
use emulator_validation::partition::{Partition, PartitionedLedger, is_timeout};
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
const ORCH: &str = "orchestrator";
/// µ$. A sub-agent call reserves about $0.002 and costs about $0.0006.
const SUB_START: i64 = 4_000;
const TOP_UP: i64 = 3_000;
/// A sub-agent asks for a top-up below this balance (about two worst cases, R3.3).
const THRESHOLD: i64 = 4_000;
/// Pays the orchestrator's own calls (≈ 2,460 per round) and the top-ups.
const ORCH_BUDGET: i64 = 150_000;
const MAX_TOKENS: u64 = 64;
const CUT: usize = 1;
const ROUNDS_BEFORE: usize = 3;
const ROUNDS_CUT: usize = 15;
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
    view: PartitionedLedger,
    sent: Arc<AtomicU64>,
    grants: u64,
    replays_granted: u64,
    blocked: u64,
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
    checks.exit_code("strands_partition")
}

fn tool_name(i: usize) -> String {
    format!("worker_{i}")
}

/// One orchestrator round: call every sub-agent, then answer (as spec 01 D7).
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

/// The sub-agent's top-up step: below the threshold, ask the orchestrator's ledger, sending a
/// granted request again with the same token, as a client retry would (spec 01 R8.5).
async fn maybe_top_up(l: &Ledgers, s: &mut Sub, token: String) -> Result<(), String> {
    if l.balance(s.plugin.ledger()).await?.avail >= THRESHOLD {
        return Ok(());
    }
    match s.view.top_up(ORCH, s.plugin.ledger(), TOP_UP, &token).await {
        Err(e) if is_timeout(&e) => s.blocked += 1,
        Err(e) => return Err(e),
        Ok(TopUp::SourceShort) => {}
        Ok(TopUp::Granted) => {
            s.grants += 1;
            let replay = s.view.top_up(ORCH, s.plugin.ledger(), TOP_UP, &token).await?;
            s.replays_granted += u64::from(replay == TopUp::Granted);
        }
    }
    Ok(())
}

/// What sub-agent `CUT` did in the cut rounds.
#[derive(Debug, Default)]
struct CutPhase {
    sent: u64,
    denials: u64,
    grants: u64,
    total_change: i64,
}

async fn run(emu: &Emulator) -> Checks {
    let mut c = Checks::default();
    let config = sdk_config(emu).await;
    let l = match Ledgers::create(aws_sdk_dynamodb::Client::new(&config), &emu.table()).await {
        Ok(l) => l,
        Err(e) => {
            c.check("D4 create table", Err(e));
            return c;
        }
    };
    let opened = async {
        l.open(ORCH, ORCH_BUDGET).await?;
        for i in 0..SUBS {
            l.open(&tool_name(i), SUB_START).await?;
        }
        R::Ok(format!("{ORCH} {ORCH_BUDGET}, {SUBS} sub-agents {SUB_START} each, top-ups of {TOP_UP}"))
    }
    .await;
    let ok = opened.is_ok();
    c.check("D4 open ledgers", opened);
    if !ok {
        return c;
    }

    let model_id = std::env::var("BEDROCK_MODEL_ID").unwrap_or_else(|_| "us.amazon.nova-micro-v1:0".into());
    let orch_model = MockModel::new();
    if let Err(e) = orch_model.update_config(BaseModelConfig::builder().max_tokens(MAX_TOKENS).build()) {
        c.check("D4 orchestrator model", Err(e.to_string()));
        return c;
    }
    let p = Partition::new(SUBS);
    let orch_plugin = BudgetPlugin::new(l.clone(), ORCH);
    let mut subs: Vec<Sub> = (0..SUBS)
        .map(|i| Sub {
            plugin: BudgetPlugin::new(l.clone(), tool_name(i)),
            view: PartitionedLedger::new(l.clone(), p.clone(), i, ORCH),
            sent: Arc::default(),
            grants: 0,
            replays_granted: 0,
            blocked: 0,
        })
        .collect();

    let mut rounds = 0;
    let mut orch_denied = false;
    let mut errors: Vec<String> = Vec::new();
    let mut cut = CutPhase::default();
    let mut at_cut = (0, 0, 0, 0);
    let mut grants_after_heal = None;
    while rounds < MAX_ROUNDS && !orch_denied && errors.is_empty() {
        rounds += 1;
        let s = &subs[CUT];
        if rounds == ROUNDS_BEFORE + 1 {
            p.cut(CUT);
            let total = l.balance(s.plugin.ledger()).await.map_or(-1, |b| b.total());
            at_cut = (s.sent.load(Ordering::SeqCst), s.plugin.stats().denials, s.grants, total);
        }
        if rounds == ROUNDS_BEFORE + ROUNDS_CUT + 1 {
            let total = l.balance(s.plugin.ledger()).await.map_or(-1, |b| b.total());
            cut = CutPhase {
                sent: s.sent.load(Ordering::SeqCst) - at_cut.0,
                denials: s.plugin.stats().denials - at_cut.1,
                grants: s.grants - at_cut.2,
                total_change: total - at_cut.3,
            };
            p.heal(CUT);
            grants_after_heal = Some(s.grants);
        }
        for (i, s) in subs.iter_mut().enumerate() {
            if let Err(e) = maybe_top_up(&l, s, format!("d4-{}-r{rounds}-s{i}", emu.run_id)).await {
                errors.push(format!("round {rounds}, top-up of {}: {e}", tool_name(i)));
            }
        }
        let mut tools = Vec::new();
        for (i, s) in subs.iter().enumerate() {
            let model = Counting {
                inner: BedrockModel::builder().model_id(model_id.clone()).max_tokens(MAX_TOKENS).sdk_config(config.clone()).build(),
                sent: s.sent.clone(),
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
    c.check("D4 rounds ran without errors until the orchestrator was denied", if errors.is_empty() && orch_denied && rounds > ROUNDS_BEFORE + ROUNDS_CUT {
        Ok(format!("{rounds} rounds: {ROUNDS_BEFORE} before, {ROUNDS_CUT} with {} cut off, the rest healed", tool_name(CUT)))
    } else {
        Err(format!("{rounds} rounds, orchestrator denied {orch_denied}, errors {errors:?}"))
    });

    let s = &subs[CUT];
    c.check("D4 the cut-off sub-agent keeps working on its own ledger, then is denied instead of overspending", if cut.sent > 0 && cut.denials > 0 && cut.grants == 0 && cut.total_change == 0 && s.blocked > 0 {
        Ok(format!("{} model calls and {} denials while cut; {} top-ups blocked, none sent; its ledger's total did not change", cut.sent, cut.denials, s.blocked))
    } else {
        Err(format!("{cut:?}, top-ups blocked {}", s.blocked))
    });
    let after = grants_after_heal.map_or(0, |g| s.grants - g);
    c.check("D4 top-ups resume after heal", if after > 0 { Ok(format!("{after} top-ups of {} after heal", tool_name(CUT))) } else { Err(format!("grants {}, at heal {grants_after_heal:?}", s.grants)) });
    c.check("D4 each top-up applied once although sent twice", {
        let rows: Vec<_> = subs.iter().map(|s| (s.plugin.ledger().to_string(), s.grants, s.replays_granted)).collect();
        if rows.iter().all(|(_, g, r)| g == r) && rows.iter().any(|(_, g, _)| *g > 0) { Ok(format!("(ledger, grants, replays deduplicated) {rows:?}")) } else { Err(format!("{rows:?}")) }
    });

    let all = match l.all().await {
        Ok(a) => a,
        Err(e) => {
            c.check("D4 scan", Err(e));
            return c;
        }
    };
    let budget = ORCH_BUDGET + SUB_START * SUBS as i64;
    let reserved: i64 = all.iter().map(|(_, b)| b.reserved).sum();
    let spent: i64 = all.iter().map(|(_, b)| b.spent).sum();
    let total: i64 = all.iter().map(|(_, b)| b.total()).sum();
    c.check("D4 no overshoot: Σ spent + Σ reserved ≤ B, nothing left reserved, every avail ≥ 0", if spent + reserved <= budget && reserved == 0 && all.iter().all(|(_, b)| b.avail >= 0) {
        Ok(format!("spent {spent} of {budget}"))
    } else {
        Err(format!("{all:?}, B {budget}"))
    });
    let granted: i64 = subs.iter().map(|s| s.grants as i64).sum::<i64>() * TOP_UP;
    c.check("D4 conservation: the ledgers hold B, each sub-agent its start plus its top-ups", {
        let start = |pk: &str| match subs.iter().find(|s| s.plugin.ledger() == pk) {
            Some(s) => SUB_START + s.grants as i64 * TOP_UP,
            None => ORCH_BUDGET - granted,
        };
        if total == budget && all.iter().all(|(pk, b)| b.total() == start(pk)) { Ok(format!("{all:?}")) } else { Err(format!("{all:?}, total {total}")) }
    });
    let plugins: Vec<&BudgetPlugin> = std::iter::once(&orch_plugin).chain(subs.iter().map(|s| &s.plugin)).collect();
    c.check("D4 each agent's spend is on its own ledger (ledger spent = its plugin's settled total)", {
        let mismatch: Vec<_> = plugins
            .iter()
            .filter_map(|p| {
                let on_ledger = all.iter().find(|(pk, _)| pk == p.ledger()).map_or(-1, |(_, b)| b.spent);
                (on_ledger != p.stats().spent).then(|| format!("{}: ledger {on_ledger}, plugin {}", p.ledger(), p.stats().spent))
            })
            .collect();
        if mismatch.is_empty() { Ok(format!("{} ledgers", all.len())) } else { Err(format!("{mismatch:?}")) }
    });
    c.check("D4 model calls sent = successful reservations, per agent", {
        let mut rows = vec![(ORCH.to_string(), orch_model.requests().len() as u64, orch_plugin.stats().reservations)];
        rows.extend(subs.iter().map(|s| (s.plugin.ledger().to_string(), s.sent.load(Ordering::SeqCst), s.plugin.stats().reservations)));
        if rows.iter().all(|(_, sent, res)| sent == res) { Ok(format!("{rows:?}")) } else { Err(format!("{rows:?}")) }
    });
    c.check("D4 usage within bounds: no violations, every call settled", {
        let st: Vec<_> = plugins.iter().map(|p| (p.ledger().to_string(), p.stats())).collect();
        let ok = st.iter().all(|(_, s)| s.violations == 0 && s.reservations == s.settled_usage + s.settled_partial + s.settled_worst_case);
        if ok { Ok(format!("{} agents", st.len())) } else { Err(format!("{st:?}")) }
    });
    c
}
