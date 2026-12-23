//! Spec 02 Phase D: keyed settlement on the DynamoDB ledger (D1), and the partition fault
//! layer with its outbox (D2), and Central and Hierarchical with sub-agents cut off for the middle
//! phase (D3, R8.3), with 3 × 3 workers and with the simulation's team of 10 × 5.
//! Run: cargo test -p emulator-validation --test partition

use emulator_validation::ledger::{Balance, Ledgers, Released, Reservation, Settled, TopUp, res_key, tomb_key};
use emulator_validation::llm::{Llm, Sent, cost, input_token_bound, worst_case};
use emulator_validation::partition::{Flushed, Outbox, Partition, PartitionedLedger, Pending, is_timeout};
use emulator_validation::{Checks, Emulator, sdk_config, setup};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
        d2(&emu, &mut c).await;
        for size in [Size::SMALL, Size::FULL] {
            for s in [Strategy::Central, Strategy::Hierarchical] {
                d3(&emu, s, size, &mut c).await;
            }
        }
        c
    });
    drop(emu);
    checks.exit_code("partition")
}

fn want(got: Balance, (avail, reserved, spent): (i64, i64, i64), what: &str) -> R {
    let want = Balance { avail, reserved, spent };
    if got == want { Ok(format!("{what} {got:?}")) } else { Err(format!("{what} {got:?}, expected {want:?}")) }
}

fn is<T: PartialEq + std::fmt::Debug>(got: T, expected: T, what: &str) -> Result<(), String> {
    if got == expected { Ok(()) } else { Err(format!("{what}: {got:?}, expected {expected:?}")) }
}

async fn d1(emu: &Emulator) -> Checks {
    let mut c = Checks::default();
    let client = aws_sdk_dynamodb::Client::new(&sdk_config(emu).await);
    let l = match Ledgers::create(client, &emu.table()).await {
        Ok(l) => l,
        Err(e) => {
            c.check("D1 create table", Err(e));
            return c;
        }
    };
    c.check("D1 open root 1000", l.open("root", 1_000).await.map(|()| "ok".into()));

    c.check("D1 reserve, settle, and a second settle applies nothing", async {
        is(l.reserve_keyed("root", "a", 100).await?, Reservation::Admitted, "reserve a")?;
        is(l.exists(&res_key("a")).await?, true, "res#a after reserve")?;
        is(l.settle_keyed("root", "a", 100, 60).await?, Settled::Applied, "first settle")?;
        is(l.settle_keyed("root", "a", 100, 60).await?, Settled::AlreadyApplied, "second settle")?;
        is(l.exists(&res_key("a")).await?, false, "res#a after settle")?;
        want(l.balance("root").await?, (940, 0, 60), "root")
    }.await);

    c.check("D1 reserve, release, and a second release applies nothing", async {
        is(l.reserve_keyed("root", "b", 50).await?, Reservation::Admitted, "reserve b")?;
        is(l.release_keyed("root", "b", 50).await?, Released::Released, "first release")?;
        is(l.release_keyed("root", "b", 50).await?, Released::Tombstoned, "second release")?;
        want(l.balance("root").await?, (940, 0, 60), "root")
    }.await);

    c.check("D1 release before reserve tombstones the id; the later reserve is denied", async {
        is(l.release_keyed("root", "c", 70).await?, Released::Tombstoned, "release c")?;
        is(l.exists(&tomb_key("c")).await?, true, "tomb#c")?;
        is(l.reserve_keyed("root", "c", 70).await?, Reservation::Denied, "reserve c")?;
        is(l.exists(&res_key("c")).await?, false, "res#c")?;
        want(l.balance("root").await?, (940, 0, 60), "root")
    }.await);

    c.check("D1 reserve above avail is denied and writes no reservation", async {
        is(l.reserve_keyed("root", "d", 10_000).await?, Reservation::Denied, "reserve d")?;
        is(l.exists(&res_key("d")).await?, false, "res#d")?;
        want(l.balance("root").await?, (940, 0, 60), "root")
    }.await);

    c.check("D1 reusing an open id is refused", async {
        is(l.reserve_keyed("root", "e", 10).await?, Reservation::Admitted, "reserve e")?;
        let again = l.reserve_keyed("root", "e", 10).await;
        is(l.release_keyed("root", "e", 10).await?, Released::Released, "release e")?;
        match again {
            Err(e) => Ok(format!("refused: {e}")),
            Ok(r) => Err(format!("second reserve of an open id returned {r:?}")),
        }
    }.await);

    // A delayed request and its release, sent at the same time: whichever lands first, the
    // money ends up free and no reservation is left open.
    c.check("D1 racing reserve and release leave nothing reserved", async {
        let ids: Vec<String> = (0..20).map(|i| format!("race-{i}")).collect();
        let races: Vec<_> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let (l, id) = (l.clone(), id.clone());
                // Even ids send the reserve first, odd ids the release.
                tokio::spawn(async move {
                    if i % 2 == 0 {
                        tokio::join!(l.reserve_keyed("root", &id, 5), l.release_keyed("root", &id, 5))
                    } else {
                        let (release, reserve) = tokio::join!(l.release_keyed("root", &id, 5), l.reserve_keyed("root", &id, 5));
                        (reserve, release)
                    }
                })
            })
            .collect();
        let mut admitted = 0;
        for race in races {
            let (reserve, release) = race.await.map_err(|e| e.to_string())?;
            if reserve? == Reservation::Admitted {
                admitted += 1;
                is(release?, Released::Released, "release after an admitted reserve")?;
            } else {
                is(release?, Released::Tombstoned, "release before the reserve")?;
            }
        }
        for id in &ids {
            is(l.exists(&res_key(id)).await?, false, id)?;
        }
        want(l.balance("root").await?, (940, 0, 60), "root").map(|s| format!("{s}; {admitted} of 20 reserves admitted and released, the rest denied by a tombstone"))
    }.await);

    // Contention: transactions and plain writes on the same two items at once. A write that
    // loses to a concurrent transaction is tried again, so every one of them must apply.
    c.check("D1 100 top-ups and 100 reserve/settle pairs on the same items at once all apply", async {
        l.open("hot-root", 100_000).await?;
        l.open("hot-sub", 0).await?;
        let mut tasks = Vec::new();
        for i in 0..100 {
            let (l1, l2, token) = (l.clone(), l.clone(), format!("hot-{}-{i}", emu.run_id));
            tasks.push(tokio::spawn(async move { l1.top_up("hot-root", "hot-sub", 100, &token).await.map(|g| g == TopUp::Granted) }));
            tasks.push(tokio::spawn(async move {
                match l2.reserve("hot-root", 300).await? {
                    Reservation::Admitted => l2.settle("hot-root", 300, 200).await.map(|()| true),
                    Reservation::Denied => Ok(false),
                }
            }));
        }
        let mut applied = 0;
        for t in tasks {
            applied += u32::from(t.await.map_err(|e| e.to_string())??);
        }
        is(applied, 200, "operations applied")?;
        want(l.balance("hot-sub").await?, (10_000, 0, 0), "hot-sub")?;
        want(l.balance("hot-root").await?, (100_000 - 10_000 - 20_000, 0, 20_000), "hot-root")
            .map(|s| format!("{s}; {} writes retried after a transaction conflict", l.conflicts_retried()))
    }.await);

    c.check("D1 reservation and tombstone items are not ledgers", async {
        let all = l.all().await?;
        let names: Vec<&str> = all.iter().map(|(pk, _)| pk.as_str()).collect();
        is(names, vec!["hot-root", "hot-sub", "root"], "ledgers")?;
        R::Ok("all() returns only the ledgers".into())
    }.await);
    c
}

/// D2: a call in flight when the cut starts settles through the outbox after heal, once.
async fn d2(emu: &Emulator, c: &mut Checks) {
    let client = aws_sdk_dynamodb::Client::new(&sdk_config(emu).await);
    let l = match Ledgers::create(client, &format!("{}-d2", emu.table())).await {
        Ok(l) => l,
        Err(e) => return c.check("D2 create table", Err(e)),
    };
    let p = Partition::new(2);
    let (cut, other) = (PartitionedLedger::new(l.clone(), p.clone(), 0, "root"), PartitionedLedger::new(l.clone(), p.clone(), 1, "root"));
    let outbox = Outbox::default();
    c.check("D2 cut, queue, heal, flush, re-send", async {
        l.open("root", 1_000).await?;
        l.open("sub-0", 100).await?;
        is(cut.reserve_keyed("root", "x", 200).await?, Reservation::Admitted, "reserve before the cut")?;
        p.cut(0);
        // The call ends while cut: its settlement times out and waits in the outbox. An attempt
        // whose request timed out is released through the outbox too.
        let settle = cut.settle_keyed("root", "x", 200, 120).await;
        is(settle.as_ref().is_err_and(|e| is_timeout(e)), true, "settle while cut")?;
        outbox.push(Pending::Settle { pk: "root".into(), id: "x".into(), w: 200, a: 120 });
        outbox.push(Pending::Release { pk: "root".into(), id: "y".into(), w: 50 });
        is(cut.reserve("sub-0", 30).await?, Reservation::Admitted, "own ledger while cut")?;
        is(other.reserve_keyed("root", "z", 10).await?, Reservation::Admitted, "other sub-agent while cut")?;
        is(outbox.flush(&cut).await?, Flushed { kept: 2, ..Flushed::default() }, "flush while cut")?;
        want(l.balance("root").await?, (790, 210, 0), "root while cut")?;
        p.heal(0);
        let copy = outbox.entries();
        is(outbox.flush(&cut).await?, Flushed { applied: 1, tombstoned: 1, ..Flushed::default() }, "flush after heal")?;
        is(outbox.is_empty(), true, "outbox empty")?;
        // A lost acknowledgement: the same entries are sent again and apply nothing.
        copy.into_iter().for_each(|e| outbox.push(e));
        is(outbox.flush(&cut).await?, Flushed { already_applied: 1, tombstoned: 1, ..Flushed::default() }, "second flush")?;
        is(l.reserve_keyed("root", "y", 50).await?, Reservation::Denied, "the released id's late request")?;
        other.release_keyed("root", "z", 10).await?;
        let blocked = cut.blocked();
        want(l.balance("root").await?, (880, 0, 120), "root").map(|s| format!("{s}; {blocked} operations blocked, none sent"))
    }.await);
}

// ---- D3: Central and Hierarchical, some sub-agents cut off for the middle phase ----

/// A team: sub-agents × workers, budget B in µ$, and the sub-agents that are cut off.
#[derive(Clone, Copy, Debug)]
struct Size {
    subs: usize,
    workers: usize,
    budget: i64,
    cut: &'static [usize],
}

impl Size {
    /// 3 × 3 workers, one cut off; about 50 calls of ≈ $0.0006, as in spec 01 D5.
    const SMALL: Size = Size { subs: 3, workers: 3, budget: 30_000, cut: &[0] };
    /// The simulation's team, 10 × 5 workers, three cut off; B scaled with the workers.
    const FULL: Size = Size { subs: 10, workers: 5, budget: 166_000, cut: &[0, 1, 2] };

    fn label(&self) -> String {
        format!("[{} × {}, {} cut]", self.subs, self.workers, self.cut.len())
    }

    fn top_up(&self) -> i64 {
        self.budget / (4 * self.subs as i64)
    }
}

const MAX_TOKENS: u64 = 64;
/// Hierarchical: the root keeps 75% (spec 01 D5: 50%), so it still holds top-ups at heal.
const ROOT_RESERVE_PCT: i64 = 75;
/// Rounds before and during the cut.
const ROUNDS_BEFORE: usize = 1;
const ROUNDS_CUT: usize = 3;
const MAX_ROUNDS_AFTER: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Strategy {
    Central,
    Hierarchical,
}

#[derive(Debug, Default)]
struct Stats {
    /// Successful reservations, i.e. Converse calls the workers chose to send.
    admitted: u64,
    denied: u64,
    unavailable: u64,
    /// Σ a over every call; what the ledgers must have charged once everything is settled.
    charged: i64,
    queued_settles: u64,
    queued_releases: u64,
    grants: Vec<u64>,
    replays_granted: u64,
    short: u64,
    topups_blocked: u64,
    /// Top-ups the cut-off side sent at heal and the root answered: granted, or root empty.
    heal_granted: u64,
    heal_short: u64,
    /// Calls of the cut-off sub-agents admitted while they were cut, and their Σ a.
    cut_calls: u64,
    cut_charged: i64,
}

struct Team {
    s: Strategy,
    size: Size,
    p: Partition,
    views: Vec<PartitionedLedger>,
    llms: Vec<Llm>,
    outboxes: Vec<Outbox>,
    stats: Mutex<Stats>,
    seq: AtomicU64,
    root_empty: AtomicBool,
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
    Unavailable,
}

/// Two barriers the test controller uses to cut the link while calls are in flight: workers
/// wait at the first after their model call and before settling, then at the second.
type Gate = Option<(Arc<Barrier>, Arc<Barrier>)>;

async fn pass(gate: &Gate) {
    if let Some((a, b)) = gate {
        a.wait().await;
        b.wait().await;
    }
}

/// Sends the call and returns its actual cost, as `Llm::call` would settle it: a if the
/// usage is within the bound, w otherwise.
async fn call_cost(t: &Team, sub: usize, worker: usize, w: i64) -> Result<i64, String> {
    let bound = input_token_bound(None, &[&prompt(sub, worker)]);
    Ok(match t.llms[sub].converse(None, &prompt(sub, worker), MAX_TOKENS).await? {
        Sent::Reply { input_tokens, output_tokens, .. } => {
            let a = cost(input_tokens, output_tokens);
            if input_tokens <= bound && output_tokens <= MAX_TOKENS && a <= w { a } else { w }
        }
        Sent::Failed(_) => w,
    })
}

async fn attempt(t: &Team, sub: usize, worker: usize, gate: Gate) -> Result<Attempt, String> {
    let w = w_call();
    let view = &t.views[sub];
    let cut_now = t.p.is_cut(sub);
    match t.s {
        Strategy::Central => {
            let id = format!("d3-{}-{}", t.run_id, t.seq.fetch_add(1, Ordering::SeqCst));
            match view.reserve_keyed("root", &id, w).await {
                Err(e) if is_timeout(&e) => {
                    // R3.1: an unavailability denial. The request may have reserved; release it.
                    t.outboxes[sub].push(Pending::Release { pk: "root".into(), id, w });
                    {
                        let mut st = t.stats.lock().expect("stats");
                        st.unavailable += 1;
                        st.queued_releases += 1;
                    }
                    pass(&gate).await;
                    return Ok(Attempt::Unavailable);
                }
                Err(e) => return Err(e),
                Ok(Reservation::Denied) => {
                    t.stats.lock().expect("stats").denied += 1;
                    pass(&gate).await;
                    return Ok(Attempt::Denied);
                }
                Ok(Reservation::Admitted) => {}
            }
            let a = call_cost(t, sub, worker, w).await?;
            record_call(t, a, cut_now);
            pass(&gate).await;
            match view.settle_keyed("root", &id, w, a).await {
                Ok(Settled::Applied) => {}
                Ok(Settled::AlreadyApplied) => return Err(format!("first settle of {id} found it applied")),
                Err(e) if is_timeout(&e) => {
                    t.outboxes[sub].push(Pending::Settle { pk: "root".into(), id, w, a });
                    t.stats.lock().expect("stats").queued_settles += 1;
                }
                Err(e) => return Err(e),
            }
            Ok(Attempt::Called)
        }
        Strategy::Hierarchical => {
            if view.reserve(&own(sub), w).await? == Reservation::Denied {
                t.stats.lock().expect("stats").denied += 1;
                top_up(t, sub).await?;
                pass(&gate).await;
                return Ok(Attempt::Denied);
            }
            let a = call_cost(t, sub, worker, w).await?;
            record_call(t, a, cut_now);
            pass(&gate).await;
            view.settle(&own(sub), w, a).await?;
            // R3.3: ask for a top-up when below two maximum worst cases.
            if view.balance(&own(sub)).await?.avail < 2 * w {
                top_up(t, sub).await?;
            }
            Ok(Attempt::Called)
        }
    }
}

fn record_call(t: &Team, a: i64, cut_now: bool) {
    let mut st = t.stats.lock().expect("stats");
    st.admitted += 1;
    st.charged += a;
    if cut_now {
        st.cut_calls += 1;
        st.cut_charged += a;
    }
}

/// A top-up from the root, sent twice with the same token (spec 01 R8.5). Blocked while cut.
async fn top_up(t: &Team, sub: usize) -> Result<(), String> {
    if t.root_empty.load(Ordering::SeqCst) {
        return Ok(());
    }
    // Unique per team size: a token reused with other parameters within 10 minutes is refused.
    let token = format!("d3-{}-{}x{}-{}", t.run_id, t.size.subs, t.size.workers, t.seq.fetch_add(1, Ordering::SeqCst));
    let view = &t.views[sub];
    match view.top_up("root", &own(sub), t.size.top_up(), &token).await {
        Err(e) if is_timeout(&e) => t.stats.lock().expect("stats").topups_blocked += 1,
        Err(e) => return Err(e),
        Ok(TopUp::SourceShort) => {
            t.root_empty.store(true, Ordering::SeqCst);
            t.stats.lock().expect("stats").short += 1;
        }
        Ok(TopUp::Granted) => {
            let replay = view.top_up("root", &own(sub), t.size.top_up(), &token).await?;
            let mut st = t.stats.lock().expect("stats");
            st.grants[sub] += 1;
            st.replays_granted += u64::from(replay == TopUp::Granted);
        }
    }
    Ok(())
}

/// Every worker makes one attempt, concurrently. With `cut_mid_call`, the cut-off sub-agents
/// are cut off after their workers' model calls and before their settlements.
async fn round(t: &Arc<Team>, cut_mid_call: bool) -> Result<Vec<Attempt>, String> {
    let n = t.size.workers * t.size.cut.len() + 1;
    let gate = cut_mid_call.then(|| (Arc::new(Barrier::new(n)), Arc::new(Barrier::new(n))));
    let mut tasks = Vec::new();
    for sub in 0..t.size.subs {
        for worker in 0..t.size.workers {
            let (t, g) = (t.clone(), if t.size.cut.contains(&sub) { gate.clone() } else { None });
            tasks.push(tokio::spawn(async move { attempt(&t, sub, worker, g).await }));
        }
    }
    if let Some((a, b)) = &gate {
        a.wait().await;
        t.size.cut.iter().for_each(|&sub| t.p.cut(sub));
        b.wait().await;
    }
    let mut out = Vec::new();
    for task in tasks {
        out.push(task.await.map_err(|e| e.to_string())??);
    }
    Ok(out)
}

/// Sums of the flushes of several outboxes.
fn add(a: Flushed, b: Flushed) -> Flushed {
    Flushed { applied: a.applied + b.applied, already_applied: a.already_applied + b.already_applied, tombstoned: a.tombstoned + b.tombstoned, kept: a.kept + b.kept }
}

/// At heal, each cut-off sub-agent asks the root for a top-up at once, as one that reconnects
/// with a low balance would (granted ones are sent twice with the same token, as everywhere).
async fn heal_top_ups(t: &Team) -> Result<(), String> {
    for &sub in t.size.cut {
        let token = format!("d3-{}-{}x{}-heal-{sub}", t.run_id, t.size.subs, t.size.workers);
        let view = &t.views[sub];
        match view.top_up("root", &own(sub), t.size.top_up(), &token).await? {
            TopUp::Granted => {
                let replay = view.top_up("root", &own(sub), t.size.top_up(), &token).await?;
                let mut st = t.stats.lock().expect("stats");
                st.grants[sub] += 1;
                st.replays_granted += u64::from(replay == TopUp::Granted);
                st.heal_granted += 1;
            }
            TopUp::SourceShort => t.stats.lock().expect("stats").heal_short += 1,
        }
    }
    Ok(())
}

async fn flush_all(t: &Team) -> Result<Flushed, String> {
    let mut f = Flushed::default();
    for &sub in t.size.cut {
        f = add(f, t.outboxes[sub].flush(&t.views[sub]).await?);
    }
    Ok(f)
}

async fn d3(emu: &Emulator, s: Strategy, size: Size, c: &mut Checks) {
    let name = |check: &str| format!("D3 {s:?} {} {check}", size.label());
    let (subs, b_total, cut_set) = (size.subs, size.budget, size.cut);
    let config = sdk_config(emu).await;
    let table = format!("{}-d3-{}-{}x{}", emu.table(), format!("{s:?}").to_lowercase(), size.subs, size.workers);
    let l = match Ledgers::create(aws_sdk_dynamodb::Client::new(&config), &table).await {
        Ok(l) => l,
        Err(e) => return c.check(&name("create table"), Err(e)),
    };
    let model = std::env::var("BEDROCK_MODEL_ID").unwrap_or_else(|_| "us.amazon.nova-micro-v1:0".into());
    let p = Partition::new(subs);
    let t = Arc::new(Team {
        s,
        size,
        p: p.clone(),
        views: (0..subs).map(|sub| PartitionedLedger::new(l.clone(), p.clone(), sub, "root")).collect(),
        // One client per sub-agent, so each sub-agent's Converse calls are counted apart.
        llms: (0..subs).map(|_| Llm::new(aws_sdk_bedrockruntime::Client::new(&config), model.clone())).collect(),
        outboxes: (0..subs).map(|_| Outbox::default()).collect(),
        stats: Mutex::new(Stats { grants: vec![0; subs], ..Stats::default() }),
        seq: AtomicU64::new(0),
        root_empty: AtomicBool::new(false),
        run_id: emu.run_id.clone(),
    });
    let share = match s {
        Strategy::Central => 0,
        Strategy::Hierarchical => (b_total - b_total * ROOT_RESERVE_PCT / 100) / subs as i64,
    };
    let opened = async {
        l.open("root", b_total - share * subs as i64).await?;
        for sub in 0..subs {
            l.open(&own(sub), share).await?;
        }
        Ok::<_, String>(())
    };
    if let Err(e) = opened.await {
        return c.check(&name("open ledgers"), Err(e));
    }

    // Before, cut (the first cut round cuts in mid-call), healed until exhaustion.
    let phases = async {
        for _ in 0..ROUNDS_BEFORE {
            round(&t, false).await?;
        }
        // Totals over the cut-off sub-agents.
        let cut_total = async || -> Result<i64, String> {
            let mut sum = 0;
            for &sub in cut_set {
                sum += l.balance(&own(sub)).await?.total();
            }
            Ok(sum)
        };
        let sent = || cut_set.iter().map(|&sub| t.llms[sub].calls_sent()).sum::<u64>();
        let grants = || { let st = t.stats.lock().expect("stats"); cut_set.iter().map(|&sub| st.grants[sub]).sum::<u64>() };
        let cut_total0 = cut_total().await?;
        let grants_at_cut = grants();
        let sent_before_cut = sent();
        round(&t, true).await?;
        let sent_at_cut = sent();
        for _ in 1..ROUNDS_CUT {
            round(&t, false).await?;
            flush_all(&t).await?; // kept: still cut
        }
        let cut = (sent_before_cut, sent_at_cut, sent(), cut_total().await? - cut_total0);
        let grants_at_heal = grants();
        cut_set.iter().for_each(|&sub| p.heal(sub));
        if s == Strategy::Hierarchical {
            heal_top_ups(&t).await?;
        }
        let copies: Vec<_> = cut_set.iter().map(|&sub| t.outboxes[sub].entries()).collect();
        let flushed = flush_all(&t).await?;
        let after_flush = l.all().await?;
        for (&sub, copy) in cut_set.iter().zip(copies) {
            copy.into_iter().for_each(|e| t.outboxes[sub].push(e));
        }
        let reflushed = flush_all(&t).await?;
        let after_reflush = l.all().await?;
        let mut rounds_after = 0;
        loop {
            let out = round(&t, false).await?;
            rounds_after += 1;
            let idle = !out.contains(&Attempt::Called);
            if (idle && (s == Strategy::Central || t.root_empty.load(Ordering::SeqCst))) || rounds_after == MAX_ROUNDS_AFTER {
                break;
            }
        }
        Ok::<_, String>((cut, (grants_at_cut, grants_at_heal, grants()), flushed, reflushed, after_flush == after_reflush, rounds_after))
    };
    let (cut, (grants_at_cut, grants_at_heal, grants_at_end), flushed, reflushed, reflush_unchanged, rounds_after) = match phases.await {
        Ok(x) => x,
        Err(e) => return c.check(&name("workers ran without errors"), Err(e)),
    };
    let st = std::mem::take(&mut *t.stats.lock().expect("stats"));
    c.check(&name("workers ran without errors"), Ok(format!(
        "{} × {} workers; rounds {ROUNDS_BEFORE} before, {ROUNDS_CUT} cut, {rounds_after} after heal; {} calls, {} denials, {} unavailable; {} writes retried after a transaction conflict",
        size.subs, size.workers, st.admitted, st.denied, st.unavailable, l.conflicts_retried()
    )));
    let all = match l.all().await {
        Ok(a) => a,
        Err(e) => return c.check(&name("read ledgers"), Err(e)),
    };
    let (sum_spent, sum_reserved): (i64, i64) = all.iter().fold((0, 0), |(s, r), (_, b)| (s + b.spent, r + b.reserved));
    let total: i64 = all.iter().map(|(_, b)| b.total()).sum();
    let (sent_before_cut, sent_at_cut, sent_at_heal, cut_total_delta) = cut;

    match s {
        Strategy::Central => {
            c.check(&name("no Converse call from the cut-off side while cut"), if sent_at_heal == sent_at_cut && sent_at_cut > sent_before_cut {
                Ok(format!("{} calls in flight at the cut, 0 while cut, {} unavailability denials", sent_at_cut - sent_before_cut, st.unavailable))
            } else {
                Err(format!("calls sent before {sent_before_cut}, at cut {sent_at_cut}, at heal {sent_at_heal}"))
            });
            let expected = Flushed { applied: st.queued_settles, tombstoned: st.queued_releases, ..Flushed::default() };
            c.check(&name("settlements made while cut are applied once after heal"), if flushed == expected && st.queued_settles > 0 {
                Ok(format!("{} settlements applied, {} releases tombstoned (their requests were never sent)", st.queued_settles, st.queued_releases))
            } else {
                Err(format!("flush {flushed:?}, expected {expected:?}"))
            });
            let expected = Flushed { already_applied: st.queued_settles, tombstoned: st.queued_releases, ..Flushed::default() };
            c.check(&name("a second flush applies nothing"), if reflushed == expected && reflush_unchanged {
                Ok(format!("{reflushed:?}, ledgers unchanged"))
            } else {
                Err(format!("second flush {reflushed:?}, expected {expected:?}, ledgers unchanged: {reflush_unchanged}"))
            });
        }
        Strategy::Hierarchical => {
            c.check(&name("the cut-off sub-agents spend only their own ledgers while cut"), if cut_total_delta == 0 && st.cut_calls > 0 && st.topups_blocked > 0 && grants_at_heal == grants_at_cut {
                Ok(format!("{} calls while cut charged {} to their own ledgers, whose totals did not change; {} top-ups blocked, none sent", st.cut_calls, st.cut_charged, st.topups_blocked))
            } else {
                Err(format!("own total changed by {cut_total_delta}, {} calls while cut charged {}, top-ups blocked {}, grants {grants_at_cut} → {grants_at_heal}", st.cut_calls, st.cut_charged, st.topups_blocked))
            });
            let root_total = all.iter().find(|(pk, _)| pk == "root").map_or(-1, |(_, b)| b.total());
            let granted: u64 = st.grants.iter().sum();
            let expected = (b_total - share * subs as i64) - granted as i64 * size.top_up();
            let answered = st.heal_granted + st.heal_short;
            c.check(&name("top-ups reach the root again after heal, each applied once although sent twice"), if answered == cut_set.len() as u64 && root_total == expected && st.replays_granted == granted {
                Ok(format!("at heal {answered} of {} requests answered ({} granted, {} root empty); {} top-ups of the cut-off side after heal; {granted} grants in all, root total {root_total}",
                    cut_set.len(), st.heal_granted, st.heal_short, grants_at_end - grants_at_heal))
            } else {
                Err(format!("grants {:?} (at heal {grants_at_heal}), root total {root_total}, expected {expected}, replays granted {}", st.grants, st.replays_granted))
            });
        }
    }
    c.check(&name("Σ spent + Σ reserved ≤ B, nothing reserved, every avail ≥ 0"), if sum_spent + sum_reserved <= b_total && sum_reserved == 0 && all.iter().all(|(_, b)| b.avail >= 0) {
        Ok(format!("spent {sum_spent} + reserved {sum_reserved} ≤ {b_total}"))
    } else {
        Err(format!("{all:?}"))
    });
    c.check(&name("conservation, and every call charged exactly once"), if total == b_total && sum_spent == st.charged {
        Ok(format!("total {total}, Σ spent {sum_spent} = Σ a of the calls"))
    } else {
        Err(format!("total {total}, Σ spent {sum_spent}, Σ a {}", st.charged))
    });
    let sent: u64 = t.llms.iter().map(Llm::calls_sent).sum();
    c.check(&name("Converse calls sent = successful reservations"), if sent == st.admitted { Ok(format!("{sent}")) } else { Err(format!("sent {sent}, reservations {}", st.admitted)) });
    let w = w_call();
    let root_left = all.iter().find(|(pk, _)| pk == "root").map_or(0, |(_, b)| b.avail);
    let exhausted = all.iter().filter(|(pk, _)| s == Strategy::Central || pk != "root").all(|(_, b)| b.avail < w)
        && (s == Strategy::Central || root_left < size.top_up());
    c.check(&name("run ends exhausted: no ledger can admit another call"), if exhausted {
        Ok(format!("w {w}, avail {:?}", all.iter().map(|(pk, b)| (pk.as_str(), b.avail)).collect::<Vec<_>>()))
    } else {
        Err(format!("w {w}, {all:?}, {rounds_after} rounds after heal"))
    });
}
