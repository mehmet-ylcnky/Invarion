//! Spec 01: deterministic discrete-event simulation of an orchestrator and its
//! sub-agents sharing one LLM budget, under four enforcement strategies
//! (Central, StaticQuota, Hierarchical, Optimistic).
//!
//! Standard library only (R11.2). Money is integer micro-dollars (R2.1).
//! Time is integer microseconds: the spec states latencies in ms, and µs lets
//! the 1 ms local round trip split into two 0.5 ms hops.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

/// Simulated time in microseconds.
pub type Micros = u64;
/// Money in micro-dollars.
pub type Money = i64;

pub const MS: Micros = 1_000;
/// Interval of the budget timeline in `RunResult::timeline`.
pub const TIMELINE_STEP: Micros = 10_000 * MS;
const ROOT: usize = 0;

// ---------------------------------------------------------------------------
// Scenario

/// All parameters of one run (design 3.2). Prices are illustrative (R1.4).
#[derive(Clone, Debug)]
pub struct Scenario {
    pub name: &'static str,
    pub sub_agents: usize,
    pub workers_per_sub: usize,
    /// Mean think time of the rank-1 sub-agent; rank r has `think_ms · r^skew` (R1.2).
    pub think_ms: f64,
    pub skew: f64,
    /// Input tokens are uniform in this inclusive range (R1.3).
    pub input_tokens: (u64, u64),
    /// Output tokens are uniform in `min_output_tokens..=max_tokens` (R1.3).
    pub min_output_tokens: u64,
    pub max_tokens: u64,
    /// µ$ per token: 3 $/M input, 15 $/M output (R1.4).
    pub price_in: Money,
    pub price_out: Money,
    /// Call duration = base + per_output_token · output_tokens (R1.5).
    pub call_base_ms: u64,
    pub call_per_output_token_ms: u64,
    pub retry_ms: u64,
    /// Round trip between a worker and its own ledger (R3.5).
    pub local_rtt_ms: u64,
    /// One-way latency L between a sub-agent ledger and the root (R3.5).
    pub root_one_way_ms: u64,
    pub duration_ms: u64,
    /// B = floor(D · num / den); default 2/3, i.e. D/B = 1.5 (R2.4, R6.4).
    pub budget_fraction: (Money, Money),
    /// Hierarchical: share of B the root keeps (R3.3).
    pub root_reserve_pct: u64,
    /// Hierarchical: a top-up is B / (topup_divisor · K) (R3.3).
    pub topup_divisor: u64,
    pub backoff_ms: u64,
    /// Optimistic: sync period (R3.4).
    pub sync_ms: u64,
    /// Spec 02: intervals in which links between sub-agents and the root are cut. Empty in spec 01.
    pub partitions: Vec<Partition>,
    /// Spec 02 R3: how long a sender waits for a reply from across the cut before it gives up.
    /// Used only when a message is lost; must exceed every round trip (checked in `with_partition`).
    pub timeout_ms: u64,
    /// Spec 02 R3.5: the outbox re-sends unacknowledged settlements and releases this often.
    pub outbox_retry_ms: u64,
    /// Spec 02 R5: the partition whose interval and cut-off side the window metrics measure. Set
    /// by `with_partition` and kept by `without_partitions`, so the paired run measures the same.
    pub window: Option<Partition>,
    /// Spec 03: sub-agents that crash. Empty in specs 01 and 02.
    pub crashes: Vec<Crash>,
    /// Spec 03: heartbeats, failure detection and revocation (Central and Hierarchical).
    pub reclaim: bool,
    /// Spec 03: a ledger admits only requests of its current epoch (`false`: the check is off).
    pub epochs: bool,
    pub heartbeat_ms: u64,
    pub detect_ms: u64,
    /// Spec 03: a revoked sub-agent is replaced this long after its money is back at the root.
    pub replace_ms: Option<u64>,
    /// Spec 04 R2: the rule that sets the amount held at admission.
    pub policy: Policy,
    /// Spec 04 R3.1: the ledger's input estimate is ceil(input · pct / 100).
    pub input_bound_pct: u64,
    /// Spec 04 R3.2: the ledger computes holds at pct / 100 × the provider's prices.
    pub ledger_price_pct: u64,
    /// Spec 04 R3.3: the provider's prices become pct / 100 × the list prices for calls admitted
    /// from this time on; the ledger is not told.
    pub price_rise: Option<(Micros, u64)>,
    /// Spec 04 R1.4: the max_tokens the ledger uses for w; None = `max_tokens`. The output
    /// distribution does not depend on it.
    pub output_cap: Option<u64>,
    /// Spec 05 R2: per mille of admitted calls whose worker never learns the outcome (0: none).
    pub unknown_permille: u64,
    /// Spec 05 R2.2: % of uncertain calls that ran (and are billed).
    pub ran_pct: u64,
    /// Spec 05 R2.3: the worker of an uncertain call sees a timeout this long after admission.
    pub call_timeout_ms: u64,
    /// Spec 05 R2.5: a usage record reaches the deciding ledger this long after the call ends;
    /// % of records that never arrive.
    pub record_ms: u64,
    pub missing_pct: u64,
    /// Spec 05 R3.3: Reconcile waits this long after the timeout before it releases a hold.
    pub deadline_ms: u64,
    /// Spec 05 R2.4: the worker retries an uncertain call's request.
    pub retry_unknown: bool,
    /// Spec 05 R3: what the ledger does at an uncertain call's timeout.
    pub outcome: OutcomePolicy,
}

/// Spec 05 R3: the ledger's rule for a call whose outcome its worker never learned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutcomePolicy {
    /// Free the hold, charge nothing, ignore records (Agensh).
    Release,
    /// Charge the hold (study 03).
    WorstCase,
    /// Keep the hold until the usage record (settle at its cost) or the deadline (release).
    Reconcile,
    /// Free the hold; charge the record's cost when it arrives.
    ReleaseCorrect,
}

/// Spec 04 R2: how much a ledger holds when it admits a call. Quantiles in per mille.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    /// The ledger's estimate of the true worst case (studies 01–03).
    WorstCase,
    /// The q-quantile of the output distribution instead of the cap.
    Quantile(u64),
    /// The running q-quantile of the outputs settled so far; the cap during warm-up.
    Adaptive(u64),
    /// Nothing (Agensh); a ledger admits while its available balance is above zero.
    None,
}

/// Spec 04 R2.3: settled calls before the adaptive policy trusts its histogram.
pub const ADAPTIVE_WARMUP: u64 = 20;
/// Spec 04 design 3.1: bins of the adaptive policy's output histogram.
const ADAPTIVE_BINS: usize = 64;

/// Spec 03 R2.1: the sub-agents of the given demand ranks crash at `at`: they and their
/// workers stop for good; calls in flight never settle. Their ledgers keep their state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crash {
    pub ranks: Vec<usize>,
    pub at: Micros,
}

/// One case of spec 02's protocol (design 3.3). Labels have no commas, for the CSV.
#[derive(Clone, Debug)]
pub struct PartitionCase {
    pub group: &'static str,
    pub label: String,
    pub sc: Scenario,
}

/// Spec 02's protocol (design 3.3, R6.1, R6.3). Each case's no-partition partner is
/// `sc.without_partitions()`.
pub fn partition_protocol() -> Vec<PartitionCase> {
    const S: Micros = 1_000_000;
    let window = |ranks: &[usize], from: u64, to: Option<u64>| Partition::new(ranks.iter().copied(), from * S, to.map(|t| t * S));
    let (busy, quiet) = (&[1, 2, 3][..], &[8, 9, 10][..]);
    let base = |sc: Scenario, ranks: &[usize]| sc.with_partition(window(ranks, 120, Some(420)));
    let mut list = Vec::new();
    let mut add = |group, label: String, sc| list.push(PartitionCase { group, label, sc });
    add("base", "busiest cut off".into(), base(Scenario::skewed(), busy));
    add("base", "quietest cut off".into(), base(Scenario::skewed(), quiet));
    add("base", "uniform".into(), base(Scenario::uniform(), busy));
    for d in [30, 120, 300] {
        add("duration", format!("{d} s"), Scenario::skewed().with_partition(window(busy, 120, Some(120 + d))));
    }
    add("duration", "to the end".into(), Scenario::skewed().with_partition(window(busy, 120, None)));
    for n in [1, 3, 5] {
        let ranks: Vec<usize> = (1..=n).collect();
        add("size", format!("{n} cut off"), base(Scenario::skewed(), &ranks));
    }
    add("late start", "450-750 s".into(), Scenario::skewed().with_partition(window(busy, 450, Some(750))));
    add("full outage", "120-240 s".into(), Scenario::skewed().with_partition(Partition::full_outage(10, 120 * S, Some(240 * S))));
    for (side, ranks) in [("busiest", busy), ("quietest", quiet)] {
        for pct in [25, 50, 75] {
            for div in [8, 4, 2] {
                let mut sc = Scenario::skewed();
                sc.root_reserve_pct = pct;
                sc.topup_divisor = div;
                add("reserve and top-up", format!("{side} cut off / reserve {pct}% / top-up B/({div}K)"), base(sc, ranks));
            }
        }
    }
    for ms in [250, 1_000, 4_000] {
        let mut sc = Scenario::skewed();
        sc.sync_ms = ms;
        add("sync interval", format!("sync = {ms} ms"), base(sc, busy));
    }
    for ms in [500, 2_000, 10_000] {
        let mut sc = Scenario::skewed();
        sc.timeout_ms = ms;
        add("timeout", format!("timeout = {ms} ms"), base(sc, busy));
    }
    list
}

/// Spec 03's protocol (design 3.2, R6.1, R6.2). Each case's paired run is
/// `sc.without_crashes()`: the same scenario, partitions included, with no crash and no reclaim.
pub fn crash_protocol() -> Vec<PartitionCase> {
    const S: Micros = 1_000_000;
    let (busy, quiet) = (&[1, 2, 3][..], &[8, 9, 10][..]);
    let crash = |sc: Scenario, ranks: &[usize], at_s: u64| sc.with_crash(Crash { ranks: ranks.to_vec(), at: at_s * S });
    let base = |sc: Scenario, ranks: &[usize]| crash(sc, ranks, 120).with_reclaim(30_000);
    let mut list = Vec::new();
    let mut add = |group, label: String, sc| list.push(PartitionCase { group, label, sc });
    add("base", "busiest crash".into(), base(Scenario::skewed(), busy));
    add("base", "quietest crash".into(), base(Scenario::skewed(), quiet));
    add("base", "uniform".into(), base(Scenario::uniform(), busy));
    for at in [120, 450, 750] {
        add("crash time", format!("{at} s"), crash(Scenario::skewed(), quiet, at).with_reclaim(30_000));
    }
    for (label, ranks) in [("1 crash", &[8][..]), ("3 crash", quiet), ("5 crash", &[6, 7, 8, 9, 10][..])] {
        add("number", label.into(), base(Scenario::skewed(), ranks));
    }
    for ms in [10_000, 30_000, 120_000] {
        add("detection", format!("detect = {} s", ms / 1_000), crash(Scenario::skewed(), quiet, 120).with_reclaim(ms));
    }
    for (side, ranks) in [("busiest", busy), ("quietest", quiet)] {
        for pct in [25, 50, 75] {
            let mut sc = Scenario::skewed();
            sc.root_reserve_pct = pct;
            add("reserve", format!("{side} crash / reserve {pct}%"), base(sc, ranks));
        }
    }
    let mut sc = base(Scenario::skewed(), busy);
    sc.replace_ms = Some(10_000);
    add("replacement", "busiest crash / replaced after 10 s".into(), sc);
    add("no reclaim", "quietest crash / no detection".into(), crash(Scenario::skewed(), quiet, 120));
    for epochs in [true, false] {
        let mut sc = Scenario::skewed().with_partition(Partition::new(busy.iter().copied(), 120 * S, Some(420 * S))).with_reclaim(30_000);
        sc.replace_ms = Some(10_000);
        sc.epochs = epochs;
        add("false suspicion", format!("busiest cut off 120-420 s / epochs {}", if epochs { "on" } else { "off" }), sc);
    }
    list
}

/// Spec 05's protocol (design 3.2). Each case's paired run is `sc.with_known_outcomes()`.
pub fn outcome_protocol() -> Vec<PartitionCase> {
    use OutcomePolicy::{Reconcile, Release, ReleaseCorrect, WorstCase};
    let label = |p: OutcomePolicy| match p {
        Release => "release",
        WorstCase => "worst case",
        Reconcile => "reconcile",
        ReleaseCorrect => "release then correct",
    };
    let base = |mut sc: Scenario, p: OutcomePolicy| {
        sc.unknown_permille = 50;
        sc.outcome = p;
        sc
    };
    let all = [Release, WorstCase, Reconcile, ReleaseCorrect];
    let mut list = Vec::new();
    let mut add = |group, label: String, sc| list.push(PartitionCase { group, label, sc });
    for p in all {
        add("policy", label(p).to_string(), base(Scenario::skewed(), p));
    }
    for p in all {
        add("policy uniform", format!("uniform / {}", label(p)), base(Scenario::uniform(), p));
    }
    for pm in [10, 200] {
        for p in all {
            let mut sc = base(Scenario::skewed(), p);
            sc.unknown_permille = pm;
            add("share uncertain", format!("p {}% / {}", pm / 10, label(p)), sc);
        }
    }
    for ran in [10, 90] {
        for p in [Release, WorstCase, Reconcile] {
            let mut sc = base(Scenario::skewed(), p);
            sc.ran_pct = ran;
            add("share ran", format!("ran {ran}% / {}", label(p)), sc);
        }
    }
    for r in [10, 300, 900] {
        for p in [Reconcile, ReleaseCorrect] {
            let mut sc = base(Scenario::skewed(), p);
            sc.record_ms = r * 1_000;
            sc.deadline_ms = (r + 60) * 1_000;
            add("record delay", format!("record {r} s / {}", label(p)), sc);
        }
    }
    let mut sc = base(Scenario::skewed(), Reconcile);
    sc.record_ms = 300_000;
    sc.deadline_ms = 60_000;
    add("short deadline", "record 300 s deadline 60 s / reconcile".into(), sc);
    for p in [Reconcile, ReleaseCorrect] {
        let mut sc = base(Scenario::skewed(), p);
        sc.missing_pct = 10;
        add("missing records", format!("missing 10% / {}", label(p)), sc);
    }
    for p in [Release, WorstCase, Reconcile] {
        let mut sc = base(Scenario::skewed(), p);
        sc.retry_unknown = false;
        add("no retry", format!("no retry / {}", label(p)), sc);
    }
    for t in [35, 180] {
        for p in [ReleaseCorrect, Reconcile] {
            let mut sc = base(Scenario::skewed(), p);
            sc.call_timeout_ms = t * 1_000;
            add("timeout", format!("timeout {t} s / {}", label(p)), sc);
        }
    }
    list
}

/// Spec 04's protocol (design 3.2). Each case's paired run is `sc.with_exact_estimate()`.
pub fn estimate_protocol() -> Vec<PartitionCase> {
    let with = |mut sc: Scenario, policy: Policy| {
        sc.policy = policy;
        sc
    };
    let label = |p: Policy| match p {
        Policy::WorstCase => "worst case".to_string(),
        Policy::Quantile(q) => format!("q{}", q / 10),
        Policy::Adaptive(q) => format!("adaptive q{}", q / 10),
        Policy::None => "none".to_string(),
    };
    let mut list = Vec::new();
    let mut add = |group, label: String, sc| list.push(PartitionCase { group, label, sc });
    for p in [Policy::WorstCase, Policy::Quantile(500), Policy::Quantile(900), Policy::Quantile(950), Policy::Quantile(990), Policy::Adaptive(950), Policy::None] {
        add("policy", label(p), with(Scenario::skewed(), p));
    }
    for p in [Policy::WorstCase, Policy::Quantile(950), Policy::Adaptive(950), Policy::None] {
        add("policy uniform", format!("uniform / {}", label(p)), with(Scenario::uniform(), p));
    }
    for pct in [80, 90, 110, 150] {
        let mut sc = Scenario::skewed();
        sc.input_bound_pct = pct;
        add("input bound", format!("input bound {pct}%"), sc);
    }
    for pct in [90, 110] {
        let mut sc = Scenario::skewed();
        sc.ledger_price_pct = pct;
        add("price", format!("ledger prices {pct}%"), sc);
    }
    let mut sc = Scenario::skewed();
    sc.price_rise = Some((450 * 1_000_000, 110));
    add("price", "provider +10% at 450 s".into(), sc);
    for cap in [32_000, 128_000] {
        for p in [Policy::WorstCase, Policy::Quantile(950), Policy::Adaptive(950), Policy::None] {
            let mut sc = with(Scenario::skewed(), p);
            sc.output_cap = Some(cap);
            add("output cap", format!("cap {}k / {}", cap / 1_000, label(p)), sc);
        }
    }
    for (mean_k, hi) in [(32, 63_000), (128, 255_000)] {
        for p in [Policy::WorstCase, Policy::None] {
            let mut sc = with(Scenario::skewed(), p);
            sc.input_tokens = (1_000, hi);
            add("input size", format!("input {mean_k}k / {}", label(p)), sc);
        }
    }
    for m in [2, 10] {
        for p in [Policy::Quantile(950), Policy::None] {
            let mut sc = with(Scenario::skewed(), p);
            sc.workers_per_sub = m;
            add("concurrency", format!("M = {m} / {}", label(p)), sc);
        }
    }
    list
}

/// Spec 02 R2.1: the links between the sub-agents of the given demand ranks and the root are cut
/// from `start` (inclusive) to `end` (exclusive); `end = None` means until the end of the run.
/// Links between a worker and its own sub-agent's ledger are never cut (R2.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Partition {
    /// Demand ranks of the cut-off sub-agents, 1 = highest demand.
    pub ranks: Vec<usize>,
    pub start: Micros,
    pub end: Option<Micros>,
}

impl Partition {
    pub fn new(ranks: impl IntoIterator<Item = usize>, start: Micros, end: Option<Micros>) -> Self {
        Self { ranks: ranks.into_iter().collect(), start, end }
    }

    /// A partition that cuts every one of `sub_agents` sub-agents off from the root.
    pub fn full_outage(sub_agents: usize, start: Micros, end: Option<Micros>) -> Self {
        Self::new(1..=sub_agents, start, end)
    }

    fn cuts(&self, sub: usize, t: Micros) -> bool {
        self.ranks.contains(&(sub + 1)) && t >= self.start && self.end.is_none_or(|end| t < end)
    }
}

impl Scenario {
    fn base(name: &'static str, skew: f64) -> Self {
        Self {
            name,
            sub_agents: 10,
            workers_per_sub: 5,
            think_ms: 10_000.0,
            skew,
            input_tokens: (1_000, 8_000),
            min_output_tokens: 100,
            max_tokens: 2_048,
            price_in: 3,
            price_out: 15,
            call_base_ms: 400,
            call_per_output_token_ms: 15,
            retry_ms: 5_000,
            local_rtt_ms: 1,
            root_one_way_ms: 20,
            duration_ms: 900_000,
            budget_fraction: (2, 3),
            root_reserve_pct: 50,
            topup_divisor: 4,
            backoff_ms: 30_000,
            sync_ms: 1_000,
            partitions: Vec::new(),
            timeout_ms: 2_000,
            outbox_retry_ms: 1_000,
            window: None,
            crashes: Vec::new(),
            reclaim: false,
            epochs: true,
            heartbeat_ms: 5_000,
            detect_ms: 30_000,
            replace_ms: None,
            policy: Policy::WorstCase,
            input_bound_pct: 100,
            ledger_price_pct: 100,
            price_rise: None,
            output_cap: None,
            unknown_permille: 0,
            ran_pct: 50,
            call_timeout_ms: 60_000,
            record_ms: 60_000,
            missing_pct: 0,
            deadline_ms: 120_000,
            retry_unknown: true,
            outcome: OutcomePolicy::Reconcile,
        }
    }

    pub fn uniform() -> Self {
        Self::base("uniform", 0.0)
    }

    pub fn skewed() -> Self {
        Self::base("skewed", 1.5)
    }

    pub fn with_root_latency(mut self, one_way_ms: u64) -> Self {
        self.root_one_way_ms = one_way_ms;
        self
    }

    pub fn workers(&self) -> usize {
        self.sub_agents * self.workers_per_sub
    }

    /// Adds a partition after checking it against this scenario (spec 02 R2).
    pub fn with_partition(mut self, p: Partition) -> Self {
        assert!(!p.ranks.is_empty(), "a partition must cut off at least one sub-agent");
        assert!(p.ranks.iter().all(|r| (1..=self.sub_agents).contains(r)), "ranks must be in 1..={}", self.sub_agents);
        assert!(p.end.is_none_or(|end| end > p.start), "a partition must end after it starts");
        // A reply is late only if it is lost: with a timeout above every round trip, a sender
        // whose reply is delivered never times out (design 3.1).
        let round_trip = self.local_rtt_ms + 2 * self.root_one_way_ms;
        assert!(self.timeout_ms > round_trip, "timeout {} ms must exceed the round trip {round_trip} ms", self.timeout_ms);
        // shortcut: the window is the first partition; every spec 02 case has one. Upgrade if a case has several.
        self.window.get_or_insert_with(|| p.clone());
        self.partitions.push(p);
        self
    }

    /// Spec 02 R6.2: the same scenario with no link cut, measured over the same window.
    pub fn without_partitions(&self) -> Self {
        Self { partitions: Vec::new(), ..self.clone() }
    }

    /// Spec 03: the same scenario with no crash and no reclaim (detection off), keeping the
    /// partitions: the paired run of a crash case.
    pub fn without_crashes(&self) -> Self {
        Self { crashes: Vec::new(), reclaim: false, replace_ms: None, ..self.clone() }
    }

    /// Spec 03: adds a crash after checking it against this scenario.
    pub fn with_crash(mut self, c: Crash) -> Self {
        assert!(!c.ranks.is_empty(), "a crash must stop at least one sub-agent");
        assert!(c.ranks.iter().all(|r| (1..=self.sub_agents).contains(r)), "ranks must be in 1..={}", self.sub_agents);
        self.crashes.push(c);
        self
    }

    /// Spec 03: turns on heartbeats, failure detection and revocation.
    pub fn with_reclaim(mut self, detect_ms: u64) -> Self {
        // An idle sub-agent sends a heartbeat every heartbeat_ms; a timeout below that plus a
        // round trip would suspect it while alive.
        let floor = self.heartbeat_ms + 2 * self.root_one_way_ms;
        assert!(detect_ms > floor, "detection timeout {detect_ms} ms must exceed {floor} ms");
        self.reclaim = true;
        self.detect_ms = detect_ms;
        self
    }

    /// Whether the link between sub-agent `sub` (index 0 = rank 1) and the root delivers at time `t`.
    pub fn link_up(&self, sub: usize, t: Micros) -> bool {
        !self.partitions.iter().any(|p| p.cuts(sub, t))
    }

    /// Spec 02 R4.3: when `t` lies relative to the partitions: "none" (no partition), "before"
    /// the first start, "during" one, or "after" (between or after them).
    pub fn partition_phase(&self, t: Micros) -> &'static str {
        if self.partitions.is_empty() {
            "none"
        } else if self.partitions.iter().any(|p| t >= p.start && p.end.is_none_or(|e| t < e)) {
            "during"
        } else if self.partitions.iter().all(|p| t < p.start) {
            "before"
        } else {
            "after"
        }
    }

    /// Largest possible worst case of one call.
    pub fn max_worst_case(&self) -> Money {
        self.input_tokens.1 as Money * self.price_in + self.cap() as Money * self.price_out
    }

    /// Spec 04: the output cap used in w.
    pub fn cap(&self) -> u64 {
        self.output_cap.unwrap_or(self.max_tokens)
    }

    /// Spec 04 R4.1: whether every hold covers its call's bill, so study 01's checks apply.
    pub fn estimate_safe(&self) -> bool {
        self.policy == Policy::WorstCase && self.input_bound_pct >= 100 && self.ledger_price_pct >= 100 && self.price_rise.is_none()
    }

    /// Spec 05 R4.2: whether the provider's bill is bounded by B: no uncertain calls, Worst
    /// case, or Reconcile with a deadline at least the record delay and no missing record.
    pub fn outcome_safe(&self) -> bool {
        self.unknown_permille == 0
            || self.outcome == OutcomePolicy::WorstCase
            || (self.outcome == OutcomePolicy::Reconcile && self.deadline_ms >= self.record_ms && self.missing_pct == 0)
    }

    /// Spec 05 R1.3: the paired run, in which every outcome is known.
    pub fn with_known_outcomes(&self) -> Self {
        Self { unknown_permille: 0, ..self.clone() }
    }

    /// Spec 04: study 01's rule exactly (any cap): `next_request`'s values stand.
    pub fn exact_estimate(&self) -> bool {
        self.policy == Policy::WorstCase && self.input_bound_pct == 100 && self.ledger_price_pct == 100 && self.price_rise.is_none()
    }

    /// Spec 04 R1.3: the paired run, the same scenario under study 01's rule.
    pub fn with_exact_estimate(&self) -> Self {
        Self { policy: Policy::WorstCase, input_bound_pct: 100, ledger_price_pct: 100, price_rise: None, ..self.clone() }
    }

    /// Spec 04: the ledger's hold for a request (`learned` is the adaptive policy's output
    /// estimate, if warmed up). With defaults it equals `Request::worst_case`.
    pub fn hold(&self, req: &Request, learned: Option<u64>) -> Money {
        let out_est = match self.policy {
            Policy::None => return 0,
            Policy::WorstCase => self.cap(),
            Policy::Quantile(q) => self.output_quantile(q),
            Policy::Adaptive(_) => learned.unwrap_or(self.cap()),
        };
        let input = (req.input_tokens * self.input_bound_pct).div_ceil(100);
        let at_list = input as Money * self.price_in + out_est.min(self.cap()) as Money * self.price_out;
        (at_list * self.ledger_price_pct as Money + 99) / 100
    }

    /// Spec 04 R2.2: the q-quantile (per mille) of the uniform output distribution, rounded up.
    pub fn output_quantile(&self, q: u64) -> u64 {
        self.min_output_tokens + ((self.max_tokens - self.min_output_tokens) * q).div_ceil(1_000)
    }

    /// Spec 04 R3.3: the provider's bill for a request admitted at `t`.
    pub fn bill(&self, req: &Request, t: Micros) -> Money {
        let list = req.input_tokens as Money * self.price_in + req.output_tokens as Money * self.price_out;
        match self.price_rise {
            Some((at, pct)) if t >= at => (list * pct as Money + 99) / 100,
            _ => list,
        }
    }
}

// ---------------------------------------------------------------------------
// Random numbers (R1.9)

const GOLDEN: u64 = 0x9E37_79B9_7F4A_7C15;

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// SplitMix64 PRNG.
#[derive(Clone, Debug)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// The stream of one worker, derived from (run seed, worker id), so a
    /// worker's draws do not depend on what any other worker does (R1.9).
    pub fn for_worker(seed: u64, worker: usize) -> Self {
        Self::new(mix(seed) ^ mix((worker as u64).wrapping_add(GOLDEN)))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(GOLDEN);
        mix(self.state)
    }

    /// Uniform in `lo..=hi`. Modulo bias is below 1e-15 for these ranges.
    pub fn uniform_incl(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next_u64() % (hi - lo + 1)
    }

    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    pub fn exponential(&mut self, mean: f64) -> f64 {
        -mean * (1.0 - self.unit()).ln()
    }
}

// ---------------------------------------------------------------------------
// Workload (R1, R2)

/// One logical LLM call of a worker. It keeps its tokens across denials and
/// retries (R1.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    /// Think time before the first attempt.
    pub think: Micros,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// `input · p_in + cap · p_out`, the true worst case.
    pub worst_case: Money,
    /// Spec 04: what the deciding ledger holds; set at each decision (`Scenario::hold`).
    pub held: Money,
    /// `input · p_in + output · p_out`, settled after the call.
    pub actual: Money,
    pub duration: Micros,
}

/// Draws the next request of a worker of the sub-agent with demand `rank`
/// (1 = highest demand). Draw order is fixed: think, input, output (R1.9).
pub fn next_request(sc: &Scenario, rank: usize, rng: &mut SplitMix64) -> Request {
    let mean_ms = sc.think_ms * (rank as f64).powf(sc.skew);
    let think = (rng.exponential(mean_ms) * MS as f64).round() as Micros;
    let input_tokens = rng.uniform_incl(sc.input_tokens.0, sc.input_tokens.1);
    let output_tokens = rng.uniform_incl(sc.min_output_tokens, sc.max_tokens);
    let input_cost = input_tokens as Money * sc.price_in;
    Request {
        think,
        input_tokens,
        output_tokens,
        worst_case: input_cost + sc.cap() as Money * sc.price_out,
        held: input_cost + sc.cap() as Money * sc.price_out,
        actual: input_cost + output_tokens as Money * sc.price_out,
        duration: (sc.call_base_ms + sc.call_per_output_token_ms * output_tokens) * MS,
    }
}

// ---------------------------------------------------------------------------
// Strategies, ledgers, results

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strategy {
    /// No enforcement and no admission latency; only used to compute D (R2.4).
    Unconstrained,
    Central,
    StaticQuota,
    Hierarchical,
    Optimistic,
}

impl Strategy {
    /// The four strategies compared in the experiment.
    pub const COMPARED: [Strategy; 4] = [
        Strategy::Central,
        Strategy::StaticQuota,
        Strategy::Hierarchical,
        Strategy::Optimistic,
    ];
}

/// One enforcement point's balances.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    pub avail: Money,
    pub reserved: Money,
    pub spent: Money,
}

/// The reference run of a seed: its spend D and the budget B derived from it (R2.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub spent: Money,
    /// D_i per sub-agent, for the fairness metric (R5.10).
    pub spent_per_sub: Vec<Money>,
    /// `floor(D · 2 / 3)` by default; see `Scenario::budget_fraction`.
    pub budget: Money,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunResult {
    pub scenario: &'static str,
    pub strategy: Strategy,
    pub seed: u64,
    pub budget: Money,
    /// Σ a over settled calls.
    pub spent: Money,
    pub spent_per_sub: Vec<Money>,
    pub admitted: u64,
    /// Σ w over admitted calls.
    pub worst_case_admitted: Money,
    /// Σ a over admitted calls.
    pub actual_admitted: Money,
    /// Messages between sub-agent ledgers and the root, each direction counted once (R5.6).
    pub root_messages: u64,
    /// `max(0, Σ spent − B)` (R4.3). Always 0 for the hard strategies, which assert it.
    pub overshoot: Money,
    pub attempts: u64,
    pub denials: u64,
    pub false_denials: u64,
    pub early_false_denials: u64,
    /// Requests with at least one attempt.
    pub requests: u64,
    pub requests_false_denied: u64,
    pub requests_early_false_denied: u64,
    /// Σ admission round trip over admitted calls (R5.5).
    pub admission_latency: Micros,
    /// Σ call duration over admitted calls.
    pub admitted_duration: Micros,
    /// Realized peak slack: max over time of Σ (w − a) over open reservations (R5.9).
    pub peak_slack: Money,
    /// Longest starvation period per sub-agent, index 0 = rank 1 (R5.11).
    pub starvation_max: Vec<Micros>,
    /// Σ_i max(0, min(D_i, B/K) − x_i) (R5.10).
    pub fairness_shortfall: Money,
    /// Sub-agents whose shortfall exceeds one maximum worst case (R5.10).
    pub unfair_sub_agents: u64,
    /// Central: request and reply messages of denied attempts (R5.12).
    pub denied_attempt_messages: u64,
    /// First denial with B − committed < w; the run duration if none (R5.13).
    pub exhaustion: Micros,
    /// Longest false-starvation period per sub-agent, index 0 = rank 1 (R5.14).
    pub false_starvation_max: Vec<Micros>,
    /// Sub-agents whose shortfall exceeds 10% of their entitlement (R5.15).
    pub unfair_sub_agents_relative: u64,
    /// Jain's index over entitlement satisfaction (R5.16).
    pub jain_index: f64,
    /// Time of the last event.
    /// (Σ spent, committed) every `TIMELINE_STEP`, from time 0 to the run's duration.
    pub timeline: Vec<(Money, Money)>,
    /// Entitlement min(D_i, B/K) per sub-agent (R5.10), index 0 = rank 1.
    pub entitlement_per_sub: Vec<Money>,
    /// Largest possible worst case of one call; the unit of the budget-scale metrics.
    pub max_worst_case: Money,
    /// Spec 02: messages lost on a cut link, by kind (index: `MsgKind as usize`). All 0 in spec 01.
    pub lost: [u64; MsgKind::COUNT],
    /// Spec 02, Central: reservations whose admission reply was lost; the call never runs.
    pub orphaned_reservations: u64,
    /// Spec 02: admission requests (Central) and top-ups (Hierarchical) that timed out.
    pub admission_timeouts: u64,
    pub topup_timeouts: u64,
    /// Spec 02, Central: attempts that timed out (unavailability denials). They are attempts,
    /// but neither denials nor false denials: attempts = admitted + denials + unavailable.
    pub unavailable: u64,
    /// Spec 02, Central: settlements and releases sent from the outbox (first sends and
    /// re-sends). Spec 02, Hierarchical: grants re-sent by the root. Acknowledgements of both.
    /// None of these are in `root_messages`.
    pub outbox_sent: u64,
    pub grants_resent: u64,
    pub acks_sent: u64,
    /// Spec 02: money still reserved at the end of the run, and outbox entries never acknowledged
    /// (both 0 unless a partition lasts to the end of the run).
    pub held_at_end: Money,
    pub outbox_left: u64,
    /// Spec 02, Hierarchical: grants sent but never received, at the end of the run.
    pub in_flight_at_end: Money,
    /// Spec 02 R4.2: outbox entries, un-acknowledged grants and lost-reply reservations still
    /// open 60 s after a heal, summed over the partitions that heal. Expected 0.
    pub undrained_after_heal: u64,
    /// Spec 02 R4.3: when Σ spent first exceeded B (Optimistic); see `partition_phase`.
    pub overshoot_at: Option<Micros>,
    /// Spec 02 R5.1–R5.5, over `Scenario::window`; index 0 = cut-off side, 1 = root side (all
    /// sub-agents when there is no window). Calls admitted inside the window, and Σ a of them.
    pub window_admitted: [u64; 2],
    pub window_spent: [Money; 2],
    /// Money the side's sub-agents could admit from at the window's start (R5.3): own balance
    /// (Static quota, Hierarchical), B − view − own committed (Optimistic), 0 (Central).
    pub avail_at_start: [Money; 2],
    /// Over the whole run: attempts, requests, unavailability denials, and requests with at
    /// least one unavailability denial (R5.2).
    pub side_attempts: [u64; 2],
    pub side_requests: [u64; 2],
    pub side_unavailable: [u64; 2],
    pub side_requests_unavailable: [u64; 2],
    /// R5.4: peak money held by lost messages (Central: lost-reply reservations and settlements
    /// waiting in an outbox; Hierarchical: lost grants), and the time from heal until it is all
    /// cleared (0 if none was held; None if some is still held or the window never heals).
    pub peak_held: Money,
    pub held_drain: Option<Micros>,
    /// R5.5: from heal to the cut-off side's first admitted call (Central), first received
    /// top-up with money (Hierarchical) or first sync reply (Optimistic).
    pub recovery: Option<Micros>,
    /// Spec 03 R5. Stranded money (no live agent can spend it): its peak, its integral over time
    /// (µ$·s) and a sample every `TIMELINE_STEP` (empty unless the scenario has a crash).
    pub stranded_peak: Money,
    pub stranded_integral: f64,
    pub stranded_timeline: Vec<Money>,
    /// Over the crashed sub-agents: the longest time from crash to suspicion, and from crash to
    /// their money being back at the root (None if that never happened).
    pub detect_time: Option<Micros>,
    pub reclaim_time: Option<Micros>,
    /// Reservations charged at their worst case on revocation, and Σ (w − a) of them.
    pub charged_worst_case: Money,
    pub charged_excess: Money,
    pub suspicions: u64,
    pub false_suspicions: u64,
    pub replacements: u64,
    /// Calls admitted for a stale epoch (epochs off), and requests denied as stale (epochs on).
    pub stale_admissions: u64,
    pub stale_denials: u64,
    /// Spec 04 R5: admitted calls whose bill exceeded their hold; the peak over time of the
    /// shortfall in flight Σ max(0, a − h), over all ledgers and summed over each ledger's own
    /// peak; ledgers ending below zero and Σ of their negative balances.
    pub under_held: u64,
    pub shortfall_peak: Money,
    pub ledger_shortfall: Money,
    pub overdrawn_ledgers: u64,
    pub overdrawn: Money,
    /// Spec 05 R5: the provider's bill; uncertain calls, those that ran, their retries and the
    /// bill of those retried after running; missing records and late charges; Σ over uncertain
    /// calls of max(0, charged − billed) and max(0, billed − charged); money held for uncertain
    /// calls after their timeout (peak, integral in µ$·s); Σ time from timeout to resolution.
    pub billed: Money,
    pub uncertain: u64,
    pub uncertain_ran: u64,
    pub retries_unknown: u64,
    pub duplicate_cost: Money,
    pub missing_records: u64,
    pub late_charges: u64,
    pub overcharge: Money,
    pub undercharge: Money,
    pub unknown_held_peak: Money,
    pub unknown_held_integral: f64,
    pub resolution_time: Micros,
    /// Messages: heartbeats, revocations (with re-sends) and returns of revoked money.
    pub heartbeats: u64,
    pub revocation_messages: u64,
    pub return_messages: u64,
    pub end: Micros,
}

/// Messages between a sub-agent ledger and the root, which a partition can lose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsgKind {
    AdmissionRequest,
    AdmissionReply,
    Settlement,
    TopUpRequest,
    Grant,
    SyncReport,
    SyncReply,
    /// Central: one outbox message, carrying every entry queued when it was sent (settlements
    /// and releases). Lost first sends of a settlement are counted under `Settlement`.
    OutboxBatch,
    /// Central: the root's acknowledgement of a settlement or release from the outbox.
    OutboxAck,
    /// Hierarchical: a sub-agent's acknowledgement of a re-sent grant.
    GrantAck,
}

impl MsgKind {
    pub const COUNT: usize = 10;
    /// In index order (`kind as usize`).
    pub const ALL: [MsgKind; Self::COUNT] = [
        Self::AdmissionRequest,
        Self::AdmissionReply,
        Self::Settlement,
        Self::TopUpRequest,
        Self::Grant,
        Self::SyncReport,
        Self::SyncReply,
        Self::OutboxBatch,
        Self::OutboxAck,
        Self::GrantAck,
    ];
}

/// Spec 02 R3.5, R3.6: a Central settlement or release waiting for the root's acknowledgement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OutboxEntry {
    id: u64,
    kind: OutboxKind,
    /// When the entry was queued: a batch sent at `t` carries the entries queued at or before `t`.
    queued: Micros,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OutboxKind {
    Settle { worst_case: Money, actual: Money },
    Release,
}

/// How long after the end of the run an outbox keeps re-sending (calls end at most ~31 s after
/// the run, so anything not acknowledged by then is reported as left over, R4.2).
const OUTBOX_GRACE: Micros = 60_000 * MS;

/// Spec 02 R4.2: how long after a heal everything held because of the partition must be cleared.
pub const DRAIN_CHECK_AFTER: Micros = 60_000 * MS;

impl RunResult {
    /// All messages lost on cut links.
    pub fn lost_messages(&self) -> u64 {
        self.lost.iter().sum()
    }
}

/// Event log of one run, for the presentation's replay. The metrics do not use it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trace {
    /// Every admitted call, in admission order.
    pub calls: Vec<TraceCall>,
    /// Every request that was denied at least once, from its first denial to its admission (or the run's end).
    pub waits: Vec<TraceWait>,
    /// Hierarchical: grants above 0 as they reach the sub-agent: (sub-agent, time, amount).
    pub grants: Vec<(usize, Micros, Money)>,
    /// `avail` of every ledger at time 0; index 0 is the root.
    pub initial_avail: Vec<Money>,
    /// Spec 02: every message lost on a cut link: (time, kind, sub-agent).
    pub lost: Vec<(Micros, MsgKind, usize)>,
    /// Spec 02, Central: outbox entries when the root applies them (first time only).
    pub outbox: Vec<TraceOutbox>,
    /// Spec 03: crash, suspicion, revocation and replacement events: (time, kind, sub-agent, µ$).
    /// Kinds: "crash", "suspect", "false-suspect", "revoke", "returned", "charged", "replace",
    /// "stale-denied", "stale-admitted".
    pub reclaim: Vec<(Micros, &'static str, usize, Money)>,
    /// Spec 05: every uncertain call when it is resolved.
    pub unknown: Vec<TraceUnknown>,
}

/// Spec 05: an uncertain call: its worker row, admission, the ledger's timeout, whether it ran,
/// when its record arrived (if it did), when and how it was resolved, and what was charged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceUnknown {
    pub worker: usize,
    pub admitted: Micros,
    pub timeout: Micros,
    pub ran: bool,
    pub record: Option<Micros>,
    pub resolved: Micros,
    pub how: &'static str,
    pub held: Money,
    pub actual: Money,
    pub charged: Money,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceOutbox {
    pub sub: usize,
    /// A release (true) or a settlement (false).
    pub release: bool,
    pub queued: Micros,
    pub applied: Micros,
    /// Money the root held for it until it was applied (0 for a tombstoned release).
    pub held: Money,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceCall {
    pub worker: usize,
    /// When the deciding ledger reserved `worst_case`.
    pub admitted: Micros,
    /// When the settlement reached that ledger.
    pub settled: Micros,
    pub worst_case: Money,
    pub actual: Money,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceWait {
    pub worker: usize,
    pub start: Micros,
    pub end: Micros,
    pub denials: u32,
    pub false_denials: u32,
}

impl RunResult {
    /// Spec 02 R5 metrics of this run alone; `_cut` is the window's cut-off side, `_root` the
    /// rest. Money in $, time in s. NaN when a time is undefined (never cleared, never recovered).
    pub fn partition_metrics(&self) -> Vec<(&'static str, f64)> {
        let ratio = |a: f64, b: f64| if b == 0.0 { 0.0 } else { a / b };
        let usd = |m: Money| m as f64 / 1e6;
        let secs = |t: Option<Micros>| t.map_or(f64::NAN, |t| t as f64 / 1e6);
        let rate = |n: [u64; 2], d: [u64; 2], i: usize| ratio(n[i] as f64, d[i] as f64);
        vec![
            ("window_admitted_cut", self.window_admitted[0] as f64),
            ("window_admitted_root", self.window_admitted[1] as f64),
            ("window_spent_usd_cut", usd(self.window_spent[0])),
            ("window_spent_usd_root", usd(self.window_spent[1])),
            ("avail_at_start_usd_cut", usd(self.avail_at_start[0])),
            ("avail_at_start_usd_root", usd(self.avail_at_start[1])),
            // R5.3; 0 when the side held nothing at the start (Central).
            ("window_spend_share_of_avail_cut", ratio(self.window_spent[0] as f64, self.avail_at_start[0] as f64)),
            ("unavailable_rate_attempts_cut", rate(self.side_unavailable, self.side_attempts, 0)),
            ("unavailable_rate_attempts_root", rate(self.side_unavailable, self.side_attempts, 1)),
            ("unavailable_rate_requests_cut", rate(self.side_requests_unavailable, self.side_requests, 0)),
            ("unavailable_rate_requests_root", rate(self.side_requests_unavailable, self.side_requests, 1)),
            ("unavailable", self.unavailable as f64),
            ("peak_held_usd", usd(self.peak_held)),
            ("held_drain_s", secs(self.held_drain)),
            ("recovery_s", secs(self.recovery)),
            ("lost_messages", self.lost_messages() as f64),
            ("outbox_sent", self.outbox_sent as f64),
            ("grants_resent", self.grants_resent as f64),
            ("acks_sent", self.acks_sent as f64),
            ("orphaned_reservations", self.orphaned_reservations as f64),
            ("admission_timeouts", self.admission_timeouts as f64),
            ("topup_timeouts", self.topup_timeouts as f64),
            ("undrained_after_heal", self.undrained_after_heal as f64),
            ("held_at_end_usd", usd(self.held_at_end)),
            ("outbox_left", self.outbox_left as f64),
            ("in_flight_at_end_usd", usd(self.in_flight_at_end)),
            ("overshoot_at_s", secs(self.overshoot_at)),
        ]
    }
}

impl RunResult {
    /// Spec 05 R5 metrics of this run alone. Money in $, time in s.
    pub fn outcome_metrics(&self) -> Vec<(&'static str, f64)> {
        let usd = |m: Money| m as f64 / 1e6;
        let ratio = |a: f64, b: f64| if b == 0.0 { f64::NAN } else { a / b };
        let b = self.budget as f64;
        let over = (self.billed - self.budget).max(0);
        vec![
            ("billed_usd", usd(self.billed)),
            ("charged_usd", usd(self.spent)),
            ("utilization_billed", ratio(self.billed.min(self.budget) as f64, b)),
            ("overshoot_billed_usd", usd(over)),
            ("overshoot_billed_share", ratio(over as f64, b)),
            ("overshot_billed", f64::from(u8::from(over > 0))),
            ("overcharge_usd", usd(self.overcharge)),
            ("undercharge_usd", usd(self.undercharge)),
            ("unknown_held_peak_usd", usd(self.unknown_held_peak)),
            ("unknown_held_usd_s", self.unknown_held_integral / 1e6),
            ("resolution_s", ratio(self.resolution_time as f64 / 1e6, self.uncertain as f64)),
            ("uncertain", self.uncertain as f64),
            ("uncertain_ran", self.uncertain_ran as f64),
            ("retries_unknown", self.retries_unknown as f64),
            ("duplicate_cost_usd", usd(self.duplicate_cost)),
            ("missing_records", self.missing_records as f64),
            ("late_charges", self.late_charges as f64),
        ]
    }

    /// Spec 04 R5 metrics of this run alone. Money in $.
    pub fn estimate_metrics(&self) -> Vec<(&'static str, f64)> {
        let usd = |m: Money| m as f64 / 1e6;
        let ratio = |a: f64, b: f64| if b == 0.0 { f64::NAN } else { a / b };
        let mean_call = ratio(self.actual_admitted as f64, self.admitted as f64);
        vec![
            ("spend_share", ratio(self.spent as f64, self.budget as f64)),
            ("overshoot_share", ratio(self.overshoot as f64, self.budget as f64)),
            ("overshot", f64::from(u8::from(self.overshoot > 0))),
            ("overshoot_mean_calls", ratio(self.overshoot as f64, mean_call)),
            ("shortfall_peak_usd", usd(self.shortfall_peak)),
            ("ledger_shortfall_usd", usd(self.ledger_shortfall)),
            ("under_held_share", ratio(self.under_held as f64, self.admitted as f64)),
            ("overdrawn_ledgers", self.overdrawn_ledgers as f64),
            ("overdrawn_usd", usd(self.overdrawn)),
            ("mean_call_usd", mean_call / 1e6),
        ]
    }

    /// Spec 03 R5 metrics of this run alone. Money in $, time in s; NaN when a time is
    /// undefined (no crash, or the money never came back).
    pub fn crash_metrics(&self) -> Vec<(&'static str, f64)> {
        let usd = |m: Money| m as f64 / 1e6;
        let secs = |t: Option<Micros>| t.map_or(f64::NAN, |t| t as f64 / 1e6);
        let b = self.budget as f64;
        vec![
            ("stranded_peak_usd", usd(self.stranded_peak)),
            ("stranded_peak_share", self.stranded_peak as f64 / b),
            ("stranded_usd_s", self.stranded_integral / 1e6),
            ("detect_s", secs(self.detect_time)),
            ("reclaim_s", secs(self.reclaim_time)),
            ("charged_worst_case_usd", usd(self.charged_worst_case)),
            ("charged_excess_usd", usd(self.charged_excess)),
            ("suspicions", self.suspicions as f64),
            ("false_suspicions", self.false_suspicions as f64),
            ("replacements", self.replacements as f64),
            ("stale_admissions", self.stale_admissions as f64),
            ("stale_denials", self.stale_denials as f64),
            ("heartbeats", self.heartbeats as f64),
            ("revocation_messages", self.revocation_messages as f64),
            ("return_messages", self.return_messages as f64),
        ]
    }
}

/// Spec 03 R5.3: a crash run against the same scenario and seed without the crash.
pub fn paired_crash_metrics(run: &RunResult, base: &RunResult) -> Vec<(&'static str, f64)> {
    let util = |r: &RunResult| r.spent.min(r.budget) as f64 / r.budget as f64;
    vec![
        ("utilization_change", util(run) - util(base)),
        ("fairness_shortfall_change_usd", (run.fairness_shortfall - base.fairness_shortfall) as f64 / 1e6),
        ("admitted_change", run.admitted as f64 - base.admitted as f64),
        ("overshoot_change_usd", (run.overshoot - base.overshoot) as f64 / 1e6),
    ]
}

/// Spec 05 R5.6: a run against `base`, the same scenario and seed with every outcome known.
pub fn paired_outcome_metrics(run: &RunResult, base: &RunResult) -> Vec<(&'static str, f64)> {
    let util = |r: &RunResult| r.billed.min(r.budget) as f64 / r.budget as f64;
    let over = |r: &RunResult| (r.billed - r.budget).max(0) as f64 / 1e6;
    vec![
        ("utilization_billed_change", util(run) - util(base)),
        ("overshoot_billed_change_usd", over(run) - over(base)),
        ("fairness_shortfall_change_usd", (run.fairness_shortfall - base.fairness_shortfall) as f64 / 1e6),
        ("admitted_change", run.admitted as f64 - base.admitted as f64),
    ]
}

/// Spec 04 R5.7: a run against `base`, the same scenario and seed under study 01's rule
/// (`Scenario::with_exact_estimate`).
pub fn paired_estimate_metrics(run: &RunResult, base: &RunResult) -> Vec<(&'static str, f64)> {
    let metric = |r: &RunResult, name: &str| r.metrics().into_iter().find(|(n, _)| *n == name).map_or(f64::NAN, |(_, v)| v);
    let change = |name: &str| metric(run, name) - metric(base, name);
    vec![
        ("utilization_change", change("utilization")),
        ("false_denial_rate_requests_change", change("false_denial_rate_requests")),
        ("slack_ratio_change", change("slack_ratio")),
        ("overshoot_change_usd", (run.overshoot - base.overshoot) as f64 / 1e6),
        ("fairness_shortfall_change_usd", (run.fairness_shortfall - base.fairness_shortfall) as f64 / 1e6),
        ("admitted_change", run.admitted as f64 - base.admitted as f64),
    ]
}

/// Spec 02 R5.1, R5.6, R5.7: a partition run against `base`, the same scenario and seed
/// without the partition (`Scenario::without_partitions`).
pub fn paired_metrics(run: &RunResult, base: &RunResult) -> Vec<(&'static str, f64)> {
    let ratio = |a: f64, b: f64| if b == 0.0 { f64::NAN } else { a / b };
    let metric = |r: &RunResult, name: &str| r.metrics().into_iter().find(|(n, _)| *n == name).map_or(f64::NAN, |(_, v)| v);
    let extra = (run.overshoot - base.overshoot) as f64;
    vec![
        ("liveness_admitted_cut", ratio(run.window_admitted[0] as f64, base.window_admitted[0] as f64)),
        ("liveness_spend_cut", ratio(run.window_spent[0] as f64, base.window_spent[0] as f64)),
        ("liveness_admitted_root", ratio(run.window_admitted[1] as f64, base.window_admitted[1] as f64)),
        ("liveness_spend_root", ratio(run.window_spent[1] as f64, base.window_spent[1] as f64)),
        ("overshoot_partition_usd", extra / 1e6),
        ("overshoot_partition_max_calls", extra / run.max_worst_case as f64),
        ("utilization_change", metric(run, "utilization") - metric(base, "utilization")),
        ("fairness_shortfall_change_usd", (run.fairness_shortfall - base.fairness_shortfall) as f64 / 1e6),
    ]
}

/// Runs the unconstrained reference for `seed` and derives B (R2.4).
pub fn reference(sc: &Scenario, seed: u64) -> Reference {
    let r = Sim::new(sc, Strategy::Unconstrained, seed, 0).run();
    Reference {
        budget: r.spent * sc.budget_fraction.0 / sc.budget_fraction.1,
        spent: r.spent,
        spent_per_sub: r.spent_per_sub,
    }
}

/// Runs one strategy on one seed with the budget of that seed's reference run.
pub fn simulate(sc: &Scenario, strategy: Strategy, seed: u64, reference: &Reference) -> RunResult {
    with_fairness(sc, reference, Sim::new(sc, strategy, seed, reference.budget).run())
}

/// `simulate`, plus the run's event log. Tracing does not change the run.
pub fn simulate_traced(sc: &Scenario, strategy: Strategy, seed: u64, reference: &Reference) -> (RunResult, Trace) {
    let mut sim = Sim::new(sc, strategy, seed, reference.budget);
    sim.trace = Some(Trace { initial_avail: sim.ledgers.iter().map(|l| l.avail).collect(), ..Trace::default() });
    while sim.step() {}
    sim.finish();
    let trace = sim.trace.take().unwrap_or_default();
    (with_fairness(sc, reference, sim.out), trace)
}

fn with_fairness(sc: &Scenario, reference: &Reference, mut out: RunResult) -> RunResult {
    let f = fairness(sc, reference, &out.spent_per_sub);
    out.fairness_shortfall = f.shortfall;
    out.unfair_sub_agents = f.unfair;
    out.unfair_sub_agents_relative = f.unfair_relative;
    out.jain_index = f.jain_index;
    let guaranteed = reference.budget / sc.sub_agents as Money;
    out.entitlement_per_sub = reference.spent_per_sub.iter().map(|d| (*d).min(guaranteed)).collect();
    out
}

#[derive(Debug, PartialEq)]
struct Fairness {
    shortfall: Money,
    unfair: u64,
    unfair_relative: u64,
    jain_index: f64,
}

/// R5.10, R5.15, R5.16 against the entitlement min(D_i, B/K). A shortfall up
/// to one worst case is the last reservation that no longer fits, not unfair
/// treatment; the relative count uses 10% of the entitlement instead.
fn fairness(sc: &Scenario, reference: &Reference, spent_per_sub: &[Money]) -> Fairness {
    let guaranteed = reference.budget / sc.sub_agents as Money;
    let mut f = Fairness { shortfall: 0, unfair: 0, unfair_relative: 0, jain_index: 1.0 };
    let (mut sum, mut sum_sq) = (0.0, 0.0);
    for (d_i, x_i) in reference.spent_per_sub.iter().zip(spent_per_sub) {
        let entitled = (*d_i).min(guaranteed);
        let shortfall = (entitled - x_i).max(0);
        f.shortfall += shortfall;
        f.unfair += u64::from(shortfall > sc.max_worst_case());
        f.unfair_relative += u64::from(shortfall * 10 > entitled);
        let r = if entitled == 0 { 1.0 } else { (*x_i as f64 / entitled as f64).min(1.0) };
        sum += r;
        sum_sq += r * r;
    }
    if sum_sq > 0.0 {
        f.jain_index = sum * sum / (spent_per_sub.len() as f64 * sum_sq);
    }
    f
}

impl RunResult {
    /// The R5 metrics of this run, in report order. Money in $, time in s.
    pub fn metrics(&self) -> Vec<(&'static str, f64)> {
        fn ratio(a: f64, b: f64) -> f64 {
            if b == 0.0 { 0.0 } else { a / b }
        }
        let usd = |m: Money| m as f64 / 1e6;
        let secs = |t: Micros| t as f64 / 1e6;
        let b = self.budget as f64;
        let starved = |i: usize| self.starvation_max.get(i).map_or(0.0, |t| secs(*t));
        let false_starved = |i: usize| self.false_starvation_max.get(i).map_or(0.0, |t| secs(*t));
        vec![
            ("overshoot_usd", usd(self.overshoot)),
            ("utilization", ratio(self.spent.min(self.budget) as f64, b)),
            ("false_denial_rate_attempts", ratio(self.false_denials as f64, self.attempts as f64)),
            ("false_denial_rate_requests", ratio(self.requests_false_denied as f64, self.requests as f64)),
            ("early_false_denial_rate_attempts", ratio(self.early_false_denials as f64, self.attempts as f64)),
            (
                "early_false_denial_rate_requests",
                ratio(self.requests_early_false_denied as f64, self.requests as f64),
            ),
            ("governance_overhead", ratio(self.admission_latency as f64, self.admitted_duration as f64)),
            ("messages_per_call", ratio(self.root_messages as f64, self.admitted as f64)),
            ("budget_usd", usd(self.budget)),
            (
                "slack_ratio",
                ratio((self.worst_case_admitted - self.actual_admitted) as f64, self.actual_admitted as f64),
            ),
            ("peak_slack_usd", usd(self.peak_slack)),
            ("peak_slack_share", ratio(self.peak_slack as f64, b)),
            ("fairness_shortfall_share", ratio(self.fairness_shortfall as f64, b)),
            ("unfair_sub_agents", self.unfair_sub_agents as f64),
            ("starvation_s_rank_first", starved(0)),
            ("starvation_s_rank_last", starved(self.starvation_max.len().saturating_sub(1))),
            ("starvation_s_max", self.starvation_max.iter().max().map_or(0.0, |t| secs(*t))),
            (
                "admission_messages_per_call",
                ratio((self.root_messages - self.denied_attempt_messages) as f64, self.admitted as f64),
            ),
            ("exhaustion_s", secs(self.exhaustion)),
            ("false_starvation_s_rank_first", false_starved(0)),
            ("false_starvation_s_rank_last", false_starved(self.false_starvation_max.len().saturating_sub(1))),
            ("false_starvation_s_max", self.false_starvation_max.iter().max().map_or(0.0, |t| secs(*t))),
            ("unfair_sub_agents_relative", self.unfair_sub_agents_relative as f64),
            ("jain_index", self.jain_index),
            ("spent_usd", usd(self.spent)),
            ("admitted", self.admitted as f64),
            // Budget scale in units of the largest possible call, so results compare across budgets.
            ("budget_max_calls", ratio(b, self.max_worst_case as f64)),
            ("overshoot_max_calls", ratio(self.overshoot as f64, self.max_worst_case as f64)),
        ]
    }
}

/// Mean and half-width of a two-sided 95% Student's t interval (R5).
/// Half-width is NaN for fewer than two values.
pub fn mean_ci95(values: &[f64]) -> (f64, f64) {
    let n = values.len();
    if n == 0 {
        return (f64::NAN, f64::NAN);
    }
    let mean = values.iter().sum::<f64>() / n as f64;
    if n == 1 {
        return (mean, f64::NAN);
    }
    let var = values.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1) as f64;
    (mean, t_975(n - 1) * (var / n as f64).sqrt())
}

/// 0.975 quantile of Student's t with `df` degrees of freedom.
fn t_975(df: usize) -> f64 {
    const T: [f64; 30] = [
        12.706, 4.303, 3.182, 2.776, 2.571, 2.447, 2.365, 2.306, 2.262, 2.228, 2.201, 2.179, 2.160,
        2.145, 2.131, 2.120, 2.110, 2.101, 2.093, 2.086, 2.080, 2.074, 2.069, 2.064, 2.060, 2.056,
        2.052, 2.048, 2.045, 2.042,
    ];
    // shortcut: df > 30 uses the df = 30 value (slightly wide); add quantiles if runs use more than 31 seeds.
    T[df.clamp(1, 30) - 1]
}

// ---------------------------------------------------------------------------
// Event loop (design 3.1)

#[derive(Clone, Copy, Debug)]
enum Event {
    /// The worker sends its current request (after think time or a retry wait).
    Issue { worker: usize },
    /// The request reaches the ledger that decides on it.
    Decide { worker: usize },
    /// The admitted call returns at the worker.
    CallEnd { worker: usize },
    /// The settlement reaches the ledger that holds the reservation. `id` is the reservation's.
    Settle { ledger: usize, sub: usize, id: u64, worst_case: Money, actual: Money },
    /// Hierarchical: a sub-agent's top-up request reaches the root.
    TopUpAtRoot { sub: usize },
    /// Hierarchical: the root's grant (possibly 0) reaches the sub-agent. Spec 02: `id` names the
    /// grant, `resent` marks a re-send after a loss (acknowledged by the sub-agent).
    Grant { sub: usize, amount: Money, id: u64, resent: bool },
    /// Spec 02, Hierarchical: the root's re-send timer for an unacknowledged grant.
    GrantResend { sub: usize, id: u64 },
    /// Spec 02, Hierarchical: the sub-agent's acknowledgement of grant `id` reaches the root.
    GrantAck { sub: usize, id: u64 },
    /// Hierarchical: a sub-agent's 30 s back-off after a zero grant ends.
    BackoffEnd { sub: usize },
    /// Optimistic: every sub-agent sends its committed amount to the root.
    SyncTick,
    /// Optimistic: a sub-agent's report reaches the root.
    SyncAtRoot { sub: usize, committed: Money },
    /// Optimistic: the root's sum of the other sub-agents' reports reaches the sub-agent.
    SyncReply { sub: usize, others: Money },
    /// Spec 02, Central: a worker's admission request or its reply was lost; its timer fires.
    /// `id` is the attempt the timer belongs to.
    AdmissionTimeout { worker: usize, id: u64 },
    /// Spec 02, Central: a sub-agent's outbox sends every unacknowledged entry.
    OutboxRetry { sub: usize },
    /// Spec 02, Central: an outbox message sent at `sent` reaches the root. It carries the
    /// entries queued at or before `sent` (the simulator reads them from the outbox: an entry
    /// leaves the outbox only after the root has acknowledged it, so none is missed).
    OutboxAtRoot { sub: usize, sent: Micros },
    /// Spec 02, Central: the root's acknowledgement of the message sent at `sent`.
    OutboxAck { sub: usize, sent: Micros },
    /// Spec 02 R4.2: 60 s after a partition heals, count what is still not settled or delivered.
    DrainCheck,
    /// Spec 02, Hierarchical: a top-up request or its grant was lost; the sub-agent's timer fires.
    TopUpTimeout { sub: usize },
    /// Spec 03: the sub-agent and its workers stop.
    Crash { sub: usize },
    /// Spec 03: the sub-agent's heartbeat timer; the heartbeat itself reaching the root.
    Heartbeat { sub: usize },
    HeartbeatAtRoot { sub: usize },
    /// Spec 03: the root checks every second which sub-agents it has not heard from.
    DetectTick,
    /// Spec 03, Hierarchical: the root's revocation reaching the sub-agent's ledger; re-sent
    /// until it arrives. `epoch` is the epoch the ledger moves to.
    RevokeAtLedger { sub: usize, epoch: u64 },
    /// Spec 03: money sent back by a revoked ledger reaching the root; re-sent until it arrives.
    ReturnAtRoot { sub: usize, amount: Money },
    /// Spec 03: a replacement incarnation of the sub-agent starts.
    Replace { sub: usize },
    /// Spec 05: an uncertain call that ran ends on the provider's side and is billed.
    ProviderEnd { id: u64 },
    /// Spec 05: the worker of an uncertain call sees its timeout.
    UnknownTimeout { worker: usize, id: u64 },
    /// Spec 05: the timeout reaches the deciding ledger, which applies the policy.
    LedgerUnknown { id: u64 },
    /// Spec 05: the provider's usage record of a call reaches the deciding ledger.
    Record { id: u64 },
    /// Spec 05, Reconcile: the deadline of a held call.
    Deadline { id: u64 },
}

/// Spec 05: where an uncertain call stands at its deciding ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnkState {
    /// Before the ledger has seen the timeout (the hold is still the call's reservation).
    Pending,
    /// Reconcile: held after the timeout, waiting for the record or the deadline.
    Held,
    /// Released, waiting for a record to charge late.
    Released,
    Done,
}

#[derive(Clone, Copy, Debug)]
struct Unk {
    ledger: usize,
    sub: usize,
    slot: usize,
    held: Money,
    /// The bill: the request's cost if the call ran, else 0.
    actual: Money,
    /// The request's cost, which the slack metric counted at admission.
    req_actual: Money,
    ran: bool,
    missing: bool,
    state: UnkState,
    admitted: Micros,
    timeout: Micros,
    record: Option<Micros>,
    charged: Money,
}

/// Heap entry; `seq` breaks ties so runs are deterministic.
struct Scheduled {
    at: Micros,
    seq: u64,
    event: Event,
}

impl PartialEq for Scheduled {
    fn eq(&self, other: &Self) -> bool {
        (self.at, self.seq) == (other.at, other.seq)
    }
}
impl Eq for Scheduled {}
impl PartialOrd for Scheduled {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Scheduled {
    // Reversed, so the max-heap pops the earliest event first.
    fn cmp(&self, other: &Self) -> Ordering {
        (other.at, other.seq).cmp(&(self.at, self.seq))
    }
}

struct Worker {
    sub: usize,
    rng: SplitMix64,
    req: Request,
    /// The current request has had at least one attempt (counts it once, R5.3).
    attempted: bool,
    false_denied: bool,
    early_false_denied: bool,
    /// Tracing: index of this worker's open call in `Trace::calls`.
    open_call: Option<usize>,
    /// Tracing: index of this worker's open wait in `Trace::waits`.
    open_wait: Option<usize>,
    /// Spec 02: id of the current admission attempt, and of the reservation of the running call.
    attempt: u64,
    reservation: u64,
    /// Spec 02: the current request has had an unavailability denial (R5.2).
    unavailable_seen: bool,
    /// Spec 03: the epoch of this worker's incarnation; the worker index it replaces (its row
    /// in the trace); and whether it has stopped (crashed, or denied as stale).
    epoch: u64,
    slot: usize,
    stopped: bool,
}

/// Spec 03: an open reservation, tracked by id so that a revocation can charge it at `w`.
#[derive(Clone, Copy, Debug)]
struct OpenRes {
    sub: usize,
    ledger: usize,
    worker: usize,
    worst_case: Money,
    actual: Money,
    epoch: u64,
}

struct Sim<'a> {
    sc: &'a Scenario,
    strategy: Strategy,
    budget: Money,
    now: Micros,
    end: Micros,
    seq: u64,
    queue: BinaryHeap<Scheduled>,
    workers: Vec<Worker>,
    /// Index 0 is the root, 1..=K the sub-agents.
    ledgers: Vec<Ledger>,
    /// Hierarchical, per sub-agent: a top-up request is outstanding.
    topup_pending: Vec<bool>,
    /// Hierarchical, per sub-agent: backing off after a zero grant.
    backing_off: Vec<bool>,
    /// Hierarchical: granted by the root, not yet received (R4.2).
    in_flight: Money,
    /// Optimistic: the root's latest report from each sub-agent.
    reported: Vec<Money>,
    /// Optimistic: each sub-agent's view of the others' committed amount.
    known_others: Vec<Money>,
    /// Σ (w − a) over open reservations (R5.9).
    open_slack: Money,
    /// Spec 04: shortfall in flight per ledger and in total, and each ledger's peak.
    open_short: Vec<Money>,
    peak_short: Vec<Money>,
    open_short_total: Money,
    /// Spec 04 R2.3: histogram of settled output lengths, and how many settled.
    adapt_hist: [u64; ADAPTIVE_BINS],
    adapt_n: u64,
    /// Spec 05: uncertain calls by reservation id, and the money held for them after timeout.
    unknown: BTreeMap<u64, Unk>,
    unknown_held: Money,
    /// Next timeline sample time.
    next_sample: Micros,
    /// Per sub-agent: start of the current starvation period (R5.11).
    starving_since: Vec<Option<Micros>>,
    /// Per sub-agent: start of the current false-starvation period (R5.14).
    false_starving_since: Vec<Option<Micros>>,
    /// Requests admitted per worker, in order; lets tests check common random numbers.
    #[cfg(test)]
    admitted_log: Vec<Vec<Request>>,
    /// Event log, recorded only by `simulate_traced`.
    trace: Option<Trace>,
    /// Spec 02, Central: ids for admission attempts and their reservations.
    next_id: u64,
    /// Spec 02, Central, at the root: reservations whose reply was lost (id → w), ids whose
    /// settlement or release came through the outbox and was applied, and tombstones (ids
    /// released before the root reserved them; a later request with such an id is denied).
    orphans: BTreeMap<u64, Money>,
    applied_ids: BTreeSet<u64>,
    tombs: BTreeSet<u64>,
    /// Spec 02, Central, per sub-agent: its outbox, and whether its retry timer is running.
    outbox: Vec<Vec<OutboxEntry>>,
    outbox_timer: Vec<bool>,
    /// Spec 02, Hierarchical: grants whose first send was lost (id → sub-agent, amount), re-sent
    /// until acknowledged, and those of them a sub-agent has applied (each at most once).
    unacked_grants: BTreeMap<u64, (usize, Money)>,
    applied_grants: BTreeSet<u64>,
    /// Spec 02 R5.4: money held by lost messages now, when it last fell to 0, and whether
    /// `avail_at_start` has been recorded.
    held: Money,
    held_zero_at: Micros,
    start_recorded: bool,
    /// Spec 03 state. `track` is on only for scenarios with a crash or reclaim, so specs 01
    /// and 02 run exactly as before.
    track: bool,
    open_res: BTreeMap<u64, OpenRes>,
    charged: BTreeSet<u64>,
    crashed: Vec<bool>,
    crash_at: Vec<Option<Micros>>,
    epoch: Vec<u64>,
    last_heard: Vec<Micros>,
    /// Root side: revoked, and no replacement yet. Ledger side: revoked and not replaced.
    suspected: Vec<bool>,
    orphaned: Vec<bool>,
    returning: Vec<Money>,
    heartbeat_on: Vec<bool>,
    stranded_now: Money,
    out: RunResult,
}

impl<'a> Sim<'a> {
    fn new(sc: &'a Scenario, strategy: Strategy, seed: u64, budget: Money) -> Self {
        let mut workers = Vec::with_capacity(sc.workers());
        for sub in 0..sc.sub_agents {
            for _ in 0..sc.workers_per_sub {
                let mut rng = SplitMix64::for_worker(seed, workers.len());
                let req = next_request(sc, sub + 1, &mut rng);
                workers.push(Worker {
                    sub,
                    rng,
                    req,
                    attempted: false,
                    false_denied: false,
                    early_false_denied: false,
                    open_call: None,
                    open_wait: None,
                    attempt: 0,
                    reservation: 0,
                    unavailable_seen: false,
                    epoch: 0,
                    slot: workers.len(),
                    stopped: false,
                });
            }
        }
        let mut sim = Self {
            sc,
            strategy,
            budget,
            now: 0,
            end: sc.duration_ms * MS,
            seq: 0,
            queue: BinaryHeap::new(),
            workers,
            ledgers: initial_ledgers(sc, strategy, budget),
            topup_pending: vec![false; sc.sub_agents],
            backing_off: vec![false; sc.sub_agents],
            in_flight: 0,
            reported: vec![0; sc.sub_agents],
            known_others: vec![0; sc.sub_agents],
            open_slack: 0,
            open_short: vec![0; sc.sub_agents + 1],
            peak_short: vec![0; sc.sub_agents + 1],
            open_short_total: 0,
            adapt_hist: [0; ADAPTIVE_BINS],
            adapt_n: 0,
            unknown: BTreeMap::new(),
            unknown_held: 0,
            next_sample: 0,
            starving_since: vec![None; sc.sub_agents],
            false_starving_since: vec![None; sc.sub_agents],
            #[cfg(test)]
            admitted_log: vec![Vec::new(); sc.workers()],
            trace: None,
            next_id: 1,
            orphans: BTreeMap::new(),
            applied_ids: BTreeSet::new(),
            tombs: BTreeSet::new(),
            outbox: vec![Vec::new(); sc.sub_agents],
            outbox_timer: vec![false; sc.sub_agents],
            unacked_grants: BTreeMap::new(),
            applied_grants: BTreeSet::new(),
            held: 0,
            held_zero_at: 0,
            start_recorded: false,
            track: !sc.crashes.is_empty() || sc.reclaim,
            open_res: BTreeMap::new(),
            charged: BTreeSet::new(),
            crashed: vec![false; sc.sub_agents],
            crash_at: vec![None; sc.sub_agents],
            epoch: vec![0; sc.sub_agents],
            last_heard: vec![0; sc.sub_agents],
            suspected: vec![false; sc.sub_agents],
            orphaned: vec![false; sc.sub_agents],
            returning: vec![0; sc.sub_agents],
            heartbeat_on: vec![false; sc.sub_agents],
            stranded_now: 0,
            out: RunResult {
                scenario: sc.name,
                strategy,
                seed,
                budget,
                spent: 0,
                spent_per_sub: vec![0; sc.sub_agents],
                admitted: 0,
                worst_case_admitted: 0,
                actual_admitted: 0,
                root_messages: 0,
                overshoot: 0,
                attempts: 0,
                denials: 0,
                false_denials: 0,
                early_false_denials: 0,
                requests: 0,
                requests_false_denied: 0,
                requests_early_false_denied: 0,
                admission_latency: 0,
                admitted_duration: 0,
                peak_slack: 0,
                starvation_max: vec![0; sc.sub_agents],
                fairness_shortfall: 0,
                unfair_sub_agents: 0,
                denied_attempt_messages: 0,
                exhaustion: Micros::MAX,
                false_starvation_max: vec![0; sc.sub_agents],
                unfair_sub_agents_relative: 0,
                jain_index: 1.0,
                timeline: Vec::new(),
                entitlement_per_sub: Vec::new(),
                max_worst_case: sc.max_worst_case(),
                lost: [0; MsgKind::COUNT],
                orphaned_reservations: 0,
                admission_timeouts: 0,
                topup_timeouts: 0,
                unavailable: 0,
                outbox_sent: 0,
                grants_resent: 0,
                acks_sent: 0,
                held_at_end: 0,
                outbox_left: 0,
                in_flight_at_end: 0,
                undrained_after_heal: 0,
                overshoot_at: None,
                window_admitted: [0; 2],
                window_spent: [0; 2],
                avail_at_start: [0; 2],
                side_attempts: [0; 2],
                side_requests: [0; 2],
                side_unavailable: [0; 2],
                side_requests_unavailable: [0; 2],
                peak_held: 0,
                held_drain: None,
                recovery: None,
                stranded_peak: 0,
                stranded_integral: 0.0,
                stranded_timeline: Vec::new(),
                detect_time: None,
                reclaim_time: None,
                charged_worst_case: 0,
                charged_excess: 0,
                suspicions: 0,
                false_suspicions: 0,
                replacements: 0,
                stale_admissions: 0,
                stale_denials: 0,
                under_held: 0,
                shortfall_peak: 0,
                ledger_shortfall: 0,
                overdrawn_ledgers: 0,
                overdrawn: 0,
                billed: 0,
                uncertain: 0,
                uncertain_ran: 0,
                retries_unknown: 0,
                duplicate_cost: 0,
                missing_records: 0,
                late_charges: 0,
                overcharge: 0,
                undercharge: 0,
                unknown_held_peak: 0,
                unknown_held_integral: 0.0,
                resolution_time: 0,
                heartbeats: 0,
                revocation_messages: 0,
                return_messages: 0,
                end: 0,
            },
        };
        let thinks: Vec<Micros> = sim.workers.iter().map(|w| w.req.think).collect();
        for (worker, think) in thinks.into_iter().enumerate() {
            sim.schedule(think, Event::Issue { worker });
        }
        if strategy == Strategy::Optimistic {
            sim.schedule(sc.sync_ms * MS, Event::SyncTick);
        }
        if strategy != Strategy::Unconstrained {
            for end in sc.partitions.iter().filter_map(|p| p.end) {
                sim.schedule(end + DRAIN_CHECK_AFTER, Event::DrainCheck);
            }
        }
        if strategy != Strategy::Unconstrained {
            for c in &sc.crashes {
                for r in &c.ranks {
                    sim.schedule(c.at, Event::Crash { sub: r - 1 });
                }
            }
        }
        if sim.reclaims() {
            for sub in 0..sc.sub_agents {
                sim.heartbeat_on[sub] = true;
                sim.schedule(sc.heartbeat_ms * MS, Event::Heartbeat { sub });
            }
            sim.schedule(1_000 * MS, Event::DetectTick);
        }
        sim
    }

    /// Spec 03: whether this run detects and revokes (Central and Hierarchical only).
    fn reclaims(&self) -> bool {
        self.sc.reclaim && matches!(self.strategy, Strategy::Central | Strategy::Hierarchical)
    }

    fn schedule(&mut self, after: Micros, event: Event) {
        self.seq += 1;
        self.queue.push(Scheduled { at: self.now + after, seq: self.seq, event });
    }

    fn run(mut self) -> RunResult {
        while self.step() {}
        self.finish();
        self.out
    }

    fn is_hard(&self) -> bool {
        matches!(
            self.strategy,
            Strategy::Central | Strategy::StaticQuota | Strategy::Hierarchical
        )
    }

    /// Handles the next event; false when none is left.
    fn step(&mut self) -> bool {
        let Some(next) = self.queue.pop() else {
            return false;
        };
        // The state before this event is the state at every sample time up to it.
        self.sample_until(next.at);
        self.record_avail_at_start(next.at);
        if self.track {
            let until = next.at.min(self.end);
            self.out.stranded_integral += self.stranded_now as f64 * until.saturating_sub(self.now.min(self.end)) as f64 / 1e6;
        }
        self.now = next.at;
        self.handle(next.event);
        if self.track {
            self.stranded_now = self.stranded();
            self.out.stranded_peak = self.out.stranded_peak.max(self.stranded_now);
        }
        if self.sc.unknown_permille > 0 {
            let until = self.queue.peek().map_or(self.now, |n| n.at);
            self.out.unknown_held_integral += self.unknown_held as f64 * until.saturating_sub(self.now) as f64 / 1e6;
        }
        if self.is_hard() {
            // Spec 04 R4: study 01's checks only where every hold covers its bill.
            // Spec 05 R4.2: and only where the provider's bill is bounded too.
            if self.sc.estimate_safe() && self.sc.outcome_safe() {
                self.check_safety();
                assert!(
                    self.out.billed <= self.budget,
                    "spec 05 R4.2 violated: billed {} > B {} at t = {} µs ({:?}, {}, seed {})",
                    self.out.billed, self.budget, self.now, self.strategy, self.sc.name, self.out.seed
                );
            }
            // Spec 02 R4.1: with partitions, money moves through outboxes, orphaned reservations
            // and un-acknowledged grants; check that none is lost or created at every step.
            if !self.sc.partitions.is_empty() || self.track || !self.sc.estimate_safe() || self.sc.unknown_permille > 0 {
                self.check_conservation();
            }
        }
        true
    }

    /// Records (spent, committed) at every timeline sample time ≤ `t` and ≤ the run's end.
    fn sample_until(&mut self, t: Micros) {
        while self.next_sample <= t.min(self.end) {
            let committed = self.ledgers.iter().map(|l| l.reserved + l.spent).sum();
            self.out.timeline.push((self.out.spent, committed));
            if self.track {
                self.out.stranded_timeline.push(self.stranded_now);
            }
            self.next_sample += TIMELINE_STEP;
        }
    }

    fn finish(&mut self) {
        self.sample_until(self.end);
        if self.is_hard() {
            self.check_conservation();
        }
        if self.strategy != Strategy::Unconstrained {
            self.out.overshoot = (self.out.spent - self.budget).max(0);
        }
        // Starvation periods still open run to the end of the run (R5.11).
        for (sub, since) in self.starving_since.iter().enumerate() {
            if let Some(since) = since {
                let longest = &mut self.out.starvation_max[sub];
                *longest = (*longest).max(self.end.saturating_sub(*since));
            }
        }
        for sub in 0..self.sc.sub_agents {
            self.end_false_starvation(sub, self.end);
        }
        // Waits still open run to the end of the run, like starvation periods.
        if let Some(t) = &mut self.trace {
            for w in &mut self.workers {
                if let Some(i) = w.open_wait.take() {
                    t.waits[i].end = self.end.max(t.waits[i].start);
                }
            }
        }
        self.out.exhaustion = self.out.exhaustion.min(self.end);
        self.out.held_at_end = self.ledgers.iter().map(|l| l.reserved).sum();
        self.finish_estimate();
        self.finish_outcome();
        self.out.outbox_left = self.outbox.iter().map(|o| o.len() as u64).sum();
        self.out.in_flight_at_end = self.in_flight;
        let heal = self.sc.window.as_ref().and_then(|w| w.end);
        self.out.held_drain = match (self.out.peak_held, heal) {
            (0, _) => Some(0),
            (_, Some(heal)) if self.held == 0 => Some(self.held_zero_at.saturating_sub(heal)),
            _ => None,
        };
        self.out.end = self.now;
    }

    /// R4.1, checked after every event with `assert!`, so it is active in
    /// release builds: a violation fails the run instead of being averaged away.
    fn check_safety(&self) {
        let committed: Money = self.ledgers.iter().map(|l| l.reserved + l.spent).sum();
        assert!(
            committed <= self.budget,
            "R4.1 violated: committed {committed} > B {} at t = {} µs ({:?}, {}, seed {})",
            self.budget, self.now, self.strategy, self.sc.name, self.out.seed
        );
        for (i, l) in self.ledgers.iter().enumerate() {
            assert!(
                l.avail >= 0,
                "R4.1 violated: ledger {i} avail {} < 0 at t = {} µs ({:?}, {}, seed {})",
                l.avail, self.now, self.strategy, self.sc.name, self.out.seed
            );
        }
    }

    /// R4.2, checked at the end of the run.
    fn check_conservation(&self) {
        let held: Money = self.ledgers.iter().map(|l| l.avail + l.reserved + l.spent).sum();
        assert_eq!(
            held + self.in_flight,
            self.budget,
            "R4.2 violated: Σ avail + Σ reserved + Σ spent + in flight != B ({:?}, {}, seed {})",
            self.strategy, self.sc.name, self.out.seed
        );
    }

    /// The ledger that admits and settles a sub-agent's calls.
    fn deciding_ledger(&self, sub: usize) -> usize {
        match self.strategy {
            Strategy::Central => ROOT,
            _ => sub + 1,
        }
    }

    /// One-way latency from a worker to its deciding ledger.
    fn one_way(&self) -> Micros {
        let local = self.sc.local_rtt_ms * MS / 2;
        match self.strategy {
            Strategy::Unconstrained => 0,
            Strategy::Central => local + self.sc.root_one_way_ms * MS,
            _ => local,
        }
    }

    fn admits(&self, ledger: usize, sub: usize, worst_case: Money) -> bool {
        let l = &self.ledgers[ledger];
        match self.strategy {
            Strategy::Unconstrained => true,
            // R3.1–R3.3: the deciding ledger (root for Central) must hold w.
            // Spec 04 R2.4: a hold of 0 (policy None) is admitted while avail > 0.
            Strategy::Central | Strategy::StaticQuota | Strategy::Hierarchical if worst_case == 0 => l.avail > 0,
            Strategy::Central | Strategy::StaticQuota | Strategy::Hierarchical => l.avail >= worst_case,
            // R3.4: no hard bound; the view of the others may be stale.
            Strategy::Optimistic if worst_case == 0 => self.known_others[sub] + l.reserved + l.spent < self.budget,
            Strategy::Optimistic => {
                self.known_others[sub] + l.reserved + l.spent + worst_case <= self.budget
            }
        }
    }

    fn root_one_way(&self) -> Micros {
        self.sc.root_one_way_ms * MS
    }

    /// R5.3, R5.4: a denial is false if, globally, `B − committed ≥ w`, and
    /// early if also `B − committed ≥ 0.1 · B`. Counted per attempt and per request.
    fn record_if_false_denial(&mut self, worker: usize, worst_case: Money) -> bool {
        let committed: Money = self.ledgers.iter().map(|l| l.reserved + l.spent).sum();
        let free = self.budget - committed;
        if free < worst_case {
            return false;
        }
        let early = free * 10 >= self.budget;
        self.out.false_denials += 1;
        if early {
            self.out.early_false_denials += 1;
        }
        let w = &mut self.workers[worker];
        if !w.false_denied {
            w.false_denied = true;
            self.out.requests_false_denied += 1;
        }
        if early && !w.early_false_denied {
            w.early_false_denied = true;
            self.out.requests_early_false_denied += 1;
        }
        true
    }

    /// Ends a false-starvation period of `sub` at `now`, if one is open (R5.14).
    fn end_false_starvation(&mut self, sub: usize, now: Micros) {
        if let Some(since) = self.false_starving_since[sub].take() {
            let longest = &mut self.out.false_starvation_max[sub];
            *longest = (*longest).max(now.saturating_sub(since));
        }
    }

    /// Spec 02 R2.1: whether a message between sub-agent `sub` and the root, arriving now, is
    /// delivered. A lost one is counted; one already counted in `root_messages` when it was sent
    /// is taken out of that count again, so `root_messages` stays the delivered messages.
    fn delivered(&mut self, sub: usize, kind: MsgKind, counted_at_send: bool) -> bool {
        if self.sc.link_up(sub, self.now) {
            return true;
        }
        self.note_lost(sub, kind, self.now);
        if counted_at_send {
            self.out.root_messages -= 1;
        }
        false
    }

    /// Counts a message lost on the cut link of `sub` at time `at`.
    fn note_lost(&mut self, sub: usize, kind: MsgKind, at: Micros) {
        self.out.lost[kind as usize] += 1;
        if let Some(t) = &mut self.trace {
            t.lost.push((at, kind, sub));
        }
    }

    /// Spec 02 R3.5: puts an entry in a sub-agent's outbox and starts its retry timer. The first
    /// send happens on the next tick: the simulator queues an entry only after a loss, so the
    /// sender has already waited for an acknowledgement that did not come.
    fn queue_outbox(&mut self, sub: usize, entry: OutboxEntry) {
        self.outbox[sub].push(entry);
        if !self.outbox_timer[sub] {
            self.outbox_timer[sub] = true;
            self.schedule(self.sc.outbox_retry_ms * MS, Event::OutboxRetry { sub });
        }
    }

    /// Schedules the timer of a message sent `ago` µs before now, set to fire `timeout_ms` after sending.
    fn schedule_timeout(&mut self, ago: Micros, event: Event) {
        let after = (self.sc.timeout_ms * MS).saturating_sub(ago);
        self.schedule(after, event);
    }

    /// Hierarchical (R3.3): ask the root for a top-up when below two maximum
    /// worst cases, unless a request is outstanding or the sub-agent backs off.
    fn maybe_request_topup(&mut self, sub: usize) {
        if self.strategy != Strategy::Hierarchical
            || self.now >= self.end
            || self.crashed[sub]
            || self.topup_pending[sub]
            || self.backing_off[sub]
            || self.ledgers[sub + 1].avail >= 2 * self.sc.max_worst_case()
        {
            return;
        }
        self.topup_pending[sub] = true;
        self.out.root_messages += 1;
        let l = self.root_one_way();
        self.schedule(l, Event::TopUpAtRoot { sub });
    }

    /// Spec 02 R5: 0 if `sub` is on the window's cut-off side, 1 otherwise.
    fn side(&self, sub: usize) -> usize {
        usize::from(!self.sc.window.as_ref().is_some_and(|w| w.ranks.contains(&(sub + 1))))
    }

    fn in_window(&self, t: Micros) -> bool {
        self.sc.window.as_ref().is_some_and(|w| t >= w.start && t < w.end.unwrap_or(self.end))
    }

    /// R5.3: before the first event at or after the window's start, the state is the state at the start.
    fn record_avail_at_start(&mut self, t: Micros) {
        let Some(start) = self.sc.window.as_ref().map(|w| w.start) else { return };
        if self.start_recorded || t < start {
            return;
        }
        self.start_recorded = true;
        for sub in 0..self.sc.sub_agents {
            let own = &self.ledgers[sub + 1];
            let avail = match self.strategy {
                Strategy::Unconstrained | Strategy::Central => 0,
                Strategy::StaticQuota | Strategy::Hierarchical => own.avail,
                Strategy::Optimistic => (self.budget - self.known_others[sub] - own.reserved - own.spent).max(0),
            };
            let side = self.side(sub);
            self.out.avail_at_start[side] += avail;
        }
    }

    /// R5.4: money starts or stops being held by a lost message.
    fn hold(&mut self, amount: Money) {
        self.held += amount;
        self.out.peak_held = self.out.peak_held.max(self.held);
    }

    fn unhold(&mut self, amount: Money) {
        self.held -= amount;
        if self.held == 0 {
            self.held_zero_at = self.now;
        }
    }

    /// R5.5: the first sign after heal that the cut-off side `sub` works with the root again.
    fn note_recovery(&mut self, sub: usize) {
        let Some(heal) = self.sc.window.as_ref().and_then(|w| w.end) else { return };
        if self.out.recovery.is_none() && self.side(sub) == 0 && self.now >= heal {
            self.out.recovery = Some(self.now - heal);
        }
    }

    /// Counts an attempt of `worker`, and its request on the first attempt (R5.2, R5.3).
    fn count_attempt(&mut self, worker: usize) {
        let side = self.side(self.workers[worker].sub);
        self.out.attempts += 1;
        self.out.side_attempts[side] += 1;
        if !self.workers[worker].attempted {
            self.workers[worker].attempted = true;
            self.out.requests += 1;
            self.out.side_requests[side] += 1;
        }
    }

    /// Settles a reservation of `w` at actual cost `a` at `ledger` (spec 01 R2.3).
    fn apply_settlement(&mut self, ledger: usize, sub: usize, worst_case: Money, actual: Money) {
        let l = &mut self.ledgers[ledger];
        l.reserved -= worst_case;
        l.spent += actual;
        l.avail += worst_case - actual;
        self.open_slack -= worst_case - actual;
        let short = (actual - worst_case).max(0);
        self.open_short[ledger] -= short;
        self.open_short_total -= short;
        self.out.spent += actual;
        self.out.spent_per_sub[sub] += actual;
        if self.strategy != Strategy::Unconstrained && self.out.spent > self.budget && self.out.overshoot_at.is_none() {
            self.out.overshoot_at = Some(self.now);
        }
    }

    /// Spec 05 R2.1: a draw in 0..1000 from (seed, reservation id, salt), independent of every
    /// worker's random stream.
    fn draw(&self, id: u64, salt: u64) -> u64 {
        mix(mix(self.out.seed ^ salt.wrapping_mul(GOLDEN)) ^ id) % 1_000
    }

    /// Spec 05 R2: an admitted call becomes uncertain: the provider bills it at its end if it
    /// ran, and the worker sees a timeout instead of its reply.
    fn start_unknown(&mut self, worker: usize, ledger: usize, sub: usize, req: Request, back: Micros) {
        let id = self.workers[worker].reservation;
        let ran = self.draw(id, 2) < self.sc.ran_pct * 10;
        let missing = ran && self.draw(id, 3) < self.sc.missing_pct * 10;
        let u = Unk {
            ledger,
            sub,
            slot: self.workers[worker].slot,
            held: req.held,
            actual: if ran { req.actual } else { 0 },
            req_actual: req.actual,
            ran,
            missing,
            state: UnkState::Pending,
            admitted: self.now,
            timeout: 0,
            record: None,
            charged: 0,
        };
        self.unknown.insert(id, u);
        self.out.uncertain += 1;
        if ran {
            self.out.uncertain_ran += 1;
            self.schedule(back + req.duration, Event::ProviderEnd { id });
        }
        self.schedule(back + self.sc.call_timeout_ms * MS, Event::UnknownTimeout { worker, id });
    }

    /// Spec 05: resolves an uncertain call by charging `charged` (0: a release) and freeing the
    /// rest of its hold.
    fn resolve(&mut self, id: u64, mut u: Unk, charged: Money, how: &'static str) {
        self.apply_settlement(u.ledger, u.sub, u.held, charged);
        // apply_settlement removed held − charged from the open slack; admission added
        // held − req_actual.
        self.open_slack += u.req_actual - charged;
        u.charged = charged;
        self.finish_unknown(id, u, how);
    }

    /// Spec 05: frees the hold of an uncertain call without charging; a record that may still
    /// come is charged late.
    fn release_unknown(&mut self, id: u64, mut u: Unk) {
        self.apply_settlement(u.ledger, u.sub, u.held, 0);
        self.open_slack += u.req_actual;
        let awaits = self.sc.outcome != OutcomePolicy::Release && u.ran && !u.missing && u.record.is_none();
        if awaits {
            u.state = UnkState::Released;
            self.unknown.insert(id, u);
        } else {
            self.finish_unknown(id, u, "released");
        }
    }

    fn finish_unknown(&mut self, id: u64, mut u: Unk, how: &'static str) {
        u.state = UnkState::Done;
        self.out.resolution_time += self.now.saturating_sub(u.timeout);
        let billed = u.actual;
        self.out.overcharge += (u.charged - billed).max(0);
        self.out.undercharge += (billed - u.charged).max(0);
        self.unknown.insert(id, u);
        if let Some(t) = &mut self.trace {
            t.unknown.push(TraceUnknown {
                worker: u.slot,
                admitted: u.admitted,
                timeout: u.timeout,
                ran: u.ran,
                record: u.record,
                resolved: self.now,
                how,
                held: u.held,
                actual: u.actual,
                charged: u.charged,
            });
        }
    }

    /// Spec 05 R4.3: every uncertain call resolved. A released call whose record never comes
    /// (missing) was resolved at its release; one still awaiting its record would be a bug.
    fn finish_outcome(&mut self) {
        if self.sc.unknown_permille == 0 {
            return;
        }
        let open = self.unknown.values().filter(|u| u.state != UnkState::Done).count();
        assert_eq!(open, 0, "spec 05 R4.3 violated: {open} uncertain calls unresolved ({:?}, {}, seed {})", self.strategy, self.sc.name, self.out.seed);
        assert_eq!(self.unknown_held, 0, "spec 05: money still held for uncertain calls");
    }

    /// Spec 04 R2.3: the adaptive policy's output estimate: the upper edge of the histogram bin
    /// where the settled outputs first reach the quantile. None before warm-up or for other policies.
    fn learned_output(&self) -> Option<u64> {
        let Policy::Adaptive(q) = self.sc.policy else { return None };
        if self.adapt_n < ADAPTIVE_WARMUP {
            return None;
        }
        let need = (self.adapt_n * q).div_ceil(1_000).max(1);
        let width = (self.sc.max_tokens + 1).div_ceil(ADAPTIVE_BINS as u64);
        let mut cum = 0;
        for (i, n) in self.adapt_hist.iter().enumerate() {
            cum += n;
            if cum >= need {
                return Some(((i as u64 + 1) * width - 1).min(self.sc.max_tokens));
            }
        }
        Some(self.sc.max_tokens)
    }

    /// Spec 04 R5.3, R5.4: an admitted call short by `short` (≤ 0: fully held).
    fn note_shortfall(&mut self, ledger: usize, short: Money) {
        if short <= 0 {
            return;
        }
        self.out.under_held += 1;
        self.open_short[ledger] += short;
        self.peak_short[ledger] = self.peak_short[ledger].max(self.open_short[ledger]);
        self.open_short_total += short;
        self.out.shortfall_peak = self.out.shortfall_peak.max(self.open_short_total);
    }

    /// Spec 04 R4.3, R5.5: overdrawn ledgers, and the bound of design section 1: a hard
    /// strategy's ledger ends at most its own peak shortfall in flight below zero, so the team
    /// overshoots by at most the sum of those peaks (one ledger for Central).
    fn finish_estimate(&mut self) {
        self.out.ledger_shortfall = self.peak_short.iter().sum();
        // Optimistic's ledgers hold no money of their own (study 01 R3.4): not counted.
        let hard = self.is_hard();
        for (i, l) in self.ledgers.iter().enumerate().filter(|_| hard) {
            if l.avail < 0 {
                self.out.overdrawn_ledgers += 1;
                self.out.overdrawn -= l.avail;
                if self.is_hard() && self.sc.unknown_permille == 0 {
                    assert!(
                        -l.avail <= self.peak_short[i],
                        "spec 04 R4.3 violated: ledger {i} ends at {} below its peak shortfall {} ({:?}, {}, seed {})",
                        l.avail, self.peak_short[i], self.strategy, self.sc.name, self.out.seed
                    );
                }
            }
        }
        if self.is_hard() && self.sc.unknown_permille == 0 {
            let overshoot = (self.out.spent - self.budget).max(0);
            assert!(overshoot <= self.out.ledger_shortfall, "spec 04 R4.3 violated: overshoot {overshoot} > Σ ledger shortfall peaks {} ({:?}, seed {})", self.out.ledger_shortfall, self.strategy, self.out.seed);
        }
    }

    fn handle(&mut self, event: Event) {
        // Spec 03: a stopped worker (crashed, or denied as stale) does nothing more.
        if let Event::Issue { worker } | Event::Decide { worker } | Event::CallEnd { worker } | Event::AdmissionTimeout { worker, .. } = event
            && self.workers[worker].stopped
        {
            return;
        }
        match event {
            Event::Issue { worker } => {
                // No new attempts after the run's duration; open calls still finish.
                if self.now >= self.end {
                    return;
                }
                let one_way = self.one_way();
                self.workers[worker].attempt = self.next_id;
                self.next_id += 1;
                self.schedule(one_way, Event::Decide { worker });
            }
            Event::Decide { worker } => {
                // Spec 04: the hold from the ledger's estimate, and the bill at the provider's
                // prices now. With study 01's defaults both are unchanged.
                if !self.sc.exact_estimate() {
                    let learned = self.learned_output();
                    let (now, sc) = (self.now, self.sc);
                    let w = &mut self.workers[worker];
                    w.req.held = sc.hold(&w.req, learned);
                    w.req.actual = sc.bill(&w.req, now);
                }
                let (sub, req) = (self.workers[worker].sub, self.workers[worker].req);
                let ledger = self.deciding_ledger(sub);
                let back = self.one_way();
                let now = self.now;
                if self.strategy == Strategy::Central {
                    // Spec 02: the request may be lost, or the root decides and its reply is lost.
                    // Either way the worker learns nothing and its timer fires (B4 reacts to it).
                    let id = self.workers[worker].attempt;
                    if !self.delivered(sub, MsgKind::AdmissionRequest, false) {
                        self.schedule_timeout(back, Event::AdmissionTimeout { worker, id });
                        return;
                    }
                    if !self.sc.link_up(sub, now + back) {
                        self.out.root_messages += 1; // the request
                        self.note_lost(sub, MsgKind::AdmissionReply, now + back);
                        if !self.tombs.contains(&id) && self.admits(ledger, sub, req.held) {
                            // Reserved at the root, but the call never runs: the worker's release
                            // (sent when its timer fires) frees it.
                            let l = &mut self.ledgers[ledger];
                            l.avail -= req.held;
                            l.reserved += req.held;
                            self.orphans.insert(id, req.held);
                            self.out.orphaned_reservations += 1;
                            self.hold(req.held);
                        }
                        self.schedule_timeout(back, Event::AdmissionTimeout { worker, id });
                        return;
                    }
                    self.out.root_messages += 2; // admission request and reply
                }
                // Spec 03 R3.2: a request of an incarnation that was revoked.
                let stale = self.track && self.workers[worker].epoch < self.epoch[sub];
                if stale && self.sc.epochs {
                    self.out.stale_denials += 1;
                    self.workers[worker].stopped = true;
                    self.note_reclaim("stale-denied", sub, 0);
                    return;
                }
                self.count_attempt(worker);
                // A tombstoned id was released before the root saw its request (design 3.1, A4).
                let tombstoned = self.strategy == Strategy::Central && self.tombs.contains(&self.workers[worker].attempt);
                if !tombstoned && self.admits(ledger, sub, req.held) {
                    self.workers[worker].reservation = self.workers[worker].attempt;
                    if self.track {
                        let (id, epoch) = (self.workers[worker].attempt, self.workers[worker].epoch);
                        self.open_res.insert(id, OpenRes { sub, ledger, worker, worst_case: req.held, actual: req.actual, epoch });
                        if stale {
                            self.out.stale_admissions += 1;
                            self.note_reclaim("stale-admitted", sub, req.held);
                        }
                    }
                    let l = &mut self.ledgers[ledger];
                    l.avail -= req.held;
                    l.reserved += req.held;
                    self.out.admitted += 1;
                    self.out.worst_case_admitted += req.held;
                    self.out.actual_admitted += req.actual;
                    self.out.admission_latency += 2 * back;
                    self.out.admitted_duration += req.duration;
                    if self.in_window(now) {
                        let side = self.side(sub);
                        self.out.window_admitted[side] += 1;
                        self.out.window_spent[side] += req.actual;
                    }
                    if self.strategy == Strategy::Central {
                        self.note_recovery(sub);
                    }
                    // The simulator knows a at admission; a real ledger does not (R5.9).
                    self.open_slack += req.held - req.actual;
                    self.note_shortfall(ledger, req.actual - req.held);
                    self.out.peak_slack = self.out.peak_slack.max(self.open_slack);
                    #[cfg(test)]
                    self.admitted_log[worker].push(req);
                    if let Some(t) = &mut self.trace {
                        let w = &mut self.workers[worker];
                        if let Some(i) = w.open_wait.take() {
                            t.waits[i].end = now;
                        }
                        w.open_call = Some(t.calls.len());
                        t.calls.push(TraceCall {
                            worker: w.slot,
                            admitted: now,
                            settled: 0,
                            worst_case: req.held,
                            actual: req.actual,
                        });
                    }
                    if let Some(since) = self.starving_since[sub].take() {
                        let longest = &mut self.out.starvation_max[sub];
                        *longest = (*longest).max(now - since);
                    }
                    self.end_false_starvation(sub, now);
                    let id = self.workers[worker].reservation;
                    if self.sc.unknown_permille > 0 && self.draw(id, 1) < self.sc.unknown_permille {
                        self.start_unknown(worker, ledger, sub, req, back);
                    } else {
                        self.schedule(back + req.duration, Event::CallEnd { worker });
                    }
                } else {
                    self.out.denials += 1;
                    if self.strategy == Strategy::Central {
                        self.out.denied_attempt_messages += 2;
                    }
                    let is_false = self.record_if_false_denial(worker, req.worst_case);
                    if let Some(t) = &mut self.trace {
                        let w = &mut self.workers[worker];
                        let slot = w.slot;
                        let i = *w.open_wait.get_or_insert_with(|| {
                            t.waits.push(TraceWait { worker: slot, start: now, end: now, denials: 0, false_denials: 0 });
                            t.waits.len() - 1
                        });
                        t.waits[i].denials += 1;
                        t.waits[i].false_denials += u32::from(is_false);
                    }
                    if is_false {
                        if self.false_starving_since[sub].is_none() {
                            self.false_starving_since[sub] = Some(now);
                        }
                    } else {
                        self.end_false_starvation(sub, now);
                        self.out.exhaustion = self.out.exhaustion.min(now);
                    }
                    if self.starving_since[sub].is_none() {
                        self.starving_since[sub] = Some(now);
                    }
                    let wait = back + self.sc.retry_ms * MS;
                    self.schedule(wait, Event::Issue { worker });
                }
                self.maybe_request_topup(sub);
            }
            Event::CallEnd { worker } => {
                let w = &mut self.workers[worker];
                let (sub, done) = (w.sub, w.req);
                self.out.billed += done.actual;
                w.req = next_request(self.sc, sub + 1, &mut w.rng);
                let bin = (done.output_tokens as usize * ADAPTIVE_BINS / (self.sc.max_tokens as usize + 1)).min(ADAPTIVE_BINS - 1);
                self.adapt_hist[bin] += 1;
                self.adapt_n += 1;
                w.attempted = false;
                w.false_denied = false;
                w.early_false_denied = false;
                w.unavailable_seen = false;
                let think = w.req.think;
                let ledger = self.deciding_ledger(sub);
                let one_way = self.one_way();
                if self.strategy == Strategy::Central {
                    self.out.root_messages += 1; // settlement
                }
                self.schedule(
                    one_way,
                    Event::Settle {
                        ledger,
                        sub,
                        id: self.workers[worker].reservation,
                        worst_case: done.held,
                        actual: done.actual,
                    },
                );
                if let Some(t) = &mut self.trace
                    && let Some(i) = self.workers[worker].open_call.take()
                {
                    t.calls[i].settled = self.now + one_way;
                }
                self.schedule(think, Event::Issue { worker });
            }
            Event::Settle { ledger, sub, id, worst_case, actual } => {
                // Spec 03: a reservation charged at w on revocation is not settled again.
                if self.track && self.charged.contains(&id) {
                    return;
                }
                // Only Central settles across the link; the others settle at their own ledger.
                // A lost settlement keeps w reserved at the root and waits in the outbox (R3.5).
                if ledger == ROOT && self.strategy == Strategy::Central && !self.delivered(sub, MsgKind::Settlement, true) {
                    let queued = self.now;
                    self.queue_outbox(sub, OutboxEntry { id, kind: OutboxKind::Settle { worst_case, actual }, queued });
                    self.hold(worst_case);
                    return;
                }
                self.open_res.remove(&id);
                self.apply_settlement(ledger, sub, worst_case, actual);
            }
            Event::TopUpAtRoot { sub } => {
                if !self.delivered(sub, MsgKind::TopUpRequest, true) {
                    let l = self.root_one_way();
                    self.schedule_timeout(l, Event::TopUpTimeout { sub });
                    return;
                }
                let size = self.budget / (self.sc.topup_divisor as Money * self.sc.sub_agents as Money);
                // Spec 03 (task A3's rule): no new money for a revoked sub-agent.
                let size = if self.track && self.suspected[sub] { 0 } else { size };
                let amount = size.min(self.ledgers[ROOT].avail);
                self.ledgers[ROOT].avail -= amount;
                self.in_flight += amount;
                self.out.root_messages += 1;
                let l = self.root_one_way();
                let id = self.next_id;
                self.next_id += 1;
                self.schedule(l, Event::Grant { sub, amount, id, resent: false });
            }
            Event::Grant { sub, amount, id, resent } => {
                let l = self.root_one_way();
                if !self.delivered(sub, MsgKind::Grant, !resent) {
                    if !resent {
                        // The sub-agent's top-up timer fires; the root re-sends a grant that
                        // carries money until it is acknowledged. It stays in in_flight meanwhile.
                        self.schedule_timeout(2 * l, Event::TopUpTimeout { sub });
                        if amount > 0 {
                            self.unacked_grants.insert(id, (sub, amount));
                            self.hold(amount);
                            self.schedule_timeout(l, Event::GrantResend { sub, id });
                        }
                    }
                    return;
                }
                if resent {
                    self.out.acks_sent += 1;
                    self.schedule(l, Event::GrantAck { sub, id });
                }
                // Only grants that were re-sent can arrive twice; apply each id once (R3.3).
                if self.unacked_grants.contains_key(&id) {
                    if !self.applied_grants.insert(id) {
                        return;
                    }
                    self.unhold(amount);
                }
                self.topup_pending[sub] = false;
                // Spec 03 (task A3's rule): money reaching a revoked, unreplaced ledger is sent on.
                if self.track && self.orphaned[sub] && amount > 0 {
                    self.send_back(sub, amount);
                    return;
                }
                self.in_flight -= amount;
                if amount > 0 {
                    self.ledgers[sub + 1].avail += amount;
                    if let Some(t) = &mut self.trace {
                        t.grants.push((sub, self.now, amount));
                    }
                    self.note_recovery(sub);
                    self.maybe_request_topup(sub);
                } else if self.now < self.end {
                    self.backing_off[sub] = true;
                    let backoff = self.sc.backoff_ms * MS;
                    self.schedule(backoff, Event::BackoffEnd { sub });
                }
            }
            Event::BackoffEnd { sub } => {
                self.backing_off[sub] = false;
                self.maybe_request_topup(sub);
            }
            Event::SyncTick => {
                if self.now >= self.end {
                    return;
                }
                let l = self.root_one_way();
                for sub in 0..self.sc.sub_agents {
                    if self.crashed[sub] {
                        continue;
                    }
                    let own = &self.ledgers[sub + 1];
                    let committed = own.reserved + own.spent;
                    self.out.root_messages += 1;
                    self.schedule(l, Event::SyncAtRoot { sub, committed });
                }
                self.schedule(self.sc.sync_ms * MS, Event::SyncTick);
            }
            Event::SyncAtRoot { sub, committed } => {
                // A lost report: the root keeps the last one it got, and sends no reply.
                if !self.delivered(sub, MsgKind::SyncReport, true) {
                    return;
                }
                self.reported[sub] = committed;
                let others = self.reported.iter().sum::<Money>() - committed;
                self.out.root_messages += 1;
                let l = self.root_one_way();
                self.schedule(l, Event::SyncReply { sub, others });
            }
            Event::SyncReply { sub, others } => {
                // A lost reply: the sub-agent keeps its last view (R3.4).
                if !self.delivered(sub, MsgKind::SyncReply, true) {
                    return;
                }
                self.known_others[sub] = others;
                self.note_recovery(sub);
            }
            Event::AdmissionTimeout { worker, id } => {
                // Spec 02 R3.1: an unavailability denial. The worker never starts this attempt's
                // call, releases its id in case the root reserved it, and retries after 5 s.
                self.out.admission_timeouts += 1;
                self.out.unavailable += 1;
                self.count_attempt(worker);
                let sub = self.workers[worker].sub;
                let side = self.side(sub);
                self.out.side_unavailable[side] += 1;
                if !self.workers[worker].unavailable_seen {
                    self.workers[worker].unavailable_seen = true;
                    self.out.side_requests_unavailable[side] += 1;
                }
                if self.starving_since[sub].is_none() {
                    self.starving_since[sub] = Some(self.now);
                }
                let queued = self.now;
                self.queue_outbox(sub, OutboxEntry { id, kind: OutboxKind::Release, queued });
                self.schedule(self.sc.retry_ms * MS, Event::Issue { worker });
            }
            Event::TopUpTimeout { sub } => {
                // Spec 02 R3.3: a top-up without an answer has failed; back off as after a zero
                // grant. The sub-agent keeps admitting from its own balance meanwhile.
                self.out.topup_timeouts += 1;
                if !self.topup_pending[sub] {
                    return; // answered meanwhile (a re-sent grant arrived first)
                }
                self.topup_pending[sub] = false;
                if self.now < self.end && !self.backing_off[sub] {
                    self.backing_off[sub] = true;
                    let backoff = self.sc.backoff_ms * MS;
                    self.schedule(backoff, Event::BackoffEnd { sub });
                }
            }
            Event::GrantResend { sub, id } => {
                let Some(&(_, amount)) = self.unacked_grants.get(&id) else {
                    return; // acknowledged
                };
                if self.now >= self.end + OUTBOX_GRACE {
                    return; // left in in_flight and reported (in_flight_at_end)
                }
                self.out.grants_resent += 1;
                let l = self.root_one_way();
                self.schedule(l, Event::Grant { sub, amount, id, resent: true });
                self.schedule(self.sc.timeout_ms * MS, Event::GrantResend { sub, id });
            }
            Event::GrantAck { sub, id } => {
                if self.delivered(sub, MsgKind::GrantAck, false) {
                    self.unacked_grants.remove(&id);
                }
            }
            Event::OutboxRetry { sub } => {
                if self.outbox[sub].is_empty() || self.now >= self.end + OUTBOX_GRACE || self.crashed[sub] {
                    self.outbox_timer[sub] = false;
                    return;
                }
                let l = self.root_one_way();
                self.out.outbox_sent += 1;
                self.schedule(l, Event::OutboxAtRoot { sub, sent: self.now });
                self.schedule(self.sc.outbox_retry_ms * MS, Event::OutboxRetry { sub });
            }
            Event::OutboxAtRoot { sub, sent } => {
                if !self.delivered(sub, MsgKind::OutboxBatch, false) {
                    return;
                }
                let batch: Vec<OutboxEntry> = self.outbox[sub].iter().filter(|e| e.queued <= sent).copied().collect();
                for entry in batch {
                    self.apply_outbox_entry(sub, entry);
                }
                self.out.acks_sent += 1;
                let l = self.root_one_way();
                self.schedule(l, Event::OutboxAck { sub, sent });
            }
            Event::OutboxAck { sub, sent } => {
                if self.delivered(sub, MsgKind::OutboxAck, false) {
                    self.outbox[sub].retain(|e| e.queued > sent);
                }
            }
            Event::Crash { sub } => self.crash(sub),
            Event::Heartbeat { sub } => {
                if self.crashed[sub] || self.now >= self.end {
                    self.heartbeat_on[sub] = false;
                    return;
                }
                self.out.heartbeats += 1;
                let l = self.root_one_way();
                self.schedule(l, Event::HeartbeatAtRoot { sub });
                self.schedule(self.sc.heartbeat_ms * MS, Event::Heartbeat { sub });
            }
            Event::HeartbeatAtRoot { sub } => {
                // A lost heartbeat is simply missing; the root ignores a revoked incarnation's.
                if self.sc.link_up(sub, self.now) && !self.suspected[sub] {
                    self.last_heard[sub] = self.now;
                }
            }
            Event::DetectTick => {
                if self.now >= self.end {
                    return;
                }
                let timeout = self.sc.detect_ms * MS;
                for sub in 0..self.sc.sub_agents {
                    if !self.suspected[sub] && self.now.saturating_sub(self.last_heard[sub]) >= timeout {
                        self.suspect(sub);
                    }
                }
                self.schedule(1_000 * MS, Event::DetectTick);
            }
            Event::RevokeAtLedger { sub, epoch } => {
                if !self.sc.link_up(sub, self.now) {
                    self.out.revocation_messages += 1;
                    let l = self.root_one_way();
                    self.schedule(self.sc.outbox_retry_ms * MS + l, Event::RevokeAtLedger { sub, epoch });
                    return;
                }
                if self.epoch[sub] < epoch {
                    self.apply_revocation(sub, epoch);
                }
            }
            Event::ReturnAtRoot { sub, amount } => {
                if !self.sc.link_up(sub, self.now) {
                    self.out.return_messages += 1;
                    let l = self.root_one_way();
                    self.schedule(self.sc.outbox_retry_ms * MS + l, Event::ReturnAtRoot { sub, amount });
                    return;
                }
                self.in_flight -= amount;
                self.returning[sub] -= amount;
                self.ledgers[ROOT].avail += amount;
                self.note_reclaim("returned", sub, amount);
                if self.returning[sub] == 0 {
                    self.reclaimed(sub);
                }
            }
            Event::ProviderEnd { id } => {
                let u = self.unknown[&id];
                self.out.billed += u.actual;
                if u.missing {
                    self.out.missing_records += 1;
                } else {
                    self.schedule(self.sc.record_ms * MS, Event::Record { id });
                }
            }
            Event::UnknownTimeout { worker, id } => {
                if let Some(t) = &mut self.trace
                    && let Some(i) = self.workers[worker].open_call.take()
                {
                    t.calls[i].settled = self.now;
                }
                let u = self.unknown[&id];
                let w = &mut self.workers[worker];
                if self.sc.retry_unknown {
                    // The same request again, as a new attempt (spec 05 R2.4).
                    self.out.retries_unknown += 1;
                    if u.ran {
                        self.out.duplicate_cost += u.actual;
                    }
                    self.schedule(self.sc.retry_ms * MS, Event::Issue { worker });
                } else {
                    let sub = w.sub;
                    w.req = next_request(self.sc, sub + 1, &mut w.rng);
                    w.attempted = false;
                    w.false_denied = false;
                    w.early_false_denied = false;
                    w.unavailable_seen = false;
                    let think = w.req.think;
                    self.schedule(think, Event::Issue { worker });
                }
                let one_way = self.one_way();
                self.schedule(one_way, Event::LedgerUnknown { id });
            }
            Event::LedgerUnknown { id } => {
                let mut u = self.unknown[&id];
                u.timeout = self.now;
                let recorded = u.record.is_some();
                match self.sc.outcome {
                    OutcomePolicy::Release => self.resolve(id, u, 0, "released"),
                    OutcomePolicy::WorstCase => self.resolve(id, u, u.held, "charged w"),
                    OutcomePolicy::Reconcile | OutcomePolicy::ReleaseCorrect if recorded => self.resolve(id, u, u.actual, "settled"),
                    OutcomePolicy::Reconcile => {
                        u.state = UnkState::Held;
                        self.unknown.insert(id, u);
                        self.unknown_held += u.held;
                        self.out.unknown_held_peak = self.out.unknown_held_peak.max(self.unknown_held);
                        self.schedule(self.sc.deadline_ms * MS, Event::Deadline { id });
                    }
                    OutcomePolicy::ReleaseCorrect => self.release_unknown(id, u),
                }
            }
            Event::Record { id } => {
                let mut u = self.unknown[&id];
                u.record = Some(self.now);
                match u.state {
                    UnkState::Pending => {
                        self.unknown.insert(id, u);
                    }
                    UnkState::Held => {
                        self.unknown_held -= u.held;
                        self.resolve(id, u, u.actual, "settled");
                    }
                    UnkState::Released => {
                        // A late charge: the hold was freed, so the bill comes out of avail.
                        let l = &mut self.ledgers[u.ledger];
                        l.avail -= u.actual;
                        l.spent += u.actual;
                        self.out.spent += u.actual;
                        self.out.spent_per_sub[u.sub] += u.actual;
                        self.out.late_charges += 1;
                        u.charged = u.actual;
                        self.finish_unknown(id, u, "charged late");
                    }
                    UnkState::Done => {}
                }
            }
            Event::Deadline { id } => {
                let u = self.unknown[&id];
                if u.state == UnkState::Held {
                    self.unknown_held -= u.held;
                    self.release_unknown(id, u);
                }
            }
            Event::Replace { sub } => self.replace(sub),
            Event::DrainCheck => {
                let open = self.outbox.iter().map(Vec::len).sum::<usize>() + self.unacked_grants.len() + self.orphans.len();
                self.out.undrained_after_heal += open as u64;
            }
        }
    }

    fn note_reclaim(&mut self, kind: &'static str, sub: usize, amount: Money) {
        if let Some(t) = &mut self.trace {
            t.reclaim.push((self.now, kind, sub, amount));
        }
    }

    /// Spec 03 R5.1: money no live agent can spend. Per crashed sub-agent, until it is replaced:
    /// what its ledger still holds (available and reserved; Central: its open reservations at
    /// the root), plus revoked money on its way back to the root.
    fn stranded(&self) -> Money {
        (0..self.sc.sub_agents)
            .filter(|&s| self.crashed[s])
            .map(|s| {
                let held = match self.strategy {
                    Strategy::Central => self.open_res.values().filter(|r| r.sub == s).map(|r| r.worst_case).sum(),
                    // Optimistic holds no money, but its open reservations stay in the others'
                    // views of its total: that headroom is lost (Q5).
                    Strategy::Optimistic | Strategy::Unconstrained => self.ledgers[s + 1].reserved,
                    _ => self.ledgers[s + 1].avail + self.ledgers[s + 1].reserved,
                };
                held + self.returning[s]
            })
            .sum()
    }

    /// Spec 03 R2.1: the sub-agent and every worker of it stop. Open calls never end.
    fn crash(&mut self, sub: usize) {
        if self.crashed[sub] {
            return;
        }
        self.crashed[sub] = true;
        self.crash_at[sub] = Some(self.now);
        for w in self.workers.iter_mut().filter(|w| w.sub == sub) {
            w.stopped = true;
        }
        self.note_reclaim("crash", sub, 0);
    }

    /// Spec 03 R3.1: the root suspects `sub`. Central revokes at once (the reservations are at
    /// the root); Hierarchical sends the revocation to the sub-agent's ledger.
    fn suspect(&mut self, sub: usize) {
        self.suspected[sub] = true;
        self.out.suspicions += 1;
        if !self.crashed[sub] {
            self.out.false_suspicions += 1;
        }
        if let Some(at) = self.crash_at[sub] {
            let d = self.now - at;
            self.out.detect_time = Some(self.out.detect_time.map_or(d, |x| x.max(d)));
        }
        self.note_reclaim(if self.crashed[sub] { "suspect" } else { "false-suspect" }, sub, 0);
        let epoch = self.epoch[sub] + 1;
        match self.strategy {
            Strategy::Central => self.apply_revocation(sub, epoch),
            _ => {
                self.out.revocation_messages += 1;
                let l = self.root_one_way();
                self.schedule(l, Event::RevokeAtLedger { sub, epoch });
            }
        }
    }

    /// Spec 03 R3.2, R3.3, R3.5: at the deciding ledger, move to `epoch`, charge every open
    /// reservation of an older epoch at its worst case, and send the available balance back.
    fn apply_revocation(&mut self, sub: usize, epoch: u64) {
        self.epoch[sub] = epoch;
        self.note_reclaim("revoke", sub, 0);
        let ids: Vec<u64> = self.open_res.iter().filter(|(_, r)| r.sub == sub && r.epoch < epoch).map(|(id, _)| *id).collect();
        for id in ids {
            let r = self.open_res.remove(&id).expect("listed above");
            self.charged.insert(id);
            let l = &mut self.ledgers[r.ledger];
            l.reserved -= r.worst_case;
            l.spent += r.worst_case;
            self.open_slack -= r.worst_case - r.actual;
            self.out.spent += r.worst_case;
            self.out.spent_per_sub[sub] += r.worst_case;
            self.out.charged_worst_case += r.worst_case;
            self.out.charged_excess += r.worst_case - r.actual;
            if self.strategy != Strategy::Unconstrained && self.out.spent > self.budget && self.out.overshoot_at.is_none() {
                self.out.overshoot_at = Some(self.now);
            }
            self.note_reclaim("charged", sub, r.worst_case);
            if let Some(t) = &mut self.trace
                && let Some(i) = self.workers[r.worker].open_call.take()
            {
                t.calls[i].settled = self.now;
            }
        }
        if self.strategy == Strategy::Hierarchical {
            self.orphaned[sub] = true;
            let amount = self.ledgers[sub + 1].avail;
            self.ledgers[sub + 1].avail = 0;
            if amount > 0 {
                self.in_flight += amount;
                self.send_back(sub, amount);
                return;
            }
        }
        if self.returning[sub] == 0 {
            self.reclaimed(sub);
        }
    }

    /// Money a revoked ledger sends back to the root; already counted in `in_flight`.
    fn send_back(&mut self, sub: usize, amount: Money) {
        self.returning[sub] += amount;
        self.out.return_messages += 1;
        let l = self.root_one_way();
        self.schedule(l, Event::ReturnAtRoot { sub, amount });
    }

    /// Everything of a revoked sub-agent is back at the root.
    fn reclaimed(&mut self, sub: usize) {
        if let Some(at) = self.crash_at[sub]
            && self.crashed[sub]
        {
            let d = self.now - at;
            self.out.reclaim_time = Some(self.out.reclaim_time.map_or(d, |x| x.max(d)));
        }
        if let Some(ms) = self.sc.replace_ms
            && self.suspected[sub]
        {
            self.schedule(ms * MS, Event::Replace { sub });
        }
    }

    /// Spec 03 R2.3: a new incarnation with the current epoch. Its workers continue the request
    /// streams of the ones they replace, from the request each was on.
    fn replace(&mut self, sub: usize) {
        if !self.suspected[sub] || self.now >= self.end {
            return;
        }
        self.out.replacements += 1;
        self.note_reclaim("replace", sub, 0);
        let epoch = self.epoch[sub];
        let old: Vec<usize> = (0..self.workers.len()).filter(|&w| self.workers[w].sub == sub && self.workers[w].epoch < epoch && self.workers[w].slot == w).collect();
        for w in old {
            let src = &self.workers[w];
            let new = Worker {
                sub,
                rng: src.rng.clone(),
                req: src.req,
                attempted: false,
                false_denied: false,
                early_false_denied: false,
                open_call: None,
                open_wait: None,
                attempt: 0,
                reservation: 0,
                unavailable_seen: false,
                epoch,
                slot: src.slot,
                stopped: false,
            };
            self.workers.push(new);
            #[cfg(test)]
            self.admitted_log.push(Vec::new());
            let i = self.workers.len() - 1;
            self.schedule(0, Event::Issue { worker: i });
        }
        self.crashed[sub] = false;
        self.suspected[sub] = false;
        self.orphaned[sub] = false;
        self.last_heard[sub] = self.now;
        if !self.heartbeat_on[sub] {
            self.heartbeat_on[sub] = true;
            self.schedule(self.sc.heartbeat_ms * MS, Event::Heartbeat { sub });
        }
        self.backing_off[sub] = false;
        self.topup_pending[sub] = false;
        self.maybe_request_topup(sub);
    }

    /// R3.6: applies an outbox entry at the root at most once per id (acknowledged either way).
    fn apply_outbox_entry(&mut self, sub: usize, entry: OutboxEntry) {
        let (first, held) = match entry.kind {
            OutboxKind::Settle { worst_case, actual } => {
                let first = self.applied_ids.insert(entry.id);
                if first {
                    // Spec 03: charged at w on revocation already; only the hold ends.
                    if !self.charged.contains(&entry.id) {
                        self.open_res.remove(&entry.id);
                        self.apply_settlement(ROOT, sub, worst_case, actual);
                    }
                    self.unhold(worst_case);
                }
                (first, worst_case)
            }
            OutboxKind::Release => {
                if let Some(w) = self.orphans.remove(&entry.id) {
                    let l = &mut self.ledgers[ROOT];
                    l.reserved -= w;
                    l.avail += w;
                    self.applied_ids.insert(entry.id);
                    self.unhold(w);
                    (true, w)
                } else {
                    // Never reserved (its request or a denial's reply was lost): remember it.
                    (!self.applied_ids.contains(&entry.id) && self.tombs.insert(entry.id), 0)
                }
            }
        };
        if first && let Some(t) = &mut self.trace {
            let release = entry.kind == OutboxKind::Release;
            t.outbox.push(TraceOutbox { sub, release, queued: entry.queued, applied: self.now, held });
        }
    }
}

fn initial_ledgers(sc: &Scenario, strategy: Strategy, budget: Money) -> Vec<Ledger> {
    let k = sc.sub_agents as Money;
    let mut ledgers = vec![Ledger::default(); sc.sub_agents + 1];
    // Per sub-agent share; the root keeps the rest, so the total is exactly B.
    let share = match strategy {
        Strategy::Unconstrained | Strategy::Optimistic => return ledgers,
        Strategy::Central => 0,
        Strategy::StaticQuota => budget / k,
        Strategy::Hierarchical => (budget - budget * sc.root_reserve_pct as Money / 100) / k,
    };
    for l in &mut ledgers[1..] {
        l.avail = share;
    }
    ledgers[ROOT].avail = budget - share * k;
    ledgers
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_follows_the_workload_formulas() {
        let sc = Scenario::uniform();
        let mut rng = SplitMix64::for_worker(7, 3);
        for _ in 0..1_000 {
            let r = next_request(&sc, 1, &mut rng);
            assert!((1_000..=8_000).contains(&r.input_tokens));
            assert!((100..=2_048).contains(&r.output_tokens));
            assert_eq!(r.worst_case, r.input_tokens as Money * 3 + 2_048 * 15);
            assert_eq!(r.actual, r.input_tokens as Money * 3 + r.output_tokens as Money * 15);
            assert!(r.actual <= r.worst_case);
            assert_eq!(r.duration, (400 + 15 * r.output_tokens) * MS);
        }
    }

    #[test]
    fn reference_is_deterministic_and_sets_b() {
        let sc = Scenario::uniform();
        let a = reference(&sc, 1);
        assert_eq!(a, reference(&sc, 1));
        assert!(a.spent > 0);
        assert_eq!(a.budget, a.spent * 2 / 3);
        assert_eq!(a.spent, a.spent_per_sub.iter().sum::<Money>());
        assert_ne!(a.spent, reference(&sc, 2).spent);
    }

    #[test]
    fn every_strategy_runs_and_hard_strategies_stay_within_b() {
        for sc in [Scenario::uniform(), Scenario::skewed()] {
            let r = reference(&sc, 1);
            for s in Strategy::COMPARED {
                let out = simulate(&sc, s, 1, &r);
                assert!(out.admitted > 0, "{s:?}");
                assert_eq!(out.spent, out.spent_per_sub.iter().sum::<Money>());
                match s {
                    Strategy::Optimistic => assert!(out.root_messages > 0),
                    Strategy::StaticQuota => assert_eq!(out.root_messages, 0),
                    _ => {}
                }
                if s != Strategy::Optimistic {
                    assert!(out.spent <= out.budget, "{s:?} on {}", sc.name);
                    assert_eq!(out.overshoot, 0);
                }
                if s == Strategy::Central {
                    // Demand is about 1.5 · B, so Central should use nearly all of B.
                    assert!(out.spent * 100 >= out.budget * 95, "{} of {}", out.spent, out.budget);
                }
            }
        }
    }

    #[test]
    fn ci95_matches_a_hand_computed_interval() {
        // mean 3, s = sqrt(2.5), se = sqrt(0.5), t(4) = 2.776
        let (mean, half) = mean_ci95(&[1.0, 2.0, 3.0, 4.0, 5.0]);
        assert!((mean - 3.0).abs() < 1e-12);
        assert!((half - 2.776 * 0.5f64.sqrt()).abs() < 1e-9);
        assert!(mean_ci95(&[4.0]).1.is_nan());
    }

    #[test]
    fn metrics_are_consistent_on_a_real_run() {
        let sc = Scenario::skewed();
        let r = reference(&sc, 3);
        for s in Strategy::COMPARED {
            let out = simulate(&sc, s, 3, &r);
            assert!(out.false_denials <= out.denials && out.early_false_denials <= out.false_denials);
            assert!(out.requests_false_denied <= out.requests && out.requests <= out.attempts);
            assert_eq!(out.attempts, out.admitted + out.denials);
            assert!(out.actual_admitted <= out.worst_case_admitted);
            let m: std::collections::HashMap<_, _> = out.metrics().into_iter().collect();
            assert!((0.0..=1.0).contains(&m["utilization"]));
            if s == Strategy::Central {
                // Central's avail is B − committed, so it cannot deny falsely (E1).
                assert_eq!(out.false_denials, 0);
            }
        }
    }
    // The checks must fire on a broken state, not only pass on good runs.
    #[test]
    #[should_panic(expected = "R4.1 violated: committed")]
    fn safety_check_fires_when_committed_exceeds_b() {
        let sc = Scenario::uniform();
        let mut sim = Sim::new(&sc, Strategy::Central, 1, 1_000);
        sim.ledgers[ROOT].spent = 1_001;
        sim.check_safety();
    }

    #[test]
    #[should_panic(expected = "R4.1 violated: ledger 3 avail")]
    fn safety_check_fires_on_negative_avail() {
        let sc = Scenario::uniform();
        let mut sim = Sim::new(&sc, Strategy::StaticQuota, 1, 1_000);
        sim.ledgers[3].avail = -1;
        sim.check_safety();
    }

    #[test]
    #[should_panic(expected = "R4.2 violated")]
    fn conservation_check_fires_when_money_is_lost() {
        let sc = Scenario::uniform();
        let mut sim = Sim::new(&sc, Strategy::Hierarchical, 1, 1_000);
        sim.ledgers[ROOT].avail -= 1;
        sim.check_conservation();
    }

    // ---- B6 --------------------------------------------------------------

    fn two_subs() -> Scenario {
        let mut sc = Scenario::uniform();
        sc.sub_agents = 2;
        sc.workers_per_sub = 1;
        sc
    }

    fn req(worst_case: Money, actual: Money) -> Request {
        Request {
            think: 0,
            input_tokens: 0,
            output_tokens: 0,
            worst_case,
            held: worst_case,
            actual,
            duration: 1_000 * MS,
        }
    }

    /// R1.7
    #[test]
    fn same_scenario_strategy_and_seed_give_identical_results() {
        for sc in [Scenario::uniform(), Scenario::skewed()] {
            let r = reference(&sc, 5);
            for s in Strategy::COMPARED {
                assert_eq!(simulate(&sc, s, 5, &r), simulate(&sc, s, 5, &r), "{s:?}");
            }
        }
    }

    /// R1.9, R1.6: each worker's admitted requests under any strategy are a
    /// prefix of its requests in the reference run, so the n-th request is the
    /// same everywhere and a retry never becomes a new request.
    #[test]
    fn workers_see_the_same_requests_under_every_strategy() {
        let sc = Scenario::skewed();
        let seed = 4;
        let budget = reference(&sc, seed).budget;
        let log = |s: Strategy| {
            let mut sim = Sim::new(&sc, s, seed, budget);
            while sim.step() {}
            sim.admitted_log
        };
        let base = log(Strategy::Unconstrained);
        let mut fewer = false;
        for s in Strategy::COMPARED {
            for (w, (got, all)) in log(s).iter().zip(&base).enumerate() {
                let n = got.len().min(all.len());
                assert_eq!(got[..n], all[..n], "{s:?}, worker {w}");
                fewer |= got.len() < all.len();
            }
        }
        assert!(fewer, "no strategy denied anything; the test would prove nothing");
    }

    /// R4.1, R4.2 over all scenarios of the protocol, 10 seeds each.
    #[test]
    fn hard_strategies_never_violate_safety_or_conservation() {
        let skewed = Scenario::skewed();
        let scenarios = [
            Scenario::uniform(),
            skewed.clone(),
            skewed.clone().with_root_latency(1),
            skewed.clone().with_root_latency(100),
            skewed.with_root_latency(300),
        ];
        for sc in &scenarios {
            for seed in 0..10 {
                let r = reference(sc, seed);
                for s in [Strategy::Central, Strategy::StaticQuota, Strategy::Hierarchical] {
                    // simulate asserts R4.1 after every event and R4.2 at the end.
                    let out = simulate(sc, s, seed, &r);
                    assert_eq!(out.overshoot, 0);
                    assert!(out.spent <= out.budget);
                }
            }
        }
    }

    /// Single worker, single call: exact reserve, settle and refund amounts.
    #[test]
    fn single_call_accounting_is_exact() {
        let mut sc = Scenario::uniform();
        sc.sub_agents = 1;
        sc.workers_per_sub = 1;
        let b = 1_000_000;
        let mut sim = Sim::new(&sc, Strategy::Central, 1, b);
        let r = sim.workers[0].req;
        sim.end = r.think + 1; // only the first request may start
        while sim.out.admitted == 0 {
            assert!(sim.step());
        }
        // Reserved at the root, decided after 0.5 ms local + 20 ms to the root.
        assert_eq!(sim.now, r.think + 20_500);
        assert_eq!(sim.ledgers[ROOT], Ledger { avail: b - r.worst_case, reserved: r.worst_case, spent: 0 });
        while sim.step() {}
        sim.finish();
        assert_eq!(sim.ledgers[ROOT], Ledger { avail: b - r.actual, reserved: 0, spent: r.actual });
        let out = &sim.out;
        assert_eq!((out.admitted, out.spent, out.actual_admitted), (1, r.actual, r.actual));
        assert_eq!(out.peak_slack, r.worst_case - r.actual);
        assert_eq!(out.root_messages, 3); // request, reply, settlement
        assert_eq!(out.admission_latency, 41_000);
        let m: std::collections::HashMap<_, _> = out.metrics().into_iter().collect();
        let slack = (r.worst_case - r.actual) as f64 / r.actual as f64;
        assert!((m["slack_ratio"] - slack).abs() < 1e-12);
        assert!((m["governance_overhead"] - 41_000.0 / r.duration as f64).abs() < 1e-12);
        assert_eq!(m["admission_messages_per_call"], 3.0);
        assert_eq!(m["exhaustion_s"], sim.end as f64 / 1e6); // never exhausted
    }

    /// R5.12: denied Central attempts cost messages that the admission-only count leaves out.
    #[test]
    fn central_denied_attempts_are_counted_separately() {
        let sc = two_subs();
        let mut sim = Sim::new(&sc, Strategy::Central, 1, 50_000);
        sim.workers[0].req = req(60_000, 40_000);
        sim.handle(Event::Decide { worker: 0 }); // denied, not false: 50,000 < 60,000
        assert_eq!((sim.out.root_messages, sim.out.denied_attempt_messages), (2, 2));
        assert_eq!(sim.out.exhaustion, 0);
    }

    /// R5.3, R5.4, R5.9, R5.11 on a hand-built trace.
    #[test]
    fn denial_slack_and_starvation_metrics_on_a_hand_built_trace() {
        let sc = two_subs();
        let mut sim = Sim::new(&sc, Strategy::StaticQuota, 1, 100_000); // 50,000 each
        sim.workers[0].req = req(60_000, 40_000);
        sim.workers[1].req = req(50_000, 30_000);

        sim.now = 1_000_000;
        sim.handle(Event::Decide { worker: 0 }); // denied; free 100,000: false and early
        sim.now = 6_000_000;
        sim.handle(Event::Decide { worker: 0 }); // retry of the same request: denied again
        sim.handle(Event::Decide { worker: 1 }); // admitted
        sim.now = 11_000_000;
        sim.handle(Event::Decide { worker: 0 }); // denied; free 50,000 < 60,000: not false
        let o = &sim.out;
        assert_eq!((o.attempts, o.admitted, o.denials), (4, 1, 3));
        assert_eq!((o.false_denials, o.early_false_denials), (2, 2));
        assert_eq!((o.requests, o.requests_false_denied, o.requests_early_false_denied), (2, 1, 1));
        assert_eq!(o.peak_slack, 20_000);
        assert_eq!(o.root_messages, 0);
        // False starvation of sub-agent 0: from the false denial at 1 s to the
        // denial at 11 s that is not false, which is also the exhaustion time.
        assert_eq!(o.false_starvation_max, vec![10_000_000, 0]);
        assert_eq!(o.exhaustion, 11_000_000);

        // Sub-agent 0 starves from its first denial (1 s) to its next admission (16 s).
        sim.ledgers[1].avail = 60_000;
        sim.now = 16_000_000;
        sim.handle(Event::Decide { worker: 0 });
        assert_eq!(sim.out.starvation_max, vec![15_000_000, 0]);
        assert_eq!(sim.out.peak_slack, 40_000);

        // False but not early: free 8,000 ≥ w = 6,000, but 8,000 < 0.1 · B.
        let mut sim = Sim::new(&sc, Strategy::StaticQuota, 1, 100_000);
        sim.ledgers[1] = Ledger { avail: 5_000, reserved: 0, spent: 45_000 };
        sim.ledgers[2] = Ledger { avail: 3_000, reserved: 0, spent: 47_000 };
        sim.workers[0].req = req(6_000, 6_000);
        sim.handle(Event::Decide { worker: 0 });
        assert_eq!((sim.out.false_denials, sim.out.early_false_denials), (1, 0));
    }

    /// R3.3, R5.6: Hierarchical top-up messages, grant size and in-flight money.
    #[test]
    fn hierarchical_top_up_messages_and_grants() {
        let sc = two_subs();
        // Root keeps 200,000; each sub-agent gets 100,000 < 2 · 54,720.
        let mut sim = Sim::new(&sc, Strategy::Hierarchical, 1, 400_000);
        sim.workers[0].req = req(10_000, 5_000);
        sim.handle(Event::Decide { worker: 0 });
        assert!(sim.topup_pending[0]);
        assert_eq!(sim.out.root_messages, 1);
        sim.handle(Event::TopUpAtRoot { sub: 0 }); // B / (4K) = 50,000
        assert_eq!((sim.ledgers[ROOT].avail, sim.in_flight, sim.out.root_messages), (150_000, 50_000, 2));
        sim.handle(Event::Grant { sub: 0, amount: 50_000, id: 1, resent: false });
        assert_eq!((sim.ledgers[1].avail, sim.in_flight), (140_000, 0));
        assert!(!sim.topup_pending[0], "140,000 ≥ 109,440: no new request");
        sim.check_conservation();
        // A zero grant starts the back-off.
        sim.topup_pending[1] = true;
        sim.handle(Event::Grant { sub: 1, amount: 0, id: 2, resent: false });
        assert!(sim.backing_off[1] && !sim.topup_pending[1]);
    }

    /// R3.4, R5.6: Optimistic sync messages and the admission rule.
    #[test]
    fn optimistic_sync_and_admission() {
        let sc = two_subs();
        let mut sim = Sim::new(&sc, Strategy::Optimistic, 1, 100_000);
        sim.ledgers[1].reserved = 7_000;
        sim.ledgers[2].spent = 9_000;
        sim.handle(Event::SyncTick);
        assert_eq!(sim.out.root_messages, 2);
        sim.handle(Event::SyncAtRoot { sub: 0, committed: 7_000 });
        sim.handle(Event::SyncAtRoot { sub: 1, committed: 9_000 });
        assert_eq!((sim.reported.clone(), sim.out.root_messages), (vec![7_000, 9_000], 4));
        sim.handle(Event::SyncReply { sub: 1, others: 7_000 });
        assert_eq!(sim.known_others[1], 7_000);
        assert!(sim.admits(2, 1, 84_000)); // 7,000 + 9,000 + 84,000 = B
        assert!(!sim.admits(2, 1, 84_001));
    }

    /// R5.10, R5.15, R5.16 by hand.
    #[test]
    fn fairness_shortfall_by_hand() {
        let sc = two_subs(); // max worst case 54,720
        let r = Reference { spent: 0, spent_per_sub: vec![80_000, 20_000], budget: 100_000 };
        // Entitled min(80,000, 50,000) and 20,000; got 40,000 and 20,000:
        // shortfall 10,000 < one worst case, but > 10% of 50,000.
        let f = fairness(&sc, &r, &[40_000, 20_000]);
        assert_eq!((f.shortfall, f.unfair, f.unfair_relative), (10_000, 0, 1));
        // Jain over r = (0.8, 1.0): 1.8² / (2 · 1.64)
        assert!((f.jain_index - 3.24 / 3.28).abs() < 1e-12);
        let r = Reference { spent: 0, spent_per_sub: vec![200_000, 200_000], budget: 200_000 };
        // Entitled 100,000 each; sub-agent 0 got nothing.
        let f = fairness(&sc, &r, &[0, 100_000]);
        assert_eq!((f.shortfall, f.unfair, f.unfair_relative), (100_000, 1, 1));
        assert!((f.jain_index - 0.5).abs() < 1e-12);
    }

    /// The timeline has one sample every 10 s from 0 to 900 s; spend never falls,
    /// committed never exceeds B for a hard strategy, and entitlements match R5.10.
    #[test]
    fn timeline_and_entitlements() {
        let sc = Scenario::skewed();
        let r = reference(&sc, 2);
        for s in Strategy::COMPARED {
            let out = simulate(&sc, s, 2, &r);
            assert_eq!(out.timeline.len(), 91, "{s:?}");
            assert_eq!(out.timeline[0], (0, 0));
            assert!(out.timeline.windows(2).all(|w| w[0].0 <= w[1].0), "{s:?}: spend fell");
            assert!(out.timeline.iter().all(|(spent, committed)| spent <= committed));
            assert!(out.timeline.last().is_some_and(|(spent, _)| *spent <= out.spent));
            if s != Strategy::Optimistic {
                assert!(out.timeline.iter().all(|(_, committed)| *committed <= out.budget), "{s:?}");
            }
            let guaranteed = r.budget / sc.sub_agents as Money;
            assert_eq!(out.entitlement_per_sub, r.spent_per_sub.iter().map(|d| (*d).min(guaranteed)).collect::<Vec<_>>());
        }
    }

    /// Tracing changes nothing, and the trace adds up to the run's totals.
    #[test]
    fn trace_matches_the_run() {
        for sc in [Scenario::uniform(), Scenario::skewed()] {
            let r = reference(&sc, 1);
            for s in Strategy::COMPARED {
                let (out, t) = simulate_traced(&sc, s, 1, &r);
                assert_eq!(out, simulate(&sc, s, 1, &r), "{s:?}");
                assert_eq!(t.calls.len() as u64, out.admitted, "{s:?}");
                assert_eq!(t.calls.iter().map(|c| c.actual).sum::<Money>(), out.spent, "{s:?}");
                assert!(t.calls.iter().all(|c| c.admitted < c.settled && c.actual <= c.worst_case), "{s:?}");
                assert!(t.calls.windows(2).all(|p| p[0].admitted <= p[1].admitted), "{s:?}");
                assert_eq!(t.waits.iter().map(|w| u64::from(w.denials)).sum::<u64>(), out.denials, "{s:?}");
                assert_eq!(t.waits.iter().map(|w| u64::from(w.false_denials)).sum::<u64>(), out.false_denials);
                // A wait can start just after the run's end: a request issued before it is decided one trip later.
                assert!(t.waits.iter().all(|w| w.start <= w.end), "{s:?}");
                assert_eq!(t.initial_avail.iter().sum::<Money>(), if s == Strategy::Optimistic { 0 } else { out.budget });
                // Hierarchical starts sub-agents at half their share, so it always tops up.
                assert_eq!(!t.grants.is_empty(), s == Strategy::Hierarchical, "{s:?}");
            }
        }
    }

    // ---- spec 02, B2 -------------------------------------------------------

    #[test]
    fn link_up_on_the_edges_of_a_partition() {
        let s = 1_000_000;
        let sc = Scenario::skewed().with_partition(Partition::new([1, 3], 120 * s, Some(420 * s)));
        assert!(sc.link_up(0, 120 * s - 1), "before the start");
        assert!(!sc.link_up(0, 120 * s), "start is inclusive");
        assert!(!sc.link_up(2, 300 * s), "rank 3 is cut");
        assert!(sc.link_up(1, 300 * s), "rank 2 is not cut");
        assert!(!sc.link_up(0, 420 * s - 1), "just before the end");
        assert!(sc.link_up(0, 420 * s), "end is exclusive");
    }

    #[test]
    fn partition_to_the_end_and_full_outage() {
        let s = 1_000_000;
        let open = Scenario::skewed().with_partition(Partition::new([2], 100 * s, None));
        assert!(!open.link_up(1, 899 * s) && !open.link_up(1, Micros::MAX), "no end: cut until the run ends");
        assert!(open.link_up(0, 500 * s));
        let full = Scenario::skewed().with_partition(Partition::full_outage(10, 120 * s, Some(240 * s)));
        assert!((0..10).all(|sub| !full.link_up(sub, 200 * s)), "every sub-agent is cut");
        assert!((0..10).all(|sub| full.link_up(sub, 240 * s)));
        let two = Scenario::skewed()
            .with_partition(Partition::new([1], 10 * s, Some(20 * s)))
            .with_partition(Partition::new([1], 30 * s, Some(40 * s)));
        assert!(!two.link_up(0, 15 * s) && two.link_up(0, 25 * s) && !two.link_up(0, 35 * s));
        assert!(Scenario::skewed().partitions.is_empty(), "spec 01 scenarios have no partition");
        assert!((0..10).all(|sub| Scenario::uniform().link_up(sub, 0)));
    }

    // ---- spec 02, B3 -------------------------------------------------------

    fn cut(ranks: &[usize], from_s: u64, to_s: u64) -> Partition {
        Partition::new(ranks.iter().copied(), from_s * 1_000_000, Some(to_s * 1_000_000))
    }

    /// StaticQuota sends nothing to the root, so a partition changes nothing (design E2).
    #[test]
    fn static_quota_is_unaffected_by_a_partition() {
        for seed in 1..=3 {
            let sc = Scenario::skewed();
            let r = reference(&sc, seed);
            let cut_sc = sc.clone().with_partition(cut(&[1, 2, 3], 120, 420));
            let plain = simulate(&cut_sc.without_partitions(), Strategy::StaticQuota, seed, &r);
            assert_eq!(simulate(&cut_sc, Strategy::StaticQuota, seed, &r), plain);
        }
    }

    /// Optimistic reports every 1 s and the report arrives 20 ms later: a report is lost exactly
    /// when it is sent at 120 s ... 419 s, 300 per cut sub-agent, and no reply is sent for it.
    #[test]
    fn optimistic_reports_are_lost_exactly_in_the_window() {
        let sc = Scenario::skewed().with_partition(cut(&[1, 2], 120, 420));
        let out = simulate(&sc, Strategy::Optimistic, 1, &reference(&sc, 1));
        assert_eq!(out.lost[MsgKind::SyncReport as usize], 600);
        assert_eq!(out.lost_messages(), 600, "{:?}", out.lost);
        let base = simulate(&Scenario::skewed(), Strategy::Optimistic, 1, &reference(&sc, 1));
        // Each lost report also means one reply that is never sent.
        assert_eq!(base.root_messages - out.root_messages, 2 * 600);
    }

    /// Central: every message of a cut-off sub-agent that arrives in the window is lost, each lost
    /// request or reply starts exactly one timer, and no call of that sub-agent is admitted in it.
    #[test]
    fn central_loses_requests_replies_and_settlements_in_the_window() {
        let sc = Scenario::skewed().with_partition(cut(&[1], 120, 420));
        let r = reference(&sc, 1);
        let (out, t) = simulate_traced(&sc, Strategy::Central, 1, &r);
        let lost = |k: MsgKind| out.lost[k as usize];
        assert!(lost(MsgKind::AdmissionRequest) > 0);
        assert_eq!(out.admission_timeouts, lost(MsgKind::AdmissionRequest) + lost(MsgKind::AdmissionReply));
        let (from, to): (Micros, Micros) = (120 * 1_000_000, 420 * 1_000_000);
        let sub0 = |w: usize| w < sc.workers_per_sub;
        assert!(!t.calls.iter().any(|c| sub0(c.worker) && (from..to).contains(&c.admitted)), "admitted while cut off");
        // A settlement is lost if it arrives at the root inside the window (trace: arrival time).
        // Re-sends from the outbox are counted under OutboxBatch, so this counts first sends only.
        let in_window = t.calls.iter().filter(|c| sub0(c.worker) && (from..to).contains(&c.settled)).count() as u64;
        assert_eq!(lost(MsgKind::Settlement), in_window);
        assert_eq!(lost(MsgKind::TopUpRequest) + lost(MsgKind::Grant) + lost(MsgKind::SyncReport), 0);
    }

    /// Hierarchical: each lost top-up request or grant starts one timer; conservation (asserted at
    /// the end of every run) holds with the lost grants still in flight.
    #[test]
    fn hierarchical_lost_top_ups_start_timers() {
        let sc = Scenario::skewed().with_partition(cut(&[1, 2, 3], 120, 420));
        let out = simulate(&sc, Strategy::Hierarchical, 1, &reference(&sc, 1));
        assert!(out.lost[MsgKind::TopUpRequest as usize] > 0);
        assert_eq!(out.topup_timeouts, out.lost[MsgKind::TopUpRequest as usize] + out.lost[MsgKind::Grant as usize]);
        assert_eq!(out.admission_timeouts, 0);
    }

    // ---- spec 02, B4 -------------------------------------------------------

    /// Central under a partition that heals: cut-off workers count unavailability denials and
    /// resume after heal; every settlement and release drains; every call is charged once.
    #[test]
    fn central_recovers_after_heal_and_charges_every_call_once() {
        let sc = Scenario::skewed().with_partition(cut(&[1, 2, 3], 120, 420));
        for seed in 1..=3 {
            let r = reference(&sc, seed);
            let (out, t) = simulate_traced(&sc, Strategy::Central, seed, &r);
            assert!(out.unavailable > 0);
            assert_eq!(out.unavailable, out.admission_timeouts);
            assert_eq!(out.attempts, out.admitted + out.denials + out.unavailable);
            assert_eq!((out.held_at_end, out.outbox_left), (0, 0), "seed {seed}: not drained");
            assert_eq!(t.calls.iter().map(|c| c.actual).sum::<Money>(), out.spent, "a call charged twice or not at all");
            let after = 420 * 1_000_000;
            assert!(t.calls.iter().any(|c| c.worker < 15 && c.admitted >= after), "cut-off workers did not resume");
        }
    }

    /// A partition to the end of the run: the run still ends, and what is held is reported.
    #[test]
    fn central_partition_to_the_end_leaves_held_money_and_ends() {
        let sc = Scenario::skewed().with_partition(Partition::new([1], 120 * 1_000_000, None));
        let out = simulate(&sc, Strategy::Central, 1, &reference(&sc, 1));
        assert!(out.outbox_left > 0 && out.held_at_end > 0);
    }

    fn central_sim(sc: &Scenario) -> Sim<'_> {
        Sim::new(sc, Strategy::Central, 1, 1_000_000)
    }

    /// R3.6: a settlement re-sent after a lost acknowledgement is applied once.
    #[test]
    fn outbox_settlement_is_applied_once() {
        let sc = Scenario::uniform();
        let mut sim = central_sim(&sc);
        sim.ledgers[ROOT].avail -= 40_000;
        sim.ledgers[ROOT].reserved += 40_000;
        let entry = OutboxEntry { id: 7, kind: OutboxKind::Settle { worst_case: 40_000, actual: 25_000 }, queued: 0 };
        sim.outbox[0].push(entry);
        sim.handle(Event::OutboxAtRoot { sub: 0, sent: 0 });
        sim.handle(Event::OutboxAtRoot { sub: 0, sent: 1_000 }); // the re-send after a lost ack
        assert_eq!(sim.ledgers[ROOT], Ledger { avail: 1_000_000 - 25_000, reserved: 0, spent: 25_000 });
        assert_eq!((sim.out.spent, sim.out.acks_sent), (25_000, 2));
        // An entry queued after a message was sent is not removed by that message's ack.
        let later = OutboxEntry { id: 8, kind: OutboxKind::Release, queued: 2_000 };
        sim.outbox[0].push(later);
        sim.handle(Event::OutboxAck { sub: 0, sent: 1_000 });
        assert_eq!(sim.outbox[0], vec![later]);
        sim.check_conservation();
    }

    /// R3.1: a release frees an orphaned reservation once; a release for an id the root never
    /// reserved leaves a tombstone, and a later request with that id is denied.
    #[test]
    fn release_frees_an_orphan_and_tombstones_an_unknown_id() {
        let sc = Scenario::uniform();
        let mut sim = central_sim(&sc);
        sim.ledgers[ROOT].avail -= 30_000;
        sim.ledgers[ROOT].reserved += 30_000;
        sim.orphans.insert(3, 30_000);
        let release = |id| OutboxEntry { id, kind: OutboxKind::Release, queued: 0 };
        sim.apply_outbox_entry(0, release(3));
        sim.apply_outbox_entry(0, release(3));
        assert_eq!(sim.ledgers[ROOT], Ledger { avail: 1_000_000, reserved: 0, spent: 0 });
        assert!(!sim.tombs.contains(&3), "an applied release is not a tombstone");
        sim.apply_outbox_entry(0, release(9));
        assert!(sim.tombs.contains(&9));
        sim.workers[0].attempt = 9;
        sim.handle(Event::Decide { worker: 0 });
        assert_eq!((sim.out.admitted, sim.out.denials), (0, 1), "a tombstoned id must be denied");
        assert_eq!(sim.ledgers[ROOT].reserved, 0);
    }

    // ---- spec 02, B5 -------------------------------------------------------

    /// Hierarchical under a partition that heals: cut-off sub-agents keep spending their own
    /// balance, failed top-ups back off, and every lost grant is delivered and acknowledged.
    #[test]
    fn hierarchical_keeps_spending_locally_and_drains_after_heal() {
        let sc = Scenario::skewed().with_partition(cut(&[1, 2, 3], 120, 420));
        for seed in 1..=3 {
            let (out, t) = simulate_traced(&sc, Strategy::Hierarchical, seed, &reference(&sc, seed));
            assert!(out.topup_timeouts > 0, "seed {seed}");
            let (from, to): (Micros, Micros) = (120 * 1_000_000, 420 * 1_000_000);
            assert!(t.calls.iter().any(|c| c.worker < 15 && (from..to).contains(&c.admitted)), "seed {seed}: no local admissions");
            assert_eq!((out.in_flight_at_end, out.unavailable), (0, 0), "seed {seed}");
            assert_eq!(t.calls.iter().map(|c| c.actual).sum::<Money>(), out.spent, "seed {seed}");
        }
    }

    /// R3.3: a lost grant is re-sent until acknowledged and applied once.
    #[test]
    fn lost_grant_is_resent_and_applied_once() {
        let s = 1_000_000;
        let sc = Scenario::uniform().with_partition(cut(&[1], 10, 20));
        let mut sim = Sim::new(&sc, Strategy::Hierarchical, 1, 1_000_000);
        let (avail0, root0) = (sim.ledgers[1].avail, sim.ledgers[ROOT].avail);
        sim.ledgers[ROOT].avail -= 50_000;
        sim.in_flight += 50_000;
        sim.topup_pending[0] = true;
        sim.out.root_messages = 2; // the request and the grant, counted when sent
        sim.now = 15 * s; // inside the partition: the first send is lost
        sim.handle(Event::Grant { sub: 0, amount: 50_000, id: 77, resent: false });
        assert_eq!((sim.ledgers[1].avail, sim.in_flight), (avail0, 50_000));
        assert!(sim.unacked_grants.contains_key(&77));
        sim.check_conservation();
        sim.now = 25 * s; // healed
        sim.handle(Event::GrantResend { sub: 0, id: 77 });
        assert_eq!(sim.out.grants_resent, 1);
        let grant = Event::Grant { sub: 0, amount: 50_000, id: 77, resent: true };
        sim.handle(grant);
        sim.handle(grant); // a second re-send arrives too
        assert_eq!((sim.ledgers[1].avail, sim.in_flight, sim.out.acks_sent), (avail0 + 50_000, 0, 2));
        sim.handle(Event::GrantAck { sub: 0, id: 77 });
        assert!(sim.unacked_grants.is_empty());
        sim.handle(Event::GrantResend { sub: 0, id: 77 }); // acknowledged: no more re-sends
        assert_eq!(sim.out.grants_resent, 1);
        assert_eq!(sim.ledgers[ROOT].avail, root0 - 50_000);
        sim.check_conservation();
    }

    /// R3.3: a top-up that times out fails and backs off; a second timer does not back off twice.
    #[test]
    fn topup_timeout_backs_off_once() {
        let sc = Scenario::uniform();
        let mut sim = Sim::new(&sc, Strategy::Hierarchical, 1, 1_000_000);
        sim.topup_pending[0] = true;
        sim.handle(Event::TopUpTimeout { sub: 0 });
        assert!(!sim.topup_pending[0] && sim.backing_off[0]);
        let queued = sim.queue.len();
        sim.handle(Event::TopUpTimeout { sub: 0 });
        assert_eq!((sim.queue.len(), sim.out.topup_timeouts), (queued, 2));
    }

    /// R3.4: while cut off, the root keeps a sub-agent's last report and sends no reply.
    #[test]
    fn optimistic_root_keeps_the_last_report_while_cut() {
        let s = 1_000_000;
        let sc = Scenario::uniform().with_partition(cut(&[1], 10, 20));
        let mut sim = Sim::new(&sc, Strategy::Optimistic, 1, 1_000_000);
        sim.reported[0] = 5_000;
        sim.out.root_messages = 2; // the report and the reply, counted when sent
        sim.now = 15 * s;
        let queued = sim.queue.len();
        sim.handle(Event::SyncAtRoot { sub: 0, committed: 9_000 });
        assert_eq!((sim.reported[0], sim.queue.len()), (5_000, queued));
        sim.known_others[0] = 1_234;
        sim.handle(Event::SyncReply { sub: 0, others: 4_321 });
        assert_eq!(sim.known_others[0], 1_234);
    }

    /// Design E2 over every partition shape of the protocol: StaticQuota never notices.
    #[test]
    fn static_quota_is_unaffected_by_any_partition() {
        let s = 1_000_000;
        let shapes = [
            cut(&[8, 9, 10], 120, 420),
            Partition::full_outage(10, 120 * s, Some(240 * s)),
            Partition::new([1, 2, 3, 4, 5], 120 * s, None),
            cut(&[1], 450, 750),
        ];
        for base in [Scenario::skewed(), Scenario::uniform()] {
            let r = reference(&base, 2);
            for p in &shapes {
                let sc = base.clone().with_partition(p.clone());
                let plain = simulate(&sc.without_partitions(), Strategy::StaticQuota, 2, &r);
                assert_eq!(simulate(&sc, Strategy::StaticQuota, 2, &r), plain, "{p:?}");
            }
        }
    }

    // ---- spec 02, B6 -------------------------------------------------------

    /// R4: over every case of spec 02's protocol, 10 seeds, the hard strategies keep
    /// committed ≤ B and avail ≥ 0, and conserve money, after every event (asserted inside the
    /// run); never overshoot; and clear everything the partition held within 60 s of a heal.
    #[test]
    fn hard_strategies_stay_safe_and_drain_in_every_partition_case() {
        for case in partition_protocol() {
            for seed in 1..=10 {
                let r = reference(&case.sc, seed);
                for s in [Strategy::Central, Strategy::StaticQuota, Strategy::Hierarchical] {
                    let out = simulate(&case.sc, s, seed, &r);
                    let what = format!("{} / {}, {s:?}, seed {seed}", case.group, case.label);
                    assert_eq!((out.overshoot, out.overshoot_at), (0, None), "{what}");
                    assert_eq!(out.undrained_after_heal, 0, "{what}");
                    if case.sc.partitions.iter().all(|p| p.end.is_some()) {
                        assert_eq!((out.held_at_end, out.outbox_left, out.in_flight_at_end), (0, 0, 0), "{what}");
                    }
                }
            }
        }
    }

    // ---- spec 02, B7 -------------------------------------------------------

    /// R5.2–R5.5 on a hand-built Central trace: sub-agent 0 (rank 1) is cut off from 10 to 20 s.
    #[test]
    fn window_metrics_on_a_hand_built_central_trace() {
        let s = 1_000_000;
        let sc = two_subs().with_partition(cut(&[1], 10, 20));
        let mut sim = central_sim(&sc);
        sim.workers[0].req = req(30_000, 10_000);
        sim.workers[1].req = req(30_000, 10_000);
        // 9.99 s: the request arrives before the cut, its reply is lost: the root holds 30,000.
        sim.now = 9_990_000;
        sim.workers[0].attempt = 1;
        sim.handle(Event::Decide { worker: 0 });
        sim.handle(Event::AdmissionTimeout { worker: 0, id: 1 });
        // 12 s: the same request's retry is lost; the root side is admitted inside the window.
        sim.now = 12 * s;
        sim.workers[0].attempt = 2;
        sim.handle(Event::Decide { worker: 0 });
        sim.handle(Event::AdmissionTimeout { worker: 0, id: 2 });
        sim.handle(Event::Decide { worker: 1 });
        // 21 s: after heal the cut-off side is admitted again; 25 s: the release frees the orphan.
        sim.now = 21 * s;
        sim.workers[0].attempt = 3;
        sim.handle(Event::Decide { worker: 0 });
        sim.now = 25 * s;
        sim.apply_outbox_entry(0, OutboxEntry { id: 1, kind: OutboxKind::Release, queued: 0 });
        sim.finish();
        let o = &sim.out;
        assert_eq!((o.attempts, o.admitted, o.denials, o.unavailable), (4, 2, 0, 2));
        assert_eq!((o.side_attempts, o.side_requests), ([3, 1], [1, 1]));
        assert_eq!((o.side_unavailable, o.side_requests_unavailable), ([2, 0], [1, 0]));
        assert_eq!((o.window_admitted, o.window_spent), ([0, 1], [0, 10_000]));
        assert_eq!((o.avail_at_start, o.peak_held), ([0, 0], 30_000));
        assert_eq!((o.held_drain, o.recovery), (Some(5 * s), Some(s)));
    }

    /// R5.3–R5.5, Hierarchical and Optimistic: balance at the start, a lost grant, recovery.
    #[test]
    fn window_metrics_on_hand_built_hierarchical_and_optimistic_traces() {
        let s = 1_000_000;
        let sc = two_subs().with_partition(cut(&[1], 10, 20));
        let mut sim = Sim::new(&sc, Strategy::Hierarchical, 1, 1_000_000);
        let own = sim.ledgers[1].avail;
        sim.record_avail_at_start(9 * s);
        assert_eq!(sim.out.avail_at_start, [0, 0], "before the start");
        sim.record_avail_at_start(10 * s);
        sim.ledgers[1].avail -= 1;
        sim.record_avail_at_start(11 * s);
        sim.ledgers[1].avail += 1;
        assert_eq!(sim.out.avail_at_start, [own, own], "recorded once, at the start");
        sim.ledgers[ROOT].avail -= 50_000;
        sim.in_flight += 50_000;
        sim.topup_pending[0] = true;
        sim.out.root_messages = 2;
        sim.now = 15 * s;
        sim.handle(Event::Grant { sub: 0, amount: 50_000, id: 77, resent: false });
        assert_eq!((sim.held, sim.out.peak_held), (50_000, 50_000));
        sim.now = 21 * s;
        sim.handle(Event::Grant { sub: 0, amount: 50_000, id: 77, resent: true });
        sim.finish();
        assert_eq!((sim.out.held_drain, sim.out.recovery), (Some(s), Some(s)));

        let mut sim = Sim::new(&sc, Strategy::Optimistic, 1, 1_000_000);
        sim.now = 21 * s;
        sim.handle(Event::SyncReply { sub: 1, others: 0 }); // root side: not a recovery
        sim.now = 22 * s;
        sim.handle(Event::SyncReply { sub: 0, others: 0 });
        assert_eq!(sim.out.recovery, Some(2 * s));
    }

    /// R5 on real runs of the base case and its paired run without a partition.
    #[test]
    fn window_metrics_on_the_base_case() {
        let case = &partition_protocol()[0];
        let paired = case.sc.without_partitions();
        assert!(paired.partitions.is_empty() && paired.window == case.sc.window);
        for seed in 1..=3 {
            let r = reference(&case.sc, seed);
            for st in [Strategy::Central, Strategy::Hierarchical, Strategy::Optimistic] {
                let (out, base) = (simulate(&case.sc, st, seed, &r), simulate(&paired, st, seed, &r));
                let what = format!("{st:?}, seed {seed}");
                for o in [&out, &base] {
                    assert_eq!(o.attempts, o.admitted + o.denials + o.unavailable, "{what}");
                    assert_eq!(o.side_attempts.iter().sum::<u64>(), o.attempts, "{what}");
                    assert_eq!(o.side_requests.iter().sum::<u64>(), o.requests, "{what}");
                    assert_eq!(o.side_unavailable.iter().sum::<u64>(), o.unavailable, "{what}");
                }
                assert!(base.window_admitted[0] > 0 && base.window_spent[0] > 0, "{what}");
                // The paired run's "recovery" is its baseline: the same event after the same time.
                assert_eq!((base.unavailable, base.peak_held), (0, 0), "{what}");
                assert!(out.recovery.is_some(), "{what}");
                assert!(out.held_drain.is_some_and(|d| d <= DRAIN_CHECK_AFTER), "{what}");
                if st == Strategy::Central {
                    assert_eq!(out.window_admitted[0], 0, "{what}");
                    assert!(out.side_unavailable[0] > 0 && out.side_unavailable[1] == 0, "{what}");
                    assert!(out.peak_held > 0, "{what}");
                }
            }
        }
    }

    // ---- spec 03, B2–B7 ---------------------------------------------------

    fn reclaim_two_subs(strategy_has_epochs: bool) -> Scenario {
        let mut sc = two_subs().with_crash(Crash { ranks: vec![1], at: 10_000_000 }).with_reclaim(30_000);
        sc.epochs = strategy_has_epochs;
        sc
    }

    /// R2, R3.2, R3.5, R5.1, R5.2 by hand: a Hierarchical sub-agent crashes holding money and an
    /// open call; it is suspected, revoked, the call is charged at w and the balance comes back.
    #[test]
    fn hierarchical_crash_revocation_by_hand() {
        let s = 1_000_000;
        let sc = reclaim_two_subs(true);
        let mut sim = Sim::new(&sc, Strategy::Hierarchical, 1, 1_000_000);
        let avail0 = sim.ledgers[1].avail;
        sim.ledgers[1].avail -= 40_000;
        sim.ledgers[1].reserved += 40_000;
        sim.open_res.insert(5, OpenRes { sub: 0, ledger: 1, worker: 0, worst_case: 40_000, actual: 25_000, epoch: 0 });
        sim.now = 10 * s;
        sim.handle(Event::Crash { sub: 0 });
        assert!(sim.workers[0].stopped && sim.crashed[0]);
        assert_eq!(sim.stranded(), avail0);
        sim.now = 40 * s;
        sim.suspect(0);
        assert_eq!((sim.out.suspicions, sim.out.false_suspicions, sim.out.detect_time), (1, 0, Some(30 * s)));
        sim.now = 40 * s + 20_000;
        sim.handle(Event::RevokeAtLedger { sub: 0, epoch: 1 });
        assert_eq!((sim.epoch[0], sim.ledgers[1].avail, sim.ledgers[1].reserved, sim.ledgers[1].spent), (1, 0, 0, 40_000));
        assert_eq!((sim.out.charged_worst_case, sim.out.charged_excess), (40_000, 15_000));
        assert_eq!(sim.returning[0], avail0 - 40_000);
        sim.check_conservation();
        let root0 = sim.ledgers[ROOT].avail;
        sim.now = 40 * s + 40_000;
        sim.handle(Event::ReturnAtRoot { sub: 0, amount: avail0 - 40_000 });
        assert_eq!(sim.ledgers[ROOT].avail, root0 + avail0 - 40_000);
        assert_eq!((sim.stranded(), sim.out.reclaim_time), (0, Some(30 * s + 40_000)));
        sim.check_conservation();
        // A late settlement of the charged call changes nothing; a repeated revocation neither.
        sim.handle(Event::Settle { ledger: 1, sub: 0, id: 5, worst_case: 40_000, actual: 25_000 });
        sim.handle(Event::RevokeAtLedger { sub: 0, epoch: 1 });
        assert_eq!((sim.ledgers[1].spent, sim.out.spent, sim.epoch[0]), (40_000, 40_000, 1));
        sim.check_conservation();
    }

    /// R3.2, R3.7: a request of a revoked incarnation is denied with epochs and stops the
    /// worker; without epochs it is admitted and counted.
    #[test]
    fn stale_requests_with_and_without_epochs() {
        for epochs in [true, false] {
            let sc = reclaim_two_subs(epochs);
            let mut sim = Sim::new(&sc, Strategy::Central, 1, 1_000_000);
            sim.workers[0].req = req(30_000, 10_000);
            sim.epoch[0] = 1;
            sim.workers[0].attempt = 9;
            sim.handle(Event::Decide { worker: 0 });
            if epochs {
                assert_eq!((sim.out.stale_denials, sim.out.admitted, sim.out.attempts), (1, 0, 0));
                assert!(sim.workers[0].stopped);
            } else {
                assert_eq!((sim.out.stale_admissions, sim.out.admitted), (1, 1));
                assert!(sim.open_res.contains_key(&9));
            }
        }
    }

    /// Task A3's rule: a grant that reaches a revoked, unreplaced ledger is sent back.
    #[test]
    fn grant_to_a_revoked_ledger_is_sent_back() {
        let sc = reclaim_two_subs(true);
        let mut sim = Sim::new(&sc, Strategy::Hierarchical, 1, 1_000_000);
        sim.ledgers[ROOT].avail -= 50_000;
        sim.in_flight += 50_000;
        sim.topup_pending[0] = true;
        sim.orphaned[0] = true;
        let own = sim.ledgers[1].avail;
        sim.handle(Event::Grant { sub: 0, amount: 50_000, id: 3, resent: false });
        assert_eq!((sim.ledgers[1].avail, sim.returning[0], sim.in_flight), (own, 50_000, 50_000));
        sim.check_conservation();
        sim.handle(Event::ReturnAtRoot { sub: 0, amount: 50_000 });
        assert_eq!((sim.returning[0], sim.in_flight), (0, 0));
        sim.check_conservation();
    }

    /// R3.1, E6: with heartbeats, no sub-agent is suspected without a crash or a partition.
    #[test]
    fn no_suspicion_without_a_failure() {
        for detect in [10_000, 30_000] {
            let sc = Scenario::skewed().with_reclaim(detect);
            for st in [Strategy::Central, Strategy::Hierarchical] {
                let out = simulate(&sc, st, 1, &reference(&sc, 1));
                assert_eq!(out.suspicions, 0, "{st:?}, detect {detect}");
                assert!(out.heartbeats > 0);
            }
        }
    }

    /// R1.2: a crash and reclaim leave nothing behind for specs 01 and 02 to change; a scenario
    /// without them is spec 01's run (compared field by field).
    #[test]
    fn no_crash_and_no_reclaim_is_spec_01() {
        let sc = Scenario::skewed();
        let r = reference(&sc, 2);
        for st in Strategy::COMPARED {
            let a = simulate(&sc, st, 2, &r);
            let b = simulate(&Scenario::skewed().with_crash(Crash { ranks: vec![1], at: 120_000_000 }).without_crashes(), st, 2, &r);
            assert_eq!(a, b, "{st:?}");
        }
    }

    /// R4: every case of spec 03's protocol, 5 seeds: the hard strategies stay safe and
    /// conserve money after every event (asserted inside the run); with epochs no stale call is
    /// admitted; every crashed sub-agent's money is back within 60 s of the crash plus the
    /// detection timeout.
    #[test]
    fn hard_strategies_stay_safe_in_every_crash_case() {
        for case in crash_protocol() {
            for seed in 1..=5 {
                let r = reference(&case.sc, seed);
                for st in [Strategy::Central, Strategy::StaticQuota, Strategy::Hierarchical] {
                    let out = simulate(&case.sc, st, seed, &r);
                    let what = format!("{} / {}, {st:?}, seed {seed}", case.group, case.label);
                    assert_eq!(out.overshoot, 0, "{what}");
                    if case.sc.epochs {
                        assert_eq!(out.stale_admissions, 0, "{what}");
                    }
                    let crashes_before_end = case.sc.crashes.iter().any(|c| c.at + case.sc.detect_ms * MS < case.sc.duration_ms * MS);
                    if case.sc.reclaim && st != Strategy::StaticQuota && crashes_before_end {
                        let limit = case.sc.detect_ms * MS + DRAIN_CHECK_AFTER;
                        assert!(out.reclaim_time.is_some_and(|t| t <= limit), "{what}: reclaim {:?}", out.reclaim_time);
                    }
                }
            }
        }
    }

    #[test]
    fn crash_protocol_matches_the_design() {
        let cases = crash_protocol();
        assert_eq!(cases.len(), 22);
        assert!(cases.iter().all(|c| !c.label.contains(',')));
        let fs = cases.iter().filter(|c| c.group == "false suspicion").collect::<Vec<_>>();
        assert!(fs.iter().all(|c| c.sc.crashes.is_empty() && c.sc.partitions.len() == 1 && c.sc.reclaim));
    }

    // ---- spec 02, B8 -------------------------------------------------------

    /// R5.1, R5.6, R5.7 by hand.
    #[test]
    fn paired_metrics_by_hand() {
        let sc = two_subs().with_partition(cut(&[1], 10, 20));
        let r = reference(&sc, 1);
        let mut base = simulate(&sc.without_partitions(), Strategy::Optimistic, 1, &r);
        let mut run = base.clone();
        (base.window_admitted, base.window_spent, base.overshoot, base.fairness_shortfall) = ([4, 9], [80_000, 1], 10_000, 5_000);
        (run.window_admitted, run.window_spent, run.overshoot, run.fairness_shortfall) = ([1, 9], [20_000, 1], 10_000 + run.max_worst_case, 2_000);
        let m: BTreeMap<_, _> = paired_metrics(&run, &base).into_iter().collect();
        assert_eq!((m["liveness_admitted_cut"], m["liveness_spend_cut"]), (0.25, 0.25));
        assert_eq!((m["overshoot_partition_max_calls"], m["fairness_shortfall_change_usd"]), (1.0, -0.003));
        assert_eq!(m["utilization_change"], 0.0);
        base.window_admitted[0] = 0;
        assert!(paired_metrics(&run, &base)[0].1.is_nan(), "no baseline: undefined, not 0");
    }

    /// R6.5: the trace holds every lost message and every applied outbox entry once.
    #[test]
    fn trace_records_lost_messages_and_outbox_entries() {
        let sc = partition_protocol()[0].sc.clone();
        for (st, seed) in [Strategy::Central, Strategy::Hierarchical, Strategy::Optimistic].into_iter().flat_map(|st| (1..=5).map(move |s| (st, s))) {
            let (out, t) = simulate_traced(&sc, st, seed, &reference(&sc, seed));
            assert_eq!(t.lost.len() as u64, out.lost_messages(), "{st:?}");
            assert!(t.lost.iter().all(|(at, _, sub)| !sc.link_up(*sub, *at)), "{st:?}");
            if st == Strategy::Central {
                assert!(!t.outbox.is_empty() && t.outbox.iter().all(|e| e.queued <= e.applied));
                assert!(t.outbox.iter().any(|e| !e.release) && t.outbox.iter().any(|e| e.release));
            } else {
                assert!(t.outbox.is_empty(), "{st:?}");
            }
        }
    }

    #[test]
    fn partition_protocol_matches_the_design() {
        let cases = partition_protocol();
        assert_eq!(cases.len(), 36);
        assert!(cases.iter().all(|c| !c.label.contains(',') && c.sc.partitions.len() == 1));
        let busy = cases.iter().find(|c| c.label == "busiest cut off").unwrap();
        assert_eq!(busy.sc.partitions[0], Partition::new([1, 2, 3], 120_000_000, Some(420_000_000)));
    }

    #[test]
    fn partition_phase_of_a_time() {
        let s = 1_000_000;
        let sc = Scenario::skewed().with_partition(cut(&[1], 100, 200));
        assert_eq!([sc.partition_phase(50 * s), sc.partition_phase(100 * s), sc.partition_phase(200 * s)], ["before", "during", "after"]);
        assert_eq!(Scenario::skewed().partition_phase(0), "none");
    }

    /// R4.3: Optimistic's overshoot gets a time; a run without overshoot has none.
    #[test]
    fn optimistic_overshoot_is_timed() {
        let sc = Scenario::skewed().with_partition(Partition::new([1, 2, 3], 120 * 1_000_000, None));
        let out = simulate(&sc, Strategy::Optimistic, 1, &reference(&sc, 1));
        assert!(out.overshoot > 0, "cut from 120 s to the end: expected an overshoot (design E8)");
        let at = out.overshoot_at.expect("an overshoot has a time");
        assert_eq!(sc.partition_phase(at), "during");
        let hard = simulate(&sc, Strategy::Central, 1, &reference(&sc, 1));
        assert_eq!(hard.overshoot_at, None);
    }

    /// The drain check counts what is still open 60 s after a heal.
    #[test]
    fn drain_check_counts_open_items() {
        let sc = Scenario::uniform();
        let mut sim = central_sim(&sc);
        sim.orphans.insert(1, 10);
        sim.outbox[2].push(OutboxEntry { id: 2, kind: OutboxKind::Release, queued: 0 });
        sim.handle(Event::DrainCheck);
        assert_eq!(sim.out.undrained_after_heal, 2);
    }

    #[test]
    fn no_partition_loses_nothing() {
        let sc = Scenario::skewed();
        for s in Strategy::COMPARED {
            let out = simulate(&sc, s, 1, &reference(&sc, 1));
            assert_eq!((out.lost_messages(), out.admission_timeouts, out.topup_timeouts, out.orphaned_reservations), (0, 0, 0, 0));
            assert_eq!((out.unavailable, out.outbox_sent, out.acks_sent, out.held_at_end, out.outbox_left), (0, 0, 0, 0, 0));
            assert_eq!((out.grants_resent, out.in_flight_at_end, out.undrained_after_heal), (0, 0, 0));
        }
    }

    #[test]
    #[should_panic(expected = "must exceed the round trip")]
    fn partition_rejects_a_timeout_below_the_round_trip() {
        let mut sc = Scenario::skewed().with_root_latency(300);
        sc.timeout_ms = 500;
        let _ = sc.with_partition(cut(&[1], 10, 20));
    }

    #[test]
    #[should_panic(expected = "ranks must be in 1..=10")]
    fn partition_rejects_an_unknown_rank() {
        let _ = Scenario::skewed().with_partition(Partition::new([11], 0, None));
    }

    #[test]
    #[should_panic(expected = "must end after it starts")]
    fn partition_rejects_an_empty_interval() {
        let _ = Scenario::skewed().with_partition(Partition::new([1], 5, Some(5)));
    }

    #[test]
    fn budget_scale_metrics_use_the_largest_call() {
        let sc = Scenario::skewed();
        let r = reference(&sc, 1);
        let out = simulate(&sc, Strategy::Central, 1, &r);
        let m: std::collections::HashMap<_, _> = out.metrics().into_iter().collect();
        assert_eq!(sc.max_worst_case(), 8_000 * 3 + 2_048 * 15);
        assert!((m["budget_max_calls"] - r.budget as f64 / sc.max_worst_case() as f64).abs() < 1e-9);
        assert_eq!(m["overshoot_max_calls"], 0.0);
    }

    /// Spec 04 R3.4, R2: holds with defaults equal study 01's w; each policy's hold; errors.
    #[test]
    fn spec04_holds() {
        let sc = Scenario::skewed();
        let r = Request { think: 0, input_tokens: 4_000, output_tokens: 1_000, worst_case: 4_000 * 3 + 2_048 * 15, held: 0, actual: 4_000 * 3 + 1_000 * 15, duration: 0 };
        assert_eq!(sc.hold(&r, None), r.worst_case);
        assert!(sc.exact_estimate() && sc.estimate_safe());
        let with = |f: fn(&mut Scenario)| { let mut s = Scenario::skewed(); f(&mut s); s };
        assert_eq!(with(|s| s.policy = Policy::None).hold(&r, None), 0);
        assert_eq!(sc.output_quantile(500), 100 + 974);
        assert_eq!(with(|s| s.policy = Policy::Quantile(500)).hold(&r, None), 12_000 + 1_074 * 15);
        assert_eq!(with(|s| s.policy = Policy::Adaptive(950)).hold(&r, None), r.worst_case, "warm-up holds the cap");
        assert_eq!(with(|s| s.policy = Policy::Adaptive(950)).hold(&r, Some(1_500)), 12_000 + 1_500 * 15);
        assert_eq!(with(|s| s.input_bound_pct = 80).hold(&r, None), 3_200 * 3 + 2_048 * 15);
        assert_eq!(with(|s| s.ledger_price_pct = 90).hold(&r, None), (r.worst_case * 90 + 99) / 100);
        let rise = with(|s| s.price_rise = Some((10, 110)));
        assert_eq!((rise.bill(&r, 9), rise.bill(&r, 10)), (r.actual, (r.actual * 110 + 99) / 100));
        assert!(!rise.estimate_safe() && !rise.exact_estimate());
        let cap = with(|s| s.output_cap = Some(128_000));
        let rc = next_request(&cap, 1, &mut SplitMix64::new(1));
        assert_eq!(rc.worst_case, rc.input_tokens as Money * 3 + 128_000 * 15);
        assert!(rc.output_tokens <= 2_048 && cap.exact_estimate(), "the cap changes w only");
    }

    /// Spec 04 R2.4, R2.5: policy None admits at avail 1 and not at 0; a bill above the hold
    /// takes avail below zero, and conservation holds.
    #[test]
    fn spec04_none_admits_while_positive_and_overdraws() {
        let mut sc = Scenario::skewed();
        sc.policy = Policy::None;
        let mut sim = Sim::new(&sc, Strategy::Central, 1, 100);
        sim.ledgers[ROOT].avail = 1;
        assert!(sim.admits(ROOT, 0, 0));
        sim.ledgers[ROOT].avail = 0;
        assert!(!sim.admits(ROOT, 0, 0));
        sim.ledgers[ROOT] = Ledger { avail: 100, reserved: 0, spent: 0 };
        sim.note_shortfall(ROOT, 150);
        sim.apply_settlement(ROOT, 0, 0, 150);
        assert_eq!(sim.ledgers[ROOT].avail, -50);
        sim.check_conservation();
        sim.finish_estimate();
        assert_eq!((sim.out.overdrawn_ledgers, sim.out.overdrawn, sim.out.under_held, sim.out.shortfall_peak), (1, 50, 1, 150));
    }

    /// Spec 04 R2.3: the histogram quantile is the upper edge of the bin that reaches q.
    #[test]
    fn spec04_adaptive_quantile() {
        let mut sc = Scenario::skewed();
        sc.policy = Policy::Adaptive(950);
        let mut sim = Sim::new(&sc, Strategy::Central, 1, 100);
        assert_eq!(sim.learned_output(), None);
        let width = (sc.max_tokens + 1).div_ceil(ADAPTIVE_BINS as u64);
        sim.adapt_hist[3] = 19;
        sim.adapt_hist[10] = 1;
        sim.adapt_n = 20;
        assert_eq!(sim.learned_output(), Some(4 * width - 1), "19 of 20 = 95% sit in bin 3");
    }

    /// Spec 04 R6.3: every case, 10 seeds: safe estimates never overshoot or overdraw; the
    /// bound of R4.3 is asserted inside every run.
    #[test]
    fn spec04_property_every_case() {
        for c in estimate_protocol() {
            for seed in 1..=10 {
                let r = reference(&c.sc, seed);
                for s in Strategy::COMPARED {
                    let out = simulate(&c.sc, s, seed, &r);
                    if c.sc.estimate_safe() && s != Strategy::Optimistic {
                        assert_eq!((out.overshoot, out.overdrawn_ledgers), (0, 0), "{} {s:?} seed {seed}", c.label);
                    }
                }
            }
        }
    }

    /// Spec 05 R2.1: the uncertainty draws depend only on the seed and the reservation id.
    #[test]
    fn spec05_draws_are_per_call() {
        let sc = Scenario::skewed();
        let a = Sim::new(&sc, Strategy::Central, 7, 1_000);
        let b = Sim::new(&sc, Strategy::Hierarchical, 7, 1_000);
        assert_eq!((0..200).map(|i| a.draw(i, 1)).collect::<Vec<_>>(), (0..200).map(|i| b.draw(i, 1)).collect::<Vec<_>>());
        let share = (0..10_000).filter(|i| a.draw(*i, 1) < 50).count();
        assert!((400..600).contains(&share), "about 5% uncertain, got {share} of 10000");
    }

    /// Spec 05 R3: each policy on one hand-built uncertain call that ran (bill 30 of a hold of
    /// 100), with and without its record.
    #[test]
    fn spec05_policies() {
        use OutcomePolicy::*;
        let run = |policy: OutcomePolicy, record_first: bool, deliver: bool| {
            let mut sc = Scenario::skewed();
            sc.outcome = policy;
            sc.unknown_permille = 1_000;
            let mut sim = Sim::new(&sc, Strategy::Central, 1, 1_000);
            sim.ledgers[ROOT] = Ledger { avail: 900, reserved: 100, spent: 0 };
            let u = Unk { ledger: ROOT, sub: 0, slot: 0, held: 100, actual: 30, req_actual: 30, ran: true, missing: false, state: UnkState::Pending, admitted: 0, timeout: 0, record: None, charged: 0 };
            sim.unknown.insert(9, u);
            sim.out.billed = 30;
            if record_first {
                sim.handle(Event::Record { id: 9 });
            }
            sim.handle(Event::LedgerUnknown { id: 9 });
            if deliver && !record_first {
                sim.handle(Event::Record { id: 9 });
                sim.handle(Event::Record { id: 9 });
            }
            sim.handle(Event::Deadline { id: 9 });
            sim.check_conservation();
            (sim.ledgers[ROOT], sim.unknown[&9].state, sim.out.overcharge, sim.out.undercharge)
        };
        let l = |avail, reserved, spent| Ledger { avail, reserved, spent };
        assert_eq!(run(Release, false, true), (l(1_000, 0, 0), UnkState::Done, 0, 30));
        assert_eq!(run(WorstCase, false, true), (l(900, 0, 100), UnkState::Done, 70, 0));
        assert_eq!(run(Reconcile, false, true), (l(970, 0, 30), UnkState::Done, 0, 0), "record twice: settled once");
        assert_eq!(run(Reconcile, true, false), (l(970, 0, 30), UnkState::Done, 0, 0), "record before the timeout");
        assert_eq!(run(ReleaseCorrect, false, true), (l(970, 0, 30), UnkState::Done, 0, 0), "late charge once");
        // Reconcile without a record: the deadline releases; the call stays open for a late record.
        assert_eq!(run(Reconcile, false, false).1, UnkState::Released);
    }

    /// Spec 05 R6.3: every case, 10 seeds: safe configurations never let the bill exceed B
    /// (asserted in every event); every uncertain call is resolved (asserted at the end); the
    /// paired run with known outcomes has billed = charged.
    #[test]
    fn spec05_property_every_case() {
        for c in outcome_protocol() {
            for seed in 1..=10 {
                let r = reference(&c.sc.with_known_outcomes(), seed);
                for s in Strategy::COMPARED {
                    let out = simulate(&c.sc, s, seed, &r);
                    assert!(out.uncertain > 0 || c.sc.unknown_permille < 50, "{} {s:?} seed {seed}: no uncertain call", c.label);
                    if c.sc.outcome_safe() && s != Strategy::Optimistic {
                        assert!(out.billed <= out.budget, "{} {s:?} seed {seed}", c.label);
                    }
                    let base = simulate(&c.sc.with_known_outcomes(), s, seed, &r);
                    assert_eq!(base.billed, base.spent, "{} {s:?}", c.label);
                }
            }
        }
    }
}
