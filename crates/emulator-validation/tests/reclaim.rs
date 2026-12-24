//! Spec 03 Phase D: epochs and revocation on the DynamoDB ledger (D1), a crash of sub-agents
//! holding money and calls in flight (D2) and a false suspicion of live sub-agents (D3), for
//! Central and Hierarchical, at 3 × 3 and at the simulation's 10 × 5 workers.
//! Run: cargo test -p emulator-validation --test reclaim

use emulator_validation::ledger::{EpochReservation, Ledgers, Revoked, Settled, TopUp};
use emulator_validation::llm::{Llm, Sent, cost, input_token_bound, worst_case};
use emulator_validation::{Checks, Emulator, sdk_config, setup};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::Barrier;

type R = Result<String, String>;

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
        let mut c = d1(&emu).await;
        for size in [Size::SMALL, Size::FULL] {
            for s in [Strategy::Central, Strategy::Hierarchical] {
                for mode in [Mode::Crash, Mode::FalseSuspicion] {
                    team(&emu, s, size, mode, &mut c).await;
                }
            }
        }
        c
    });
    drop(emu);
    checks.exit_code("reclaim")
}

fn is<T: PartialEq + std::fmt::Debug>(got: T, expected: T, what: &str) -> Result<(), String> {
    if got == expected { Ok(()) } else { Err(format!("{what}: {got:?}, expected {expected:?}")) }
}

// ---- D1: the ledger operations ----

async fn d1(emu: &Emulator) -> Checks {
    let mut c = Checks::default();
    let client = aws_sdk_dynamodb::Client::new(&sdk_config(emu).await);
    let l = match Ledgers::create(client, &format!("{}-d1", emu.table())).await {
        Ok(l) => l,
        Err(e) => {
            c.check("D1 create table", Err(e));
            return c;
        }
    };
    c.check("D1 Hierarchical: revoke once, stale requests refused, the replacement is topped up", async {
        l.open("root", 1_000).await?;
        l.open("sub", 100).await?;
        is(l.reserve_epoch("sub", 10, 0).await?, EpochReservation::Admitted, "reserve at epoch 0")?;
        is(l.revoke("sub", "root", 0).await?, Revoked::Applied { returned: 90 }, "revoke")?;
        is(l.revoke("sub", "root", 0).await?, Revoked::AlreadyRevoked, "the same revocation again")?;
        is(l.epoch("sub").await?, 1, "epoch after revoke")?;
        is(l.balance("root").await?.avail, 1_090, "root after revoke")?;
        is(l.reserve_epoch("sub", 10, 0).await?, EpochReservation::StaleEpoch, "old incarnation")?;
        is(l.reserve_epoch("sub", 10, 1).await?, EpochReservation::Denied, "replacement, empty ledger")?;
        is(l.top_up_epoch("root", "sub", 50, &format!("{}-t0", emu.run_id), 0).await?, None, "top-up into the revoked epoch")?;
        is(l.top_up_epoch("root", "sub", 50, &format!("{}-t1", emu.run_id), 1).await?, Some(TopUp::Granted), "top-up for the replacement")?;
        is(l.reserve_epoch("sub", 10, 1).await?, EpochReservation::Admitted, "replacement reserves")?;
        let (r, s) = (l.balance("root").await?, l.balance("sub").await?);
        is(r.total() + s.total(), 1_100, "conservation")?;
        R::Ok(format!("root {r:?}, sub {s:?}"))
    }.await);
    c.check("D1 Central: a revoked sub-agent's requests are refused at the root; its open reservation is charged once", async {
        l.open("croot", 1_000).await?;
        l.open("csub", 0).await?;
        is(l.reserve_keyed_epoch("croot", "csub", "x", 200, 0).await?, EpochReservation::Admitted, "reserve")?;
        is(l.revoke("csub", "croot", 0).await?, Revoked::Applied { returned: 0 }, "revoke")?;
        is(l.reserve_keyed_epoch("croot", "csub", "y", 200, 0).await?, EpochReservation::StaleEpoch, "old incarnation")?;
        let open = l.open_reservations("csub").await?;
        is(open.len(), 1, "open reservations of csub")?;
        is(l.settle_keyed("croot", &open[0].id, open[0].w, open[0].w).await?, Settled::Applied, "charge at w")?;
        is(l.settle_keyed("croot", &open[0].id, open[0].w, open[0].w).await?, Settled::AlreadyApplied, "charge again")?;
        is(l.settle_keyed("croot", "x", 200, 120).await?, Settled::AlreadyApplied, "the late settlement")?;
        is(l.reserve_keyed_epoch("croot", "csub", "z", 200, 1).await?, EpochReservation::Admitted, "replacement")?;
        let b = l.balance("croot").await?;
        is((b.avail, b.reserved, b.spent), (600, 200, 200), "root")?;
        R::Ok(format!("root {b:?}"))
    }.await);
    c
}

// ---- D2, D3: teams with concurrent workers and real Converse calls ----

#[derive(Clone, Copy, Debug)]
struct Size {
    subs: usize,
    workers: usize,
    budget: i64,
    victims: &'static [usize],
}

impl Size {
    const SMALL: Size = Size { subs: 3, workers: 3, budget: 30_000, victims: &[0] };
    const FULL: Size = Size { subs: 10, workers: 5, budget: 166_000, victims: &[0, 1, 2] };

    fn top_up(&self) -> i64 {
        self.budget / (4 * self.subs as i64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Strategy {
    Central,
    Hierarchical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// The victims' workers stop for good after their model call, before settling.
    Crash,
    /// The victims are revoked while their workers run on; a replacement starts.
    FalseSuspicion,
}

const MAX_TOKENS: u64 = 64;
const ROOT_RESERVE_PCT: i64 = 75;
const MAX_ROUNDS: usize = 60;

#[derive(Debug, Default)]
struct Stats {
    admitted: u64,
    charged_by_calls: i64,
    stale: u64,
    /// Converse calls sent by a revoked incarnation after its revocation (must stay 0).
    stale_calls: u64,
    late_already_applied: u64,
    replacement_calls: u64,
    grants: u64,
}

struct Team {
    s: Strategy,
    size: Size,
    l: Ledgers,
    llms: Vec<Llm>,
    /// Root's view of each sub-agent's current epoch; and the epoch each incarnation works in.
    epoch: Vec<AtomicU64>,
    stats: Mutex<Stats>,
    seq: AtomicU64,
    run_id: String,
}

fn own(sub: usize) -> String {
    format!("sub-{sub}")
}

fn prompt(sub: usize, worker: usize) -> String {
    format!("Agent {sub}.{worker}: reply with one short sentence.")
}

fn w_call() -> i64 {
    worst_case(input_token_bound(None, &[&prompt(0, 0)]), MAX_TOKENS)
}

/// What one attempt did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Attempt {
    Called,
    Denied,
    Stale,
}

type Gate = Option<(Arc<Barrier>, Arc<Barrier>)>;

/// One attempt by a worker of incarnation epoch `e`. With a gate, the worker waits after its
/// model call; `stop` then decides whether it crashed (never settles) or carries on.
async fn attempt(t: &Team, sub: usize, worker: usize, e: u64, gate: Gate, stop: bool) -> Result<Attempt, String> {
    let w = w_call();
    let id = format!("r-{}-{}x{}-{}", t.run_id, t.size.subs, t.size.workers, t.seq.fetch_add(1, Ordering::SeqCst));
    let ledger = match t.s {
        Strategy::Central => "root".to_string(),
        Strategy::Hierarchical => own(sub),
    };
    let revoked_before = e < t.epoch[sub].load(Ordering::SeqCst);
    match t.l.reserve_keyed_epoch(&ledger, &own(sub), &id, w, e).await? {
        EpochReservation::StaleEpoch => {
            t.stats.lock().expect("stats").stale += 1;
            pass(&gate).await;
            return Ok(Attempt::Stale);
        }
        EpochReservation::Denied => {
            if t.s == Strategy::Hierarchical && e == t.epoch[sub].load(Ordering::SeqCst) {
                top_up(t, sub).await?;
            }
            pass(&gate).await;
            return Ok(Attempt::Denied);
        }
        EpochReservation::Admitted => {}
    }
    let bound = input_token_bound(None, &[&prompt(sub, worker)]);
    let a = match t.llms[sub].converse(None, &prompt(sub, worker), MAX_TOKENS).await? {
        Sent::Reply { input_tokens, output_tokens, .. } => {
            let a = cost(input_tokens, output_tokens);
            if input_tokens <= bound && output_tokens <= MAX_TOKENS && a <= w { a } else { w }
        }
        Sent::Failed(_) => w,
    };
    {
        let mut st = t.stats.lock().expect("stats");
        st.admitted += 1;
        if revoked_before {
            st.stale_calls += 1;
        }
        if e > 0 {
            st.replacement_calls += 1;
        }
    }
    pass(&gate).await;
    if stop {
        return Ok(Attempt::Called); // crashed: this call never settles
    }
    match t.l.settle_keyed(&ledger, &id, w, a).await? {
        Settled::Applied => t.stats.lock().expect("stats").charged_by_calls += a,
        Settled::AlreadyApplied => t.stats.lock().expect("stats").late_already_applied += 1,
    }
    if t.s == Strategy::Hierarchical && t.l.balance(&own(sub)).await?.avail < 2 * w && e == t.epoch[sub].load(Ordering::SeqCst) {
        top_up(t, sub).await?;
    }
    Ok(Attempt::Called)
}

async fn pass(gate: &Gate) {
    if let Some((a, b)) = gate {
        a.wait().await;
        b.wait().await;
    }
}

/// A top-up into the sub-agent's current epoch, sent twice with the same token (spec 01 R8.5).
async fn top_up(t: &Team, sub: usize) -> Result<(), String> {
    let e = t.epoch[sub].load(Ordering::SeqCst);
    let token = format!("rt-{}-{}x{}-{}", t.run_id, t.size.subs, t.size.workers, t.seq.fetch_add(1, Ordering::SeqCst));
    if t.l.top_up_epoch("root", &own(sub), t.size.top_up(), &token, e).await? == Some(TopUp::Granted) {
        let replay = t.l.top_up_epoch("root", &own(sub), t.size.top_up(), &token, e).await?;
        let mut st = t.stats.lock().expect("stats");
        st.grants += 1;
        if replay != Some(TopUp::Granted) {
            return Err(format!("replay of a granted top-up returned {replay:?}"));
        }
    }
    Ok(())
}

type Tasks = Vec<tokio::task::JoinHandle<Result<Attempt, String>>>;

/// Every live worker makes one attempt, concurrently. `epochs[sub]` lists the incarnations
/// working at `sub`. With `gated`, the victims' incarnation-0 workers wait after their model
/// call; `round` returns once they all wait, the controller acts, and `finish_round` lets them
/// crash (`stop`) or carry on.
async fn round(t: &Arc<Team>, epochs: &[Vec<u64>], gated: bool, stop: bool) -> (Tasks, Gate) {
    let n = t.size.workers * t.size.victims.len() + 1;
    let gate: Gate = gated.then(|| (Arc::new(Barrier::new(n)), Arc::new(Barrier::new(n))));
    let mut tasks = Vec::new();
    for (sub, es) in epochs.iter().enumerate() {
        for &e in es {
            for worker in 0..t.size.workers {
                let victim = gated && e == 0 && t.size.victims.contains(&sub);
                let (t, g) = (t.clone(), if victim { gate.clone() } else { None });
                let stop = stop && victim;
                tasks.push(tokio::spawn(async move { attempt(&t, sub, worker, e, g, stop).await }));
            }
        }
    }
    if let Some((a, _)) = &gate {
        a.wait().await;
    }
    (tasks, gate)
}

async fn finish_round((tasks, gate): (Tasks, Gate)) -> Result<Vec<Attempt>, String> {
    if let Some((_, b)) = &gate {
        b.wait().await;
    }
    let mut out = Vec::new();
    for task in tasks {
        out.push(task.await.map_err(|e| e.to_string())??);
    }
    Ok(out)
}

async fn team(emu: &Emulator, s: Strategy, size: Size, mode: Mode, c: &mut Checks) {
    let label = format!("{} {s:?} [{} × {}, {} {}]", if mode == Mode::Crash { "D2" } else { "D3" }, size.subs, size.workers, size.victims.len(),
        if mode == Mode::Crash { "crash" } else { "falsely suspected" });
    let name = |check: &str| format!("{label} {check}");
    let config = sdk_config(emu).await;
    let table = format!("{}-{}-{}-{}x{}", emu.table(), format!("{s:?}").to_lowercase(), format!("{mode:?}").to_lowercase(), size.subs, size.workers);
    let l = match Ledgers::create(aws_sdk_dynamodb::Client::new(&config), &table).await {
        Ok(l) => l,
        Err(e) => return c.check(&name("create table"), Err(e)),
    };
    let model = std::env::var("BEDROCK_MODEL_ID").unwrap_or_else(|_| "us.amazon.nova-micro-v1:0".into());
    let t = Arc::new(Team {
        s,
        size,
        l: l.clone(),
        llms: (0..size.subs).map(|_| Llm::new(aws_sdk_bedrockruntime::Client::new(&config), model.clone())).collect(),
        epoch: (0..size.subs).map(|_| AtomicU64::new(0)).collect(),
        stats: Mutex::default(),
        seq: AtomicU64::new(0),
        // Top-up tokens are account-wide and at most 36 characters: a short tag per team.
        run_id: format!("{}-{}{}", emu.run_id, if s == Strategy::Central { "c" } else { "h" }, if mode == Mode::Crash { "c" } else { "f" }),
    });
    let share = match s {
        Strategy::Central => 0,
        Strategy::Hierarchical => (size.budget - size.budget * ROOT_RESERVE_PCT / 100) / size.subs as i64,
    };
    let opened = async {
        l.open("root", size.budget - share * size.subs as i64).await?;
        for sub in 0..size.subs {
            l.open(&own(sub), share).await?;
        }
        Ok::<_, String>(())
    };
    if let Err(e) = opened.await {
        return c.check(&name("open ledgers"), Err(e));
    }
    let run = async {
        let mut epochs: Vec<Vec<u64>> = vec![vec![0]; size.subs];
        finish_round(round(&t, &epochs, false, false).await).await?;
        // The round in which the victims are revoked, in the middle of their calls.
        let sent_before: u64 = size.victims.iter().map(|&v| t.llms[v].calls_sent()).sum();
        let g = round(&t, &epochs, true, mode == Mode::Crash).await;
        let mut moved = 0;
        let mut twice = 0;
        let mut charged = (0u64, 0i64);
        for &v in size.victims {
            // Detection: the root revokes the victim, and sends the revocation a second time.
            match l.revoke(&own(v), "root", 0).await? {
                Revoked::Applied { returned } => moved += returned,
                Revoked::AlreadyRevoked => return Err(format!("first revocation of {} already applied", own(v))),
            }
            twice += u64::from(l.revoke(&own(v), "root", 0).await? == Revoked::AlreadyRevoked);
            t.epoch[v].store(1, Ordering::SeqCst);
            // Open reservations of epoch 0 are charged at w, each once (a second charge applies nothing).
            for r in l.open_reservations(&own(v)).await? {
                if r.epoch == 0 && l.settle_keyed(&r.ledger, &r.id, r.w, r.w).await? == Settled::Applied {
                    charged = (charged.0 + 1, charged.1 + r.w);
                    if l.settle_keyed(&r.ledger, &r.id, r.w, r.w).await? != Settled::AlreadyApplied {
                        return Err(format!("second charge of {} applied", r.id));
                    }
                }
            }
        }
        let in_flight: u64 = size.victims.iter().map(|&v| t.llms[v].calls_sent()).sum::<u64>() - sent_before;
        finish_round(g).await?;
        let sent_at_revoke: u64 = size.victims.iter().map(|&v| t.llms[v].calls_sent()).sum();
        for &v in size.victims {
            epochs[v] = match mode {
                Mode::Crash => vec![],
                Mode::FalseSuspicion => vec![0, 1], // the old incarnation runs on; a replacement starts
            };
        }
        let mut rounds = 0;
        loop {
            let out = finish_round(round(&t, &epochs, false, false).await).await?;
            rounds += 1;
            if !out.contains(&Attempt::Called) || rounds == MAX_ROUNDS {
                break;
            }
        }
        Ok::<_, String>((moved, twice, charged, in_flight, sent_at_revoke, rounds))
    };
    let (moved, twice, charged, in_flight, sent_at_revoke, rounds) = match run.await {
        Ok(x) => x,
        Err(e) => return c.check(&name("workers ran without errors"), Err(e)),
    };
    let st = std::mem::take(&mut *t.stats.lock().expect("stats"));
    c.check(&name("workers ran without errors"), Ok(format!("{} calls, {rounds} rounds after the revocation, {} writes retried after a transaction conflict", st.admitted, l.conflicts_retried())));
    let all = match l.all().await {
        Ok(a) => a,
        Err(e) => return c.check(&name("read ledgers"), Err(e)),
    };
    let (spent, reserved, total): (i64, i64, i64) = all.iter().fold((0, 0, 0), |(s1, r, t2), (_, b)| (s1 + b.spent, r + b.reserved, t2 + b.total()));
    let n_victims = size.victims.len() as u64;
    c.check(&name("each revocation moved the money once although sent twice"), if twice == n_victims && (s == Strategy::Central || moved > 0) {
        Ok(format!("{moved} µ$ back at the root from {n_victims} sub-agent(s); {twice} second revocations applied nothing"))
    } else {
        Err(format!("moved {moved}, second revocations refused {twice} of {n_victims}"))
    });
    match mode {
        Mode::Crash => c.check(&name("the calls in flight at the crash are charged at w, once"), if charged.0 == in_flight && in_flight > 0 {
            Ok(format!("{} calls in flight, charged {} µ$ at worst case", charged.0, charged.1))
        } else {
            Err(format!("charged {charged:?}, calls in flight {in_flight}"))
        }),
        Mode::FalseSuspicion => {
            c.check(&name("the revoked incarnation is refused and sends no call; its late settlements apply nothing"), if st.stale > 0 && st.stale_calls == 0 && st.late_already_applied == in_flight && charged.0 == in_flight {
                Ok(format!("{} stale requests, 0 calls sent by them; {} calls in flight charged at w, their late settlements applied nothing", st.stale, in_flight))
            } else {
                Err(format!("stale {}, stale calls {}, late already applied {}, charged {charged:?}, in flight {in_flight}", st.stale, st.stale_calls, st.late_already_applied))
            });
            let after: u64 = size.victims.iter().map(|&v| t.llms[v].calls_sent()).sum::<u64>() - sent_at_revoke;
            c.check(&name("a replacement with the new epoch spends normally"), if st.replacement_calls > 0 && after == st.replacement_calls {
                Ok(format!("{} calls by the replacement(s), all of the victims' calls after the revocation", st.replacement_calls))
            } else {
                Err(format!("replacement calls {}, victims' calls after revocation {after}", st.replacement_calls))
            });
        }
    }
    c.check(&name("Σ spent + Σ reserved ≤ B, nothing reserved, every avail ≥ 0, conservation"), if spent + reserved <= size.budget && reserved == 0 && total == size.budget && all.iter().all(|(_, b)| b.avail >= 0) {
        Ok(format!("spent {spent} of {}, total {total}", size.budget))
    } else {
        Err(format!("spent {spent}, reserved {reserved}, total {total}, B {}: {all:?}", size.budget))
    });
    c.check(&name("Σ spent = what the calls settled plus what was charged at w"), if spent == st.charged_by_calls + charged.1 {
        Ok(format!("{spent} = {} + {}", st.charged_by_calls, charged.1))
    } else {
        Err(format!("spent {spent}, settled by calls {}, charged at w {}", st.charged_by_calls, charged.1))
    });
    let sent: u64 = t.llms.iter().map(Llm::calls_sent).sum();
    c.check(&name("Converse calls sent = successful reservations"), if sent == st.admitted { Ok(format!("{sent}")) } else { Err(format!("sent {sent}, reservations {}", st.admitted)) });
    let victims_left: Vec<_> = all.iter().filter(|(pk, _)| mode == Mode::Crash && size.victims.iter().any(|&v| *pk == own(v))).map(|(pk, b)| (pk.clone(), *b)).collect();
    c.check(&name("the crashed sub-agents hold nothing at the end"), if victims_left.iter().all(|(_, b)| b.avail == 0 && b.reserved == 0) {
        Ok(if mode == Mode::Crash { format!("{} ledger(s) empty", victims_left.len()) } else { "no crash in this mode".into() })
    } else {
        Err(format!("{victims_left:?}"))
    });
}
