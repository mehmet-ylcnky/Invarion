//! Spec 05 Phase D: calls whose outcome the worker never learns, on the DynamoDB ledger (D1)
//! and in teams with concurrent workers and real Converse calls (D2), for Central and
//! Hierarchical, at 3 × 3 and at the simulation's 10 × 5 workers, under the four policies.
//! Run: cargo test -p emulator-validation --test outcome
//!
//! Every 5th admitted call is sent and its reply then dropped: it ran, and the provider-side log
//! records its real cost. Every 10th (offset 3) is dropped before it is sent: it did not run, and
//! has no record. The worker sees a timeout for both. Records reach the ledger one round later,
//! each delivered twice; Reconcile's deadline comes one round after that.

use emulator_validation::ledger::{Ledgers, Released, Reservation, Settled, TopUp};
use emulator_validation::llm::{Llm, Sent, cost, input_token_bound, worst_case};
use emulator_validation::{Checks, Emulator, sdk_config, setup};
use std::collections::BTreeMap;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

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
                for p in [Policy::Release, Policy::Worst, Policy::Reconcile, Policy::ReleaseCorrect] {
                    team(&emu, s, size, p, &mut c).await;
                }
            }
        }
        c
    });
    drop(emu);
    checks.exit_code("outcome")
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
    let id = format!("{}-x", emu.run_id);
    c.check("D1 a released reservation is charged late once, although its record arrives twice", async {
        l.open("x", 100).await?;
        is(l.reserve_keyed("x", &id, 80).await?, Reservation::Admitted, "reserve 80")?;
        is(l.release_keyed("x", &id, 80).await?, Released::Released, "release at the timeout")?;
        is(l.charge_late("x", &id, 30).await?, Settled::Applied, "late charge")?;
        is(l.charge_late("x", &id, 30).await?, Settled::AlreadyApplied, "the same record again")?;
        let b = l.balance("x").await?;
        is((b.avail, b.reserved, b.spent), (70, 0, 30), "ledger")?;
        R::Ok(format!("{b:?}"))
    }.await);
    c.check("D1 a late charge can take avail below zero", async {
        l.open("y", 50).await?;
        is(l.charge_late("y", &format!("{id}-y"), 80).await?, Settled::Applied, "late charge of 80")?;
        is(l.balance("y").await?.avail, -30, "avail")?;
        R::Ok("avail −30".into())
    }.await);
    c
}

// ---- D2: teams ----

#[derive(Clone, Copy, Debug)]
struct Size {
    subs: usize,
    workers: usize,
    budget: i64,
}

impl Size {
    const SMALL: Size = Size { subs: 3, workers: 3, budget: 30_000 };
    const FULL: Size = Size { subs: 10, workers: 5, budget: 166_000 };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Strategy {
    Central,
    Hierarchical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Policy {
    Release,
    Worst,
    Reconcile,
    ReleaseCorrect,
}

const MAX_TOKENS: u64 = 64;
const ROOT_RESERVE_PCT: i64 = 50;
const MAX_ROUNDS: usize = 80;

fn own(sub: usize) -> String {
    format!("sub-{sub}")
}

fn prompt(sub: usize, worker: usize) -> String {
    format!("Agent {sub}.{worker}: reply with one short sentence.")
}

/// What happened to one attempt.
#[derive(Clone, Debug)]
enum Fate {
    Denied,
    /// The worker learned the cost; settled.
    Known(i64),
    /// The worker saw a timeout: (ledger, id, w, bill if it ran).
    Unknown(String, String, i64, Option<i64>),
}

async fn attempt(l: Ledgers, llm: Arc<Llm>, ledger: String, id: String, seq: Arc<AtomicU64>, sub: usize, worker: usize) -> Result<Fate, String> {
    let bound = input_token_bound(None, &[&prompt(sub, worker)]);
    let w = worst_case(bound, MAX_TOKENS);
    if l.reserve_keyed(&ledger, &id, w).await? == Reservation::Denied {
        return Ok(Fate::Denied);
    }
    let k = seq.fetch_add(1, Ordering::SeqCst);
    if k % 10 == 3 {
        return Ok(Fate::Unknown(ledger, id, w, None)); // dropped before it was sent
    }
    let a = match llm.converse(None, &prompt(sub, worker), MAX_TOKENS).await? {
        Sent::Reply { input_tokens, output_tokens, .. } if input_tokens <= bound && output_tokens <= MAX_TOKENS => cost(input_tokens, output_tokens),
        _ => w,
    };
    if k.is_multiple_of(5) {
        return Ok(Fate::Unknown(ledger, id, w, Some(a))); // ran; the reply is dropped
    }
    l.settle_keyed(&ledger, &id, w, a).await?;
    Ok(Fate::Known(a))
}

/// An uncertain call the ledger has not resolved yet: (ledger, w, bill if it ran, rounds since
/// the timeout).
type Open = BTreeMap<String, (String, i64, Option<i64>, usize)>;

async fn team(emu: &Emulator, s: Strategy, size: Size, p: Policy, c: &mut Checks) {
    let label = format!("D2 {s:?} [{} × {}, {p:?}]", size.subs, size.workers);
    let name = |check: &str| format!("{label} {check}");
    let config = sdk_config(emu).await;
    let table = format!("{}-{s:?}-{p:?}-{}x{}", emu.table(), size.subs, size.workers).to_lowercase();
    let l = match Ledgers::create(aws_sdk_dynamodb::Client::new(&config), &table).await {
        Ok(l) => l,
        Err(e) => return c.check(&name("create table"), Err(e)),
    };
    let model = std::env::var("BEDROCK_MODEL_ID").unwrap_or_else(|_| "us.amazon.nova-micro-v1:0".into());
    let llm = Arc::new(Llm::new(aws_sdk_bedrockruntime::Client::new(&config), model));
    let share = match s {
        Strategy::Central => 0,
        Strategy::Hierarchical => size.budget * (100 - ROOT_RESERVE_PCT) / 100 / size.subs as i64,
    };
    let top_up = size.budget / (4 * size.subs as i64);
    let w = worst_case(input_token_bound(None, &[&prompt(0, 0)]), MAX_TOKENS);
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
    let seq = Arc::new(AtomicU64::new(0));
    let (mut billed, mut known, mut uncertain, mut ran, mut replays_refused, mut grants) = (0i64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let mut open: Open = BTreeMap::new();
    // Request ids and top-up tokens are account-wide (study 03): a short tag per team.
    let tag = format!("{}{}{}", if s == Strategy::Central { "c" } else { "h" }, p as u8, size.subs);
    let run = async {
        let mut rounds = 0;
        loop {
            rounds += 1;
            // The reconciler: records of last round's uncertain calls (each delivered twice), and
            // Reconcile's deadline one round later for calls without a record.
            let ids: Vec<String> = open.keys().cloned().collect();
            for id in ids {
                let (ledger, w_held, bill, age) = open[&id].clone();
                match (p, bill, age) {
                    (Policy::Reconcile, Some(a), _) => {
                        let twice = [l.settle_keyed(&ledger, &id, w_held, a).await?, l.settle_keyed(&ledger, &id, w_held, a).await?];
                        replays_refused += u64::from(twice[1] == Settled::AlreadyApplied);
                        open.remove(&id);
                    }
                    (Policy::Reconcile, None, a) if a >= 1 => {
                        l.release_keyed(&ledger, &id, w_held).await?; // deadline: no record came
                        open.remove(&id);
                    }
                    (Policy::ReleaseCorrect, Some(a), _) => {
                        let twice = [l.charge_late(&ledger, &id, a).await?, l.charge_late(&ledger, &id, a).await?];
                        replays_refused += u64::from(twice[1] == Settled::AlreadyApplied);
                        open.remove(&id);
                    }
                    (Policy::ReleaseCorrect, None, _) => {
                        open.remove(&id); // never ran: nothing will come
                    }
                    _ => {
                        if let Some(e) = open.get_mut(&id) {
                            e.3 += 1;
                        }
                    }
                }
            }
            let mut tasks = Vec::new();
            for sub in 0..size.subs {
                for worker in 0..size.workers {
                    let ledger = if s == Strategy::Central { "root".to_string() } else { own(sub) };
                    let id = format!("{}-{tag}-r{rounds}-{sub}-{worker}", emu.run_id);
                    tasks.push(tokio::spawn(attempt(l.clone(), llm.clone(), ledger, id, seq.clone(), sub, worker)));
                }
            }
            let mut any = !open.is_empty();
            for t in tasks {
                match t.await.map_err(|e| e.to_string())?? {
                    Fate::Denied => {}
                    Fate::Known(a) => {
                        any = true;
                        known += 1;
                        billed += a;
                    }
                    Fate::Unknown(ledger, id, w_held, bill) => {
                        any = true;
                        uncertain += 1;
                        if let Some(a) = bill {
                            ran += 1;
                            billed += a;
                        }
                        // The policy at the timeout.
                        match p {
                            Policy::Release => {
                                l.release_keyed(&ledger, &id, w_held).await?;
                            }
                            Policy::Worst => {
                                l.settle_keyed(&ledger, &id, w_held, w_held).await?;
                            }
                            Policy::Reconcile => {
                                open.insert(id, (ledger, w_held, bill, 0));
                            }
                            Policy::ReleaseCorrect => {
                                l.release_keyed(&ledger, &id, w_held).await?;
                                open.insert(id, (ledger, w_held, bill, 0));
                            }
                        }
                    }
                }
            }
            if s == Strategy::Hierarchical {
                for sub in 0..size.subs {
                    if l.balance(&own(sub)).await?.avail < 2 * w {
                        let token = format!("{}-o{tag}-{}", emu.run_id, seq.fetch_add(1, Ordering::SeqCst));
                        if l.top_up("root", &own(sub), top_up, &token).await? == TopUp::Granted {
                            grants += 1;
                            any = true;
                        }
                    }
                }
            }
            if !any || rounds == MAX_ROUNDS {
                return Ok::<_, String>(rounds);
            }
        }
    };
    let rounds = match run.await {
        Ok(r) => r,
        Err(e) => return c.check(&name("workers ran without errors"), Err(e)),
    };
    c.check(&name("workers ran without errors"), Ok(format!("{known} known and {uncertain} uncertain calls ({ran} of them ran) in {rounds} rounds, {grants} top-ups, {} writes retried after a transaction conflict", l.conflicts_retried())));
    let all = match l.all().await {
        Ok(a) => a,
        Err(e) => return c.check(&name("read ledgers"), Err(e)),
    };
    let (charged, reserved, total): (i64, i64, i64) = all.iter().fold((0, 0, 0), |(a, r, t), (_, b)| (a + b.spent, r + b.reserved, t + b.total()));
    c.check(&name("conservation, every uncertain call resolved, nothing left reserved"), if total == size.budget && reserved == 0 && open.is_empty() {
        Ok(format!("charged {charged}, billed {billed}"))
    } else {
        Err(format!("reserved {reserved}, total {total}, open {}", open.len()))
    });
    let within = billed <= size.budget;
    let over = format!("billed {billed} of {} ({:+.1}% of B), charged {charged}", size.budget, 100.0 * (billed - size.budget) as f64 / size.budget as f64);
    match p {
        Policy::Worst => c.check(&name("worst case: the bill stays within B; the ledger charges at least the bill"), if within && charged >= billed { Ok(over) } else { Err(over) }),
        Policy::Reconcile => c.check(&name("reconcile: the bill stays within B and the ledger charges exactly the bill"), if within && charged == billed { Ok(over) } else { Err(over) }),
        Policy::Release => c.check(&name("release: the bill exceeds B; the ledger charged less than the bill"), if !within && charged < billed { Ok(over) } else { Err(over) }),
        Policy::ReleaseCorrect => c.check(&name("release then correct: the ledger ends charging exactly the bill"), if charged == billed { Ok(over) } else { Err(over) }),
    }
    if matches!(p, Policy::Reconcile | Policy::ReleaseCorrect) {
        c.check(&name("every record applied once although delivered twice"), if replays_refused == ran { Ok(format!("{ran} records, {replays_refused} second deliveries applied nothing")) } else { Err(format!("{ran} records, {replays_refused} refused")) });
    }
    let sent = llm.calls_sent();
    c.check(&name("Converse calls sent = calls that ran"), if sent == known + ran { Ok(format!("{sent}")) } else { Err(format!("sent {sent}, known {known} + ran {ran}")) });
}
