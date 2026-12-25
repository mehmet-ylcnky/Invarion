//! Spec 04 Phase D: holds below the worst case on the DynamoDB ledger (D1) and teams with
//! concurrent workers and real Converse calls that hold the worst case or nothing (D2), for
//! Central and Hierarchical, at 3 × 3 and at the simulation's 10 × 5 workers.
//! Run: cargo test -p emulator-validation --test estimate

use emulator_validation::ledger::{Ledgers, Reservation, TopUp};
use emulator_validation::llm::{Llm, Sent, cost, input_token_bound, worst_case};
use emulator_validation::{Checks, Emulator, sdk_config, setup};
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
                for hold in [Hold::Worst, Hold::Nothing] {
                    team(&emu, s, size, hold, &mut c).await;
                }
            }
        }
        c
    });
    drop(emu);
    checks.exit_code("estimate")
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
    c.check("D1 a hold of 0 is admitted while avail > 0, and a bill above the hold overdraws the ledger", async {
        l.open("x", 100).await?;
        is(l.reserve_hold("x", 0).await?, Reservation::Admitted, "hold 0 at avail 100")?;
        l.settle_over("x", 0, 150).await?;
        let b = l.balance("x").await?;
        is((b.avail, b.reserved, b.spent), (-50, 0, 150), "after a bill of 150 on a hold of 0")?;
        is(l.reserve_hold("x", 0).await?, Reservation::Denied, "hold 0 at avail -50")?;
        is(l.reserve_hold("x", 10).await?, Reservation::Denied, "hold 10 at avail -50")?;
        is(b.total(), 100, "conservation")?;
        R::Ok(format!("{b:?}"))
    }.await);
    c.check("D1 a partial hold: reserve 60, bill 80, then the strict worst-case settle still refuses a > w", async {
        l.open("y", 100).await?;
        is(l.reserve_hold("y", 60).await?, Reservation::Admitted, "hold 60")?;
        l.settle_over("y", 60, 80).await?;
        let b = l.balance("y").await?;
        is((b.avail, b.reserved, b.spent), (20, 0, 80), "after settling 80 on a hold of 60")?;
        is(l.reserve("y", 30).await?, Reservation::Denied, "worst-case reserve of 30 at avail 20")?;
        is(l.settle("y", 10, 20).await.is_err(), true, "settle with a > w is refused")?;
        R::Ok(format!("{b:?}"))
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
enum Hold {
    /// Study 01's rule: hold the worst case.
    Worst,
    /// Agensh's rule: hold nothing, admit while avail > 0.
    Nothing,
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

/// One call: (ledger, admitted, actual cost, shortfall max(0, a − h)).
type Attempt = (String, bool, i64, i64);

async fn attempt(l: Ledgers, llm: Arc<Llm>, ledger: String, sub: usize, worker: usize, hold: Hold) -> Result<Attempt, String> {
    let bound = input_token_bound(None, &[&prompt(sub, worker)]);
    let w = worst_case(bound, MAX_TOKENS);
    let h = if hold == Hold::Worst { w } else { 0 };
    if l.reserve_hold(&ledger, h).await? == Reservation::Denied {
        return Ok((ledger, false, 0, 0));
    }
    let a = match llm.converse(None, &prompt(sub, worker), MAX_TOKENS).await? {
        Sent::Reply { input_tokens, output_tokens, .. } if input_tokens <= bound && output_tokens <= MAX_TOKENS => cost(input_tokens, output_tokens),
        _ => w,
    };
    l.settle_over(&ledger, h, a).await?;
    Ok((ledger, true, a, (a - h).max(0)))
}

async fn team(emu: &Emulator, s: Strategy, size: Size, hold: Hold, c: &mut Checks) {
    let label = format!("D2 {s:?} [{} × {}, hold {}]", size.subs, size.workers, if hold == Hold::Worst { "worst case" } else { "nothing" });
    let name = |check: &str| format!("{label} {check}");
    let config = sdk_config(emu).await;
    let table = format!("{}-{}-{:?}-{}x{}", emu.table(), format!("{s:?}").to_lowercase(), hold, size.subs, size.workers).to_lowercase();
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
    // Per ledger: the largest Σ shortfall of one round's calls (every call of a round runs
    // concurrently, and settles before the next round starts).
    let ledgers: Vec<String> = std::iter::once("root".to_string()).chain((0..size.subs).map(own)).collect();
    let mut round_peak = vec![0i64; ledgers.len()];
    let (mut admitted, mut settled, mut grants) = (0u64, 0i64, 0u64);
    let seq = AtomicU64::new(0);
    let run = async {
        let mut rounds = 0;
        loop {
            rounds += 1;
            let mut tasks = Vec::new();
            for sub in 0..size.subs {
                for worker in 0..size.workers {
                    let ledger = if s == Strategy::Central { "root".to_string() } else { own(sub) };
                    tasks.push(tokio::spawn(attempt(l.clone(), llm.clone(), ledger, sub, worker, hold)));
                }
            }
            let mut short = vec![0i64; ledgers.len()];
            let mut any = false;
            for t in tasks {
                let (ledger, ok, a, sh) = t.await.map_err(|e| e.to_string())??;
                if ok {
                    any = true;
                    admitted += 1;
                    settled += a;
                    short[ledgers.iter().position(|x| *x == ledger).expect("known ledger")] += sh;
                }
            }
            for (p, x) in round_peak.iter_mut().zip(&short) {
                *p = (*p).max(*x);
            }
            // Hierarchical: a sub-agent below two worst cases asks the root for a top-up.
            if s == Strategy::Hierarchical {
                for sub in 0..size.subs {
                    if l.balance(&own(sub)).await?.avail < 2 * w {
                        let token = format!("{}-e{}{}-{}", emu.run_id, if hold == Hold::Worst { "w" } else { "n" }, size.subs, seq.fetch_add(1, Ordering::SeqCst));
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
    c.check(&name("workers ran without errors"), Ok(format!("{admitted} calls in {rounds} rounds, {grants} top-ups, {} writes retried after a transaction conflict", l.conflicts_retried())));
    let all = match l.all().await {
        Ok(a) => a,
        Err(e) => return c.check(&name("read ledgers"), Err(e)),
    };
    let (spent, reserved, total): (i64, i64, i64) = all.iter().fold((0, 0, 0), |(a, r, t), (_, b)| (a + b.spent, r + b.reserved, t + b.total()));
    c.check(&name("conservation, nothing left reserved, Σ spent = what the calls cost"), if total == size.budget && reserved == 0 && spent == settled {
        Ok(format!("spent {spent}, total {total}"))
    } else {
        Err(format!("spent {spent}, settled {settled}, reserved {reserved}, total {total}, B {}", size.budget))
    });
    let overdrawn: Vec<(String, i64, i64)> = all
        .iter()
        .filter(|(_, b)| b.avail < 0)
        .map(|(pk, b)| (pk.clone(), -b.avail, round_peak[ledgers.iter().position(|x| x == pk).unwrap_or(0)]))
        .collect();
    let overshoot = (spent - size.budget).max(0);
    match hold {
        Hold::Worst => c.check(&name("holding the worst case: within B, no ledger overdrawn"), if spent <= size.budget && overdrawn.is_empty() {
            Ok(format!("spent {spent} of {}", size.budget))
        } else {
            Err(format!("spent {spent} of {}, overdrawn {overdrawn:?}", size.budget))
        }),
        Hold::Nothing => {
            c.check(&name("holding nothing: every overdrawn ledger is short by at most the shortfall of its last round"), if overdrawn.iter().all(|(_, o, bound)| o <= bound) && !overdrawn.is_empty() {
                Ok(format!("(ledger, overdraft, bound) {overdrawn:?}"))
            } else {
                Err(format!("(ledger, overdraft, bound) {overdrawn:?}"))
            });
            let sum: i64 = overdrawn.iter().map(|(_, o, _)| o).sum();
            c.check(&name("team overshoot ≤ Σ overdrafts"), if overshoot <= sum {
                Ok(format!("overshoot {overshoot} µ$ ({:.1}% of B), Σ overdrafts {sum} µ$", 100.0 * overshoot as f64 / size.budget as f64))
            } else {
                Err(format!("overshoot {overshoot}, Σ overdrafts {sum}"))
            });
        }
    }
    let sent = llm.calls_sent();
    c.check(&name("Converse calls sent = successful reservations"), if sent == admitted { Ok(format!("{sent}")) } else { Err(format!("sent {sent}, reservations {admitted}")) });
}
