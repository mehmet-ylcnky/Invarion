//! Spec 01 tasks D3 (ledger operations) and D5 (Central and Hierarchical under
//! concurrent workers until exhaustion, R8.4, R8.5).
//! Run: cargo test -p emulator-validation --test ledger

use emulator_validation::ledger::{Balance, Ledgers, Reservation, TopUp};
use emulator_validation::llm::{Llm, Outcome, input_token_bound, worst_case};
use emulator_validation::{Checks, Emulator, sdk_config, setup};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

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
        let mut c = run(&emu).await;
        for size in [Size::SMALL, Size::FULL] {
            for s in [Strategy::Central, Strategy::Hierarchical] {
                d5(&emu, s, size, &mut c).await;
            }
        }
        c
    });
    drop(emu);
    checks.exit_code("ledger")
}

fn expect(got: Balance, want: (i64, i64, i64), what: &str) -> R {
    let want = Balance { avail: want.0, reserved: want.1, spent: want.2 };
    if got == want { Ok(format!("{what} {got:?}")) } else { Err(format!("{what} {got:?}, expected {want:?}")) }
}

async fn run(emu: &Emulator) -> Checks {
    let mut c = Checks::default();
    let client = aws_sdk_dynamodb::Client::new(&sdk_config(emu).await);
    let l = match Ledgers::create(client, &emu.table()).await {
        Ok(l) => l,
        Err(e) => {
            c.check("D3 create table", Err(e));
            return c;
        }
    };
    let token = |name: &str| format!("ledger-{}-{name}", emu.run_id);

    c.check("D3 open root 100 and child 0", async {
        l.open("root", 100).await?;
        l.open("child", 0).await?;
        R::Ok("2 ledgers".into())
    }.await);

    c.check("D3 open an existing ledger is refused", match l.open("root", 5).await {
        Ok(()) => Err("second open succeeded".into()),
        Err(e) => Ok(format!("refused: {e}")),
    });

    c.check("D3 invalid inputs are refused before any write", async {
        let refused = [
            l.reserve("root", 0).await.is_err(),
            l.settle("root", 10, 11).await.is_err(),
            l.settle("root", 10, -1).await.is_err(),
            l.top_up("root", "root", 5, &token("self")).await.is_err(),
            l.top_up("root", "child", 0, &token("zero")).await.is_err(),
        ];
        let b = l.balance("root").await?;
        if refused.iter().all(|x| *x) && b == (Balance { avail: 100, reserved: 0, spent: 0 }) {
            R::Ok(format!("all 5 refused, root {b:?}"))
        } else {
            R::Err(format!("refused {refused:?}, root {b:?}"))
        }
    }.await);

    c.check("D3 reserve 60: admitted", async {
        match l.reserve("root", 60).await? {
            Reservation::Admitted => expect(l.balance("root").await?, (40, 60, 0), "root"),
            Reservation::Denied => R::Err("denied".into()),
        }
    }.await);

    c.check("D3 reserve 60 again: denied, unchanged", async {
        match l.reserve("root", 60).await? {
            Reservation::Denied => expect(l.balance("root").await?, (40, 60, 0), "root"),
            Reservation::Admitted => R::Err("admitted with avail 40".into()),
        }
    }.await);

    c.check("D3 settle w 60 at a 45", async {
        l.settle("root", 60, 45).await?;
        expect(l.balance("root").await?, (55, 0, 45), "root")
    }.await);

    c.check("D3 settle more than reserved is refused", async {
        match l.settle("root", 10, 5).await {
            Ok(()) => R::Err("settled with reserved = 0".into()),
            Err(_) => expect(l.balance("root").await?, (55, 0, 45), "root unchanged"),
        }
    }.await);

    c.check("D3 reserve 20 then release", async {
        if l.reserve("root", 20).await? != Reservation::Admitted {
            return R::Err("reserve denied".into());
        }
        l.release("root", 20).await?;
        expect(l.balance("root").await?, (55, 0, 45), "root")
    }.await);

    c.check("D3 top-up 30, same token twice: applied once", async {
        let t = token("topup-1");
        if l.top_up("root", "child", 30, &t).await? != TopUp::Granted {
            return R::Err("first top-up not granted".into());
        }
        let again = l.top_up("root", "child", 30, &t).await?;
        let (r, ch) = (l.balance("root").await?, l.balance("child").await?);
        if again == TopUp::Granted && r.avail == 25 && ch.avail == 30 {
            R::Ok(format!("root {r:?}, child {ch:?}"))
        } else {
            R::Err(format!("replay {again:?}, root {r:?}, child {ch:?}"))
        }
    }.await);

    c.check("D3 top-up larger than the source: SourceShort, unchanged", async {
        let out = l.top_up("root", "child", 26, &token("topup-2")).await?;
        let (r, ch) = (l.balance("root").await?, l.balance("child").await?);
        if out == TopUp::SourceShort && r.avail == 25 && ch.avail == 30 {
            R::Ok(format!("{out:?}"))
        } else {
            R::Err(format!("{out:?}, root {r:?}, child {ch:?}"))
        }
    }.await);

    c.check("D3 top-up to a missing ledger: error, unchanged", async {
        match l.top_up("root", "nobody", 5, &token("topup-3")).await {
            Ok(out) => R::Err(format!("returned {out:?}")),
            Err(e) => {
                let r = l.balance("root").await?;
                if r.avail == 25 { R::Ok(format!("error: {e}")) } else { R::Err(format!("root changed to {r:?}")) }
            }
        }
    }.await);

    c.check("D3 conservation over all ledgers", async {
        let all = l.all().await?;
        let total: i64 = all.iter().map(|(_, b)| b.total()).sum();
        let ok = all.len() == 2 && total == 100 && all.iter().all(|(_, b)| b.avail >= 0 && b.reserved >= 0);
        if ok { R::Ok(format!("{all:?}, total {total}")) } else { R::Err(format!("{all:?}, total {total}")) }
    }.await);
    c
}

// ---- D5: Central and Hierarchical with concurrent workers until exhaustion ----

/// A team: sub-agents × workers and its budget B in µ$.
#[derive(Clone, Copy, Debug)]
struct Size {
    subs: usize,
    workers: usize,
    budget: i64,
}

impl Size {
    /// 3 × 3 workers; about 50 calls of ≈ $0.0006 each before exhaustion.
    const SMALL: Size = Size { subs: 3, workers: 3, budget: 30_000 };
    /// The simulation's team, 10 × 5 workers; B scaled with the workers.
    const FULL: Size = Size { subs: 10, workers: 5, budget: 166_000 };

    fn top_up(&self) -> i64 {
        self.budget / (4 * self.subs as i64)
    }
}
const MAX_TOKENS: u64 = 64;
/// Hierarchical: the root keeps 50% and tops up B/(4K) (R3.3).
const ROOT_RESERVE_PCT: i64 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Strategy {
    Central,
    Hierarchical,
}

#[derive(Debug, Default)]
struct Stats {
    completed: u64,
    denied: u64,
    failed: u64,
    violated: u64,
    max_output: u64,
    /// Σ of what the calls settled: a when completed, w otherwise.
    settled: i64,
    grants: u64,
    replays_granted: u64,
    short: u64,
}

#[derive(Clone)]
struct Run {
    l: Ledgers,
    llm: Llm,
    s: Strategy,
    size: Size,
    stats: Arc<Mutex<Stats>>,
    seq: Arc<AtomicU64>,
    /// Hierarchical: the root ran short once; it never refills, so stop asking (the 30 s back-off of R3.3).
    root_empty: Arc<AtomicBool>,
    run_id: String,
}

fn ledger_of(s: Strategy, sub: usize) -> String {
    match s {
        Strategy::Central => "root".into(),
        Strategy::Hierarchical => format!("sub-{sub}"),
    }
}

fn prompt(sub: usize, worker: usize) -> String {
    format!("Agent {sub}.{worker}: reply with one short sentence.")
}

/// The worst case of every call in D5 (all prompts have the same length).
fn w_call() -> i64 {
    worst_case(input_token_bound(None, &[&prompt(0, 0)]), MAX_TOKENS)
}

async fn one_call(r: &Run, sub: usize, worker: usize) -> Result<Outcome, String> {
    let out = r.llm.call(&r.l, &ledger_of(r.s, sub), None, &prompt(sub, worker), MAX_TOKENS).await?;
    let mut st = r.stats.lock().expect("stats");
    match &out {
        Outcome::Denied { .. } => st.denied += 1,
        Outcome::Completed { a, output_tokens, .. } => {
            st.completed += 1;
            st.settled += a;
            st.max_output = st.max_output.max(*output_tokens);
        }
        Outcome::Failed { w, .. } => {
            st.failed += 1;
            st.settled += w;
        }
        Outcome::BoundViolated { w, .. } => {
            st.violated += 1;
            st.settled += w;
        }
    }
    Ok(out)
}

/// Hierarchical top-up of `sub` from the root. A granted request is sent again with
/// the same token, as a client retry would; it must not move money twice (R8.5).
async fn top_up(r: &Run, sub: usize) -> Result<bool, String> {
    if r.root_empty.load(Ordering::SeqCst) {
        return Ok(false);
    }
    let token = format!("d5-{}-{}x{}-{}", r.run_id, r.size.subs, r.size.workers, r.seq.fetch_add(1, Ordering::SeqCst));
    let to = ledger_of(r.s, sub);
    let first = r.l.top_up("root", &to, r.size.top_up(), &token).await?;
    if first == TopUp::SourceShort {
        r.root_empty.store(true, Ordering::SeqCst);
        r.stats.lock().expect("stats").short += 1;
        return Ok(false);
    }
    let replay = r.l.top_up("root", &to, r.size.top_up(), &token).await?;
    let mut st = r.stats.lock().expect("stats");
    st.grants += 1;
    st.replays_granted += u64::from(replay == TopUp::Granted);
    Ok(true)
}

/// Calls until denied with nothing left to top up from.
async fn worker(r: Run, sub: usize, worker: usize) -> Result<(), String> {
    loop {
        let out = one_call(&r, sub, worker).await?;
        if r.s == Strategy::Central {
            if matches!(out, Outcome::Denied { .. }) {
                return Ok(());
            }
            continue;
        }
        match out {
            Outcome::Denied { .. } if !top_up(&r, sub).await? => return Ok(()),
            Outcome::Denied { .. } => {}
            _ => {
                // R3.3: ask for a top-up when below two maximum worst cases.
                if r.l.balance(&ledger_of(r.s, sub)).await?.avail < 2 * w_call() {
                    top_up(&r, sub).await?;
                }
            }
        }
    }
}

async fn d5(emu: &Emulator, s: Strategy, size: Size, c: &mut Checks) {
    let (subs, workers, b_total) = (size.subs, size.workers, size.budget);
    let name = |check: &str| format!("D5 {s:?} [{subs} × {workers}] {check}");
    let config = sdk_config(emu).await;
    // The 3 × 3 table keeps spec 01's name.
    let table = match subs {
        3 => format!("{}-{}", emu.table(), format!("{s:?}").to_lowercase()),
        _ => format!("{}-{}-{subs}x{workers}", emu.table(), format!("{s:?}").to_lowercase()),
    };
    let l = match Ledgers::create(aws_sdk_dynamodb::Client::new(&config), &table).await {
        Ok(l) => l,
        Err(e) => return c.check(&name("create table"), Err(e)),
    };
    let model = std::env::var("BEDROCK_MODEL_ID").unwrap_or_else(|_| "us.amazon.nova-micro-v1:0".into());
    let llm = Llm::new(aws_sdk_bedrockruntime::Client::new(&config), model);

    let share = (b_total - b_total * ROOT_RESERVE_PCT / 100) / subs as i64;
    let root_start = match s {
        Strategy::Central => b_total,
        Strategy::Hierarchical => b_total - share * subs as i64,
    };
    let opened = async {
        l.open("root", root_start).await?;
        if s == Strategy::Hierarchical {
            for sub in 0..subs {
                l.open(&ledger_of(s, sub), share).await?;
            }
        }
        R::Ok(format!("table {table}, root {root_start}, sub-agents {}", if s == Strategy::Central { 0 } else { share }))
    }
    .await;
    let ok = opened.is_ok();
    c.check(&name("open ledgers"), opened);
    if !ok {
        return;
    }

    let r = Run {
        l: l.clone(),
        llm: llm.clone(),
        s,
        size,
        stats: Arc::default(),
        seq: Arc::default(),
        root_empty: Arc::default(),
        run_id: emu.run_id.clone(),
    };
    // Concurrent phase: subs × workers workers race on the ledgers.
    let mut handles = Vec::new();
    for sub in 0..subs {
        for w in 0..workers {
            handles.push(tokio::spawn(worker(r.clone(), sub, w)));
        }
    }
    let mut errors = Vec::new();
    for h in handles {
        match h.await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => errors.push(e),
            Err(e) => errors.push(format!("worker panicked: {e}")),
        }
    }
    // Sweep: settles that finished after a worker stopped may have freed money.
    // Sequential, so nothing is in flight; ends after a pass with no admission and no grant.
    let mut passes = 0;
    while errors.is_empty() {
        passes += 1;
        let mut progress = false;
        for sub in 0..subs {
            for w in 0..workers {
                match one_call(&r, sub, w).await {
                    Ok(Outcome::Denied { .. }) => {
                        if s == Strategy::Hierarchical {
                            match top_up(&r, sub).await {
                                Ok(granted) => progress |= granted,
                                Err(e) => errors.push(e),
                            }
                        }
                    }
                    Ok(_) => progress = true,
                    Err(e) => errors.push(e),
                }
            }
        }
        if !progress {
            break;
        }
    }
    c.check(&name("workers ran without errors"), if errors.is_empty() {
        Ok(format!("{} workers, {passes} sweep pass(es), {} writes retried after a transaction conflict", subs * workers, l.conflicts_retried()))
    } else {
        Err(errors.join("; "))
    });

    let all = match l.all().await {
        Ok(a) => a,
        Err(e) => return c.check(&name("scan"), Err(e)),
    };
    let st = r.stats.lock().expect("stats");
    let reserved: i64 = all.iter().map(|(_, b)| b.reserved).sum();
    let spent: i64 = all.iter().map(|(_, b)| b.spent).sum();
    let total: i64 = all.iter().map(|(_, b)| b.total()).sum();

    c.check(&name("Σ spent + Σ reserved ≤ B, nothing left reserved"), if spent + reserved <= b_total && reserved == 0 {
        Ok(format!("spent {spent} + reserved {reserved} ≤ {b_total}, utilization {:.3}", spent as f64 / b_total as f64))
    } else {
        Err(format!("spent {spent}, reserved {reserved}, B {b_total}"))
    });
    c.check(&name("every avail ≥ 0"), if all.iter().all(|(_, b)| b.avail >= 0) {
        Ok(format!("{} ledgers", all.len()))
    } else {
        Err(format!("{all:?}"))
    });
    c.check(&name("conservation"), if total == b_total { Ok(format!("total {total}")) } else { Err(format!("total {total} ≠ {b_total}")) });
    c.check(&name("Σ spent = Σ settled by the calls"), if spent == st.settled {
        Ok(format!("{spent}"))
    } else {
        Err(format!("ledgers {spent}, calls {}", st.settled))
    });
    c.check(&name("output ≤ max_tokens, no failures or bound violations"), if st.max_output <= MAX_TOKENS && st.failed == 0 && st.violated == 0 {
        Ok(format!("{} completed, max output {}, {} denials", st.completed, st.max_output, st.denied))
    } else {
        Err(format!("{st:?}"))
    });
    let reservations = st.completed + st.failed + st.violated;
    c.check(&name("Converse calls sent = successful reservations"), if llm.calls_sent() == reservations {
        Ok(format!("{reservations}"))
    } else {
        Err(format!("sent {}, reservations {reservations}", llm.calls_sent()))
    });
    let w = w_call();
    let call_ledgers: Vec<_> = all.iter().filter(|(pk, _)| s == Strategy::Central || pk != "root").collect();
    let root_left = all.iter().find(|(pk, _)| pk == "root").map_or(0, |(_, b)| b.avail);
    let exhausted = call_ledgers.iter().all(|(_, b)| b.avail < w) && (s == Strategy::Central || root_left < size.top_up());
    c.check(&name("exhausted: no ledger can admit another call"), if exhausted {
        Ok(format!("w {w}, avail {:?}", all.iter().map(|(pk, b)| (pk.as_str(), b.avail)).collect::<Vec<_>>()))
    } else {
        Err(format!("w {w}, {all:?}"))
    });

    if s == Strategy::Hierarchical {
        let root_total = all.iter().find(|(pk, _)| pk == "root").map_or(-1, |(_, b)| b.total());
        let expected = root_start - st.grants as i64 * size.top_up();
        c.check(&name("each top-up applied once although sent twice (R8.5)"), if root_total == expected && st.replays_granted == st.grants && st.grants > 0 {
            Ok(format!("{} grants of {} (replays deduplicated), {} short, root total {root_total}", st.grants, size.top_up(), st.short))
        } else {
            Err(format!("root total {root_total}, expected {expected}, {st:?}"))
        });
    }
}
