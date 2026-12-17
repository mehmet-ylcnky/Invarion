//! Spec 01: deterministic discrete-event simulation of an orchestrator and its
//! sub-agents sharing one LLM budget, under four enforcement strategies
//! (Central, StaticQuota, Hierarchical, Optimistic).
//!
//! Standard library only (R11.2). Money is integer micro-dollars (R2.1).
//! Time is integer microseconds: the spec states latencies in ms, and µs lets
//! the 1 ms local round trip split into two 0.5 ms hops.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

/// Simulated time in microseconds.
pub type Micros = u64;
/// Money in micro-dollars.
pub type Money = i64;

pub const MS: Micros = 1_000;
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
    /// Hierarchical: share of B the root keeps (R3.3).
    pub root_reserve_pct: u64,
    /// Hierarchical: a top-up is B / (topup_divisor · K) (R3.3).
    pub topup_divisor: u64,
    pub backoff_ms: u64,
    /// Optimistic: sync period (R3.4).
    pub sync_ms: u64,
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
            root_reserve_pct: 50,
            topup_divisor: 4,
            backoff_ms: 30_000,
            sync_ms: 1_000,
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

    /// Largest possible worst case of one call.
    pub fn max_worst_case(&self) -> Money {
        self.input_tokens.1 as Money * self.price_in + self.max_tokens as Money * self.price_out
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
    /// `input · p_in + max_tokens · p_out`, reserved before the call.
    pub worst_case: Money,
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
        worst_case: input_cost + sc.max_tokens as Money * sc.price_out,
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
    /// `floor(D · 2 / 3)`.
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
    /// Messages between sub-agent ledgers and the root, each direction counted once (R5.6).
    pub root_messages: u64,
    /// Time of the last event.
    pub end: Micros,
}

/// Runs the unconstrained reference for `seed` and derives B (R2.4).
pub fn reference(sc: &Scenario, seed: u64) -> Reference {
    let r = Sim::new(sc, Strategy::Unconstrained, seed, 0).run();
    Reference {
        budget: r.spent * 2 / 3,
        spent: r.spent,
        spent_per_sub: r.spent_per_sub,
    }
}

/// Runs one strategy on one seed with the budget of that seed's reference run.
pub fn simulate(sc: &Scenario, strategy: Strategy, seed: u64, reference: &Reference) -> RunResult {
    Sim::new(sc, strategy, seed, reference.budget).run()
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
    /// The settlement reaches the ledger that holds the reservation.
    Settle { ledger: usize, sub: usize, worst_case: Money, actual: Money },
    /// Hierarchical: a sub-agent's top-up request reaches the root.
    TopUpAtRoot { sub: usize },
    /// Hierarchical: the root's grant (possibly 0) reaches the sub-agent.
    Grant { sub: usize, amount: Money },
    /// Hierarchical: a sub-agent's 30 s back-off after a zero grant ends.
    BackoffEnd { sub: usize },
    /// Optimistic: every sub-agent sends its committed amount to the root.
    SyncTick,
    /// Optimistic: a sub-agent's report reaches the root.
    SyncAtRoot { sub: usize, committed: Money },
    /// Optimistic: the root's sum of the other sub-agents' reports reaches the sub-agent.
    SyncReply { sub: usize, others: Money },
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
    out: RunResult,
}

impl<'a> Sim<'a> {
    fn new(sc: &'a Scenario, strategy: Strategy, seed: u64, budget: Money) -> Self {
        let mut workers = Vec::with_capacity(sc.workers());
        for sub in 0..sc.sub_agents {
            for _ in 0..sc.workers_per_sub {
                let mut rng = SplitMix64::for_worker(seed, workers.len());
                let req = next_request(sc, sub + 1, &mut rng);
                workers.push(Worker { sub, rng, req });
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
            out: RunResult {
                scenario: sc.name,
                strategy,
                seed,
                budget,
                spent: 0,
                spent_per_sub: vec![0; sc.sub_agents],
                admitted: 0,
                worst_case_admitted: 0,
                root_messages: 0,
                end: 0,
            },
        };
        for worker in 0..sim.workers.len() {
            let think = sim.workers[worker].req.think;
            sim.schedule(think, Event::Issue { worker });
        }
        if strategy == Strategy::Optimistic {
            sim.schedule(sc.sync_ms * MS, Event::SyncTick);
        }
        sim
    }

    fn schedule(&mut self, after: Micros, event: Event) {
        self.seq += 1;
        self.queue.push(Scheduled { at: self.now + after, seq: self.seq, event });
    }

    fn run(mut self) -> RunResult {
        while let Some(next) = self.queue.pop() {
            self.now = next.at;
            self.handle(next.event);
        }
        self.out.end = self.now;
        self.out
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
            Strategy::Central | Strategy::StaticQuota | Strategy::Hierarchical => l.avail >= worst_case,
            // R3.4: no hard bound; the view of the others may be stale.
            Strategy::Optimistic => {
                self.known_others[sub] + l.reserved + l.spent + worst_case <= self.budget
            }
        }
    }

    fn root_one_way(&self) -> Micros {
        self.sc.root_one_way_ms * MS
    }

    /// Hierarchical (R3.3): ask the root for a top-up when below two maximum
    /// worst cases, unless a request is outstanding or the sub-agent backs off.
    fn maybe_request_topup(&mut self, sub: usize) {
        if self.strategy != Strategy::Hierarchical
            || self.now >= self.end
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

    fn handle(&mut self, event: Event) {
        match event {
            Event::Issue { worker } => {
                // No new attempts after the run's duration; open calls still finish.
                if self.now >= self.end {
                    return;
                }
                let one_way = self.one_way();
                self.schedule(one_way, Event::Decide { worker });
            }
            Event::Decide { worker } => {
                let (sub, req) = (self.workers[worker].sub, self.workers[worker].req);
                let ledger = self.deciding_ledger(sub);
                let back = self.one_way();
                if self.strategy == Strategy::Central {
                    self.out.root_messages += 2; // admission request and reply
                }
                if self.admits(ledger, sub, req.worst_case) {
                    let l = &mut self.ledgers[ledger];
                    l.avail -= req.worst_case;
                    l.reserved += req.worst_case;
                    self.out.admitted += 1;
                    self.out.worst_case_admitted += req.worst_case;
                    self.schedule(back + req.duration, Event::CallEnd { worker });
                } else {
                    let wait = back + self.sc.retry_ms * MS;
                    self.schedule(wait, Event::Issue { worker });
                }
                self.maybe_request_topup(sub);
            }
            Event::CallEnd { worker } => {
                let w = &mut self.workers[worker];
                let (sub, done) = (w.sub, w.req);
                w.req = next_request(self.sc, sub + 1, &mut w.rng);
                let think = w.req.think;
                let ledger = self.deciding_ledger(sub);
                let one_way = self.one_way();
                if self.strategy == Strategy::Central {
                    self.out.root_messages += 1; // settlement
                }
                self.schedule(
                    one_way,
                    Event::Settle { ledger, sub, worst_case: done.worst_case, actual: done.actual },
                );
                self.schedule(think, Event::Issue { worker });
            }
            Event::Settle { ledger, sub, worst_case, actual } => {
                let l = &mut self.ledgers[ledger];
                l.reserved -= worst_case;
                l.spent += actual;
                l.avail += worst_case - actual;
                self.out.spent += actual;
                self.out.spent_per_sub[sub] += actual;
            }
            Event::TopUpAtRoot { sub } => {
                let size = self.budget / (self.sc.topup_divisor as Money * self.sc.sub_agents as Money);
                let amount = size.min(self.ledgers[ROOT].avail);
                self.ledgers[ROOT].avail -= amount;
                self.in_flight += amount;
                self.out.root_messages += 1;
                let l = self.root_one_way();
                self.schedule(l, Event::Grant { sub, amount });
            }
            Event::Grant { sub, amount } => {
                self.in_flight -= amount;
                self.topup_pending[sub] = false;
                if amount > 0 {
                    self.ledgers[sub + 1].avail += amount;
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
                    let own = &self.ledgers[sub + 1];
                    let committed = own.reserved + own.spent;
                    self.out.root_messages += 1;
                    self.schedule(l, Event::SyncAtRoot { sub, committed });
                }
                self.schedule(self.sc.sync_ms * MS, Event::SyncTick);
            }
            Event::SyncAtRoot { sub, committed } => {
                self.reported[sub] = committed;
                let others = self.reported.iter().sum::<Money>() - committed;
                self.out.root_messages += 1;
                let l = self.root_one_way();
                self.schedule(l, Event::SyncReply { sub, others });
            }
            Event::SyncReply { sub, others } => {
                self.known_others[sub] = others;
            }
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
                }
                if s == Strategy::Central {
                    // Demand is about 1.5 · B, so Central should use nearly all of B.
                    assert!(out.spent * 100 >= out.budget * 95, "{} of {}", out.spent, out.budget);
                }
            }
        }
    }
}
