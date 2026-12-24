//! Spec 03 task D4 (R8.5): spec 02 D4's orchestrator with 3 Strands sub-agents as tools, each
//! with a small ledger that tops up from the orchestrator's. After round `CRASH_AFTER`,
//! sub-agent 1 is killed: it is never called again. The orchestrator revokes its ledger (sent
//! twice), gets its balance back and reuses it for the other two, until it is denied.
//! The kill falls between rounds; calls in flight at a crash are charged in `tests/reclaim.rs`.
//! Run: cargo test -p emulator-validation --test strands_reclaim

use emulator_validation::ledger::{Ledgers, Revoked, TopUp};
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
/// µ$, as spec 02 D4. A sub-agent call reserves about $0.002 and costs about $0.0006.
const SUB_START: i64 = 4_000;
const TOP_UP: i64 = 3_000;
const THRESHOLD: i64 = 4_000;
const ORCH_BUDGET: i64 = 60_000;
const MAX_TOKENS: u64 = 64;
const KILLED: usize = 1;
const CRASH_AFTER: usize = 3;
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
    grants: u64,
    replays_granted: u64,
    alive: bool,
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
    checks.exit_code("strands_reclaim")
}

fn tool_name(i: usize) -> String {
    format!("worker_{i}")
}

/// One orchestrator round: call every live sub-agent, then answer.
fn round_turns(round: usize, live: &[usize]) -> [MockTurn; 2] {
    let calls = live.iter().map(|&i| {
        let mut input = JsonObject::new();
        input.insert("input".into(), JsonValue::String(format!("Round {round}: reply with one short sentence.")));
        ContentBlock::from(ToolUseBlock::new(tool_name(i), format!("r{round}-c{i}"), JsonValue::Object(input)))
    });
    [
        MockTurn::content(calls.collect::<Vec<_>>()).with_usage(Usage::new(120, 40, 160)),
        MockTurn::text(format!("round {round} done")).with_usage(Usage::new(400, 20, 420)),
    ]
}

/// Below the threshold, a live sub-agent asks the orchestrator's ledger for a top-up into its
/// epoch 0, and sends a granted request again with the same token (spec 01 R8.5).
async fn maybe_top_up(l: &Ledgers, s: &mut Sub, token: String) -> Result<(), String> {
    if l.balance(s.plugin.ledger()).await?.avail >= THRESHOLD {
        return Ok(());
    }
    match l.top_up_epoch(ORCH, s.plugin.ledger(), TOP_UP, &token, 0).await? {
        Some(TopUp::Granted) => {
            s.grants += 1;
            let replay = l.top_up_epoch(ORCH, s.plugin.ledger(), TOP_UP, &token, 0).await?;
            s.replays_granted += u64::from(replay == Some(TopUp::Granted));
            Ok(())
        }
        Some(TopUp::SourceShort) => Ok(()),
        None => Err(format!("{} is live but its epoch moved", s.plugin.ledger())),
    }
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
    let orch_plugin = BudgetPlugin::new(l.clone(), ORCH);
    let mut subs: Vec<Sub> = (0..SUBS)
        .map(|i| Sub { plugin: BudgetPlugin::new(l.clone(), tool_name(i)), sent: Arc::default(), grants: 0, replays_granted: 0, alive: true })
        .collect();

    let mut rounds = 0;
    let mut orch_denied = false;
    let mut errors: Vec<String> = Vec::new();
    // (returned, second revocation refused, orchestrator avail before and after, killed's calls at the kill)
    let mut revoked = None;
    let mut stale_top_up = None;
    while rounds < MAX_ROUNDS && !orch_denied && errors.is_empty() {
        rounds += 1;
        if rounds == CRASH_AFTER + 1 {
            subs[KILLED].alive = false;
            let r = async {
                let before = l.balance(ORCH).await?.avail;
                let first = l.revoke(&tool_name(KILLED), ORCH, 0).await?;
                let second = l.revoke(&tool_name(KILLED), ORCH, 0).await?;
                let after = l.balance(ORCH).await?.avail;
                // The orchestrator sends no money to the revoked ledger (spec 03 rule, task A3).
                stale_top_up = Some(l.top_up_epoch(ORCH, &tool_name(KILLED), TOP_UP, &format!("d4r-{}-stale", emu.run_id), 0).await?);
                Ok::<_, String>((first, second == Revoked::AlreadyRevoked, before, after, subs[KILLED].sent.load(Ordering::SeqCst)))
            };
            match r.await {
                Ok(x) => revoked = Some(x),
                Err(e) => errors.push(format!("revocation: {e}")),
            }
        }
        let live: Vec<usize> = (0..SUBS).filter(|&i| subs[i].alive).collect();
        for &i in &live {
            if let Err(e) = maybe_top_up(&l, &mut subs[i], format!("d4r-{}-r{rounds}-s{i}", emu.run_id)).await {
                errors.push(format!("round {rounds}, top-up of {}: {e}", tool_name(i)));
            }
        }
        let mut tools = Vec::new();
        for &i in &live {
            let s = &subs[i];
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
        for t in round_turns(rounds, &live) {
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
    c.check("D4 rounds ran without errors until the orchestrator was denied", if errors.is_empty() && orch_denied && rounds > CRASH_AFTER + 1 {
        Ok(format!("{rounds} rounds: {CRASH_AFTER} with 3 sub-agents, then {} killed", tool_name(KILLED)))
    } else {
        Err(format!("{rounds} rounds, orchestrator denied {orch_denied}, errors {errors:?}"))
    });
    let Some((first, twice, before, after, calls_at_kill)) = revoked else {
        c.check("D4 revocation", Err("not reached".into()));
        return c;
    };
    let returned = match first {
        Revoked::Applied { returned } => returned,
        Revoked::AlreadyRevoked => -1,
    };
    c.check("D4 the revocation returned the killed sub-agent's balance once although sent twice", if returned > 0 && twice && after - before == returned {
        Ok(format!("{returned} µ$ back at {ORCH}; the second revocation applied nothing"))
    } else {
        Err(format!("{first:?}, second refused {twice}, {ORCH} avail {before} → {after}"))
    });
    c.check("D4 no top-up reaches the revoked ledger", if stale_top_up == Some(None) { Ok("refused: the receiver left epoch 0".into()) } else { Err(format!("{stale_top_up:?}")) });
    let k = &subs[KILLED];
    c.check("D4 the killed sub-agent sends nothing after the kill", if k.sent.load(Ordering::SeqCst) == calls_at_kill {
        Ok(format!("{calls_at_kill} calls, all before the kill"))
    } else {
        Err(format!("{} calls, {calls_at_kill} at the kill", k.sent.load(Ordering::SeqCst)))
    });

    let all = match l.all().await {
        Ok(a) => a,
        Err(e) => {
            c.check("D4 scan", Err(e));
            return c;
        }
    };
    let bal = |pk: &str| all.iter().find(|(p, _)| p == pk).map(|(_, b)| *b);
    let orch_left = bal(ORCH).map_or(-1, |b| b.avail);
    c.check("D4 the returned money was reused: the orchestrator ends with less than it got back", if orch_left < returned {
        Ok(format!("{ORCH} ends with {orch_left} µ$ available, {returned} µ$ were returned"))
    } else {
        Err(format!("{ORCH} ends with {orch_left}, returned {returned}"))
    });
    c.check("D4 the killed sub-agent's ledger holds nothing", match bal(&tool_name(KILLED)) {
        Some(b) if b.avail == 0 && b.reserved == 0 => Ok(format!("{b:?}")),
        b => Err(format!("{b:?}")),
    });
    let budget = ORCH_BUDGET + SUB_START * SUBS as i64;
    let reserved: i64 = all.iter().map(|(_, b)| b.reserved).sum();
    let spent: i64 = all.iter().map(|(_, b)| b.spent).sum();
    let total: i64 = all.iter().map(|(_, b)| b.total()).sum();
    c.check("D4 no overshoot: Σ spent + Σ reserved ≤ B, nothing left reserved, every avail ≥ 0, conservation", if spent + reserved <= budget && reserved == 0 && total == budget && all.iter().all(|(_, b)| b.avail >= 0) {
        Ok(format!("spent {spent} of {budget}"))
    } else {
        Err(format!("{all:?}, B {budget}"))
    });
    c.check("D4 each top-up applied once although sent twice", {
        let rows: Vec<_> = subs.iter().map(|s| (s.plugin.ledger().to_string(), s.grants, s.replays_granted)).collect();
        if rows.iter().all(|(_, g, r)| g == r) && rows.iter().any(|(_, g, _)| *g > 0) { Ok(format!("(ledger, grants, replays deduplicated) {rows:?}")) } else { Err(format!("{rows:?}")) }
    });
    let plugins: Vec<&BudgetPlugin> = std::iter::once(&orch_plugin).chain(subs.iter().map(|s| &s.plugin)).collect();
    c.check("D4 each agent's spend is on its own ledger (ledger spent = its plugin's settled total)", {
        let mismatch: Vec<_> = plugins
            .iter()
            .filter_map(|p| {
                let on_ledger = bal(p.ledger()).map_or(-1, |b| b.spent);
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
    c
}
