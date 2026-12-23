# What happens to a shared budget when agents lose contact?

**Spec 02: network partition.** Technical white paper, Invarion project, December 2026.

## Summary

Spec 01 found that, when nothing fails, a central counter is the best way for an orchestrator and its sub-agents to share one dollar budget `B`. This study cuts some sub-agents off from the root for a while and asks three questions. How much work can each side still do? Does anyone overspend? What is lost afterwards? It uses the same four strategies, workload and seeds as spec 01, so every run is compared with the same run without the partition. The evidence is TLA+ models checked with TLC, a deterministic simulation (36 cases, 30 seeds), and ledger and agent code against a local AWS Emulator, with the partition injected in the client.

Findings:

1. **The hard strategies stay within budget.** Central, static quotas and hierarchical delegation never exceeded `B` in any of 3,240 partition runs. Money was conserved after every event, and everything held by lost messages was cleared within 1 s of heal.
2. **Central stops the cut-off side completely.** While cut off, its sub-agents admitted no call, and 39–55% of their attempts over the run ended as unavailability denials. Whole-run utilization hides this: the budget simply runs out later (769 s instead of 587 s), so utilization stays at 0.998.
3. **Hierarchical keeps the cut-off side partly working, on the money it already holds.** It did 22% of its normal work with the three busiest sub-agents cut off, 57% under uniform demand, and 100% with the three quietest cut off. A larger root reserve helps utilization but leaves less on a cut-off busy sub-agent. No reserve is best for both.
4. **Optimistic is unaffected until the budget runs out, then overshoots by a quarter to a half of `B`.** A partition that ends before exhaustion adds exactly zero overshoot. One that is open when the budget runs out lets both sides spend the same money: $2.61 (25% of `B`) for a 300 s partition from 450 s, and $5.12 (50% of `B`) for one lasting to the end of the run. Without a partition the overshoot is $0.007.
5. **Exactly-once settlement needs tombstones.** A release can reach the root before its own delayed request. TLC showed that, without remembering such ids, a late request holds money for good. With reservation items and tombstones in DynamoDB transactions, every re-sent settlement and release on the emulator was applied at most once.
6. **The protocol works from real agent code.** With Strands agents, a cut-off sub-agent kept answering on its own ledger, was denied instead of overspending when that ran low, and topped up again after heal.

So a partition is where the strategies differ. Central trades the cut-off side's availability for an exact bound. Hierarchical keeps the bound and some availability, as much as the money placed on the cut-off side in advance. Optimistic keeps full availability and gives up the bound once the budget is close to spent.

## 1. Theory

`Σ x ≤ B` is not I-confluent (Bailis et al. 2014). A side that cannot reach the others cannot know how much they spent, so during a partition every strategy gives up one of two things:

- **Safety:** spend on a stale view and risk overshoot. Optimistic does this; it is fail-open.
- **Availability:** deny what it cannot check. Central does this for the cut-off side; it is fail-closed.

Escrow avoids the choice only for money handed out before the partition. Static quotas and hierarchical delegation can spend what their own ledger holds and nothing more. The questions are therefore quantitative: how much money is on the cut-off side when the cut starts, how much of its demand that covers, and how much Optimistic overshoots and when.

**Central.** A cut-off worker gets no admission reply, so the cut-off side admits nothing until heal. With demand at 1.5 · `B`, the money it does not spend is spent later by everyone. The loss therefore shows up as work not done during the partition, and as a change in who gets the money, not in end-of-run utilization.

**Hierarchical.** At the cut a sub-agent can spend only its local balance. That is at most two maximum worst cases plus one top-up, because it asks for a top-up below two worst cases. A larger root reserve adapts better to uneven demand (spec 01), but leaves less money on a cut-off busy sub-agent. A quiet sub-agent usually still holds most of its initial share.

**Optimistic.** Let the cut-off side see the others as `O`, frozen at the cut, while the root side sees the cut-off side as `I`, also frozen. Each side admits while its own committed total plus its frozen view of the other stays `≤ B`. Adding both conditions gives `total committed ≤ 2B − (O + I)`. The overshoot a partition adds is therefore at most the budget the two sides believe is free when it starts, `B − (O + I)`, and demand limits it further. A partition that heals before either side approaches `B` adds almost nothing.

**Bookkeeping that must not lose money.** The hard strategies keep `committed ≤ B` in every state, because a ledger never admits beyond its own balance and a lost message only makes a view more conservative. A partition adds three things that must not lose or create money:
- settlements that cannot be delivered;
- admission replies lost after the root reserved;
- grants sent but not received.

A settlement outbox, idempotent settlement by reservation id, tombstones and acknowledged grants keep conservation exact.

## 2. Purpose

For partitions of live agents (crashes are spec 03), establish:

1. how much work each strategy does on the cut-off side, and what that costs the root side;
2. whether the hard strategies stay within `B` and conserve money while messages are lost;
3. how much overshoot a partition adds to Optimistic, and when;
4. where the Hierarchical root reserve should sit when partitions are expected;
5. how fast each strategy recovers after heal.

## 3. Methodology

**Three kinds of evidence**, kept apart throughout:

| Evidence | Covers | Does not cover |
|---|---|---|
| TLA+ models, checked with TLC | Hierarchical (spec 01's model, rerun); Optimistic with a cuttable sync channel; Central's settlement outbox | Static quota; trees, teams and budgets beyond the bounds; time |
| Deterministic simulation (Rust, std only) | All four strategies, spec 01's synthetic workload, 36 partition cases × 30 seeds, each paired with the same run without a partition | Real traces; one-way or flapping links; delays longer than the timeout |
| AWS Emulator + Strands | DynamoDB ledger with keyed settlement, client-side partition, Bedrock API path, real agent code | The network itself; a request that arrives but whose reply is lost; DynamoDB's availability |

**Partition model.** A partition is an interval `[t_start, t_end)` in which the links between a set of sub-agents and the root deliver nothing, in either direction. A worker and its own sub-agent's ledger are never separated. Nodes are not told about the partition: they see only timeouts.

**What each strategy does when a message is lost.**

| Strategy | Lost message | Reaction |
|---|---|---|
| Central | admission request or reply | the worker's 2 s timer fires: an unavailability denial; the worker never starts the call, queues a release of the attempt's id, and retries after 5 s |
| Central | settlement | queued in the sub-agent's outbox, which re-sends its entries every 1 s until the root acknowledges them; `w` stays reserved at the root meanwhile |
| Central | a release that reaches the root before its own request | the root records a tombstone, and denies the request when it comes |
| Hierarchical | top-up request or grant | the sub-agent's timer fires and it backs off for 30 s, admitting from its own balance meanwhile; the root re-sends a grant that carries money until it is acknowledged, and the sub-agent applies each grant once |
| Optimistic | sync report or reply | the root keeps the last report it received, and the sub-agent keeps its last view |
| Static quota | — | sends nothing to the root |

**Workload, budget and strategies** are spec 01's: K = 10 sub-agents × M = 5 workers, skewed or uniform demand, L = 20 ms one-way, 900 s, `B = floor(D · 2/3)`. Every partition run is paired with the same scenario and seed without the partition, which has the same budget. Paired metrics compare the two.

**Protocol.** The base partition cuts 3 of 10 sub-agents off from 120 s to 420 s. Under skew it is run twice, with the three busiest (ranks 1–3) and the three quietest (ranks 8–10) cut off, and once under uniform demand. One-parameter-at-a-time sweeps around the busiest-cut-off case vary:
- duration: 30, 120, 300 s and to the end of the run;
- size: 1, 3 or 5 sub-agents cut off;
- start: 450 s, close to the 587 s at which the budget runs out without a partition;
- a full outage of all 10 sub-agents from 120 s to 240 s;
- Hierarchical root reserve {25, 50, 75}% × top-up {B/(8K), B/(4K), B/(2K)}, with the busiest and the quietest cut off;
- Optimistic sync interval {250, 1000, 4000} ms;
- timeout {0.5, 2, 10} s.

That is 36 cases. Results are mean ± two-sided 95% Student's t intervals over 30 seeds.

**Metrics** (spec 01's, plus R5):
- **Liveness:** calls admitted on the cut-off side inside the partition window, as a share of the paired run's.
- **Unavailability denials** per attempt and per request, for each side.
- **Spend of the money held at the start:** the cut-off side's spend in the window as a share of what it could spend at `t_start`.
- **Held money:** its peak, and the time from heal until it is cleared.
- **Recovery:** the time from heal to the cut-off side's first admitted call (Central), first top-up with money (Hierarchical) or first sync reply (Optimistic).
- **Overshoot from the partition:** Optimistic's overshoot minus the paired run's.
- **Change in utilization and fairness shortfall** against the paired run.
- **Messages:** lost and re-sent messages, counted apart from delivered ones.

**Safety checks.** For Central, Static quota and Hierarchical the simulator asserts `committed ≤ B`, `avail ≥ 0` and conservation (`Σ avail + Σ reserved + Σ spent + in flight = B`) after every event. It also counts anything still held 60 s after a heal.

## 4. Expected results (fixed before running)

Estimates use spec 01's numbers and its demand weights. Mean call 16.5 s, mean actual cost $0.0296, mean worst case $0.044. Under skew, each sub-agent's unconstrained spend rate is `5 / (10 s · r^1.5 + 16.5 s) · $0.0296`. That gives $0.0111/s for ranks 1–3 together (66% of demand), $0.0014/s for ranks 8–10 (9%), and $0.0169/s in total; B ≈ $10.2 skewed, ≈ $33.5 uniform. Spec 01's budget runs out at ≈ 590 s.

| ID | Expectation |
|---|---|
| E1 | Central, StaticQuota and Hierarchical never exceed `B` and conserve money in every partition case (asserted). All outboxes and grants drain within 60 s after heal (in practice within about 2 s: one retry interval plus a round trip). |
| E2 | StaticQuota's results with a partition are identical to those without, in every case and seed. |
| E3 | Central admits no call on the cut-off side during the partition (R5.1 = 0). The root side is unaffected. The cut-off workers retry every ≈ 7 s (2 s timeout + 5 s wait): about 15 · 300 / 7 ≈ 640 unavailability denials in base-busy. |
| E4 | Central's utilization stays ≥ 0.99 in every case that heals before the end of the run, including the 120 s full outage, because demand exceeds `B` and the budget is spent later instead: exhaustion moves from ≈ 590 s to ≈ 800 s in base-busy, and to ≈ 710 s in the full outage. Its fairness shortfall falls in base-busy, because the quiet sub-agents spend while the busy ones are cut off. |
| E5 | Hierarchical keeps the cut-off side partly working. In base-busy, R5.1 ≈ 10–35%: the busy sub-agents hold at most two worst cases plus one top-up (≈ $0.36 each) and run dry within about a minute. In base-uniform, ≈ 50–75%. In base-quiet, ≥ 95%: the quiet sub-agents still hold most of their initial $0.51 against ≈ $0.15 of demand each in 300 s. |
| E6 | Reserve trade-off: in base-busy, Hierarchical's cut-off liveness falls as the root reserve rises (25% > 50% > 75%). In base-quiet it hardly changes. Without a partition, the reserve's effect on utilization is spec 01's (it rises with the reserve). No single reserve is best for both. |
| E7 | Optimistic overshoot with a partition that heals before exhaustion (base cases, short durations, full outage) is the same as without one, within the 95% interval (spec 01: $0.007 ± 0.006 skewed). |
| E8 | Optimistic with a partition open at exhaustion overshoots by up to the budget the sides believe is free at its start, `B − (O + I)`. That is about `B − C₀` plus the calls admitted in the last sync interval before the cut (a few calls, about $0.1), and demand limits it further. Late start (450–750 s): `C₀` ≈ $7.6, bound ≈ $2.6–2.7; expected ≈ $1–2, 10–20% of B, about 20–35 maximum-cost calls. Busiest cut off from 120 s to the end: bound ≈ $8; expected ≈ $4–5, 40–50% of B. (Bound formula corrected in task A3; the expected numbers are unchanged.) |
| E9 | Recovery after heal: Optimistic ≤ 1 s + 2L; Central ≤ 7 s + 2L (timeout plus retry wait); Hierarchical ≤ 32 s for a sub-agent that needs a top-up (failed top-up plus 30 s back-off), immediate otherwise. |
| E10 | Held money (Central, base-busy): the cut-off side's calls in flight at `t_start`, ≈ 6 calls · $0.044 ≈ $0.27 (≈ 2.6% of B), plus at most a few lost-reply reservations. All released or settled within ≈ 2 s after heal. |
| E11 | Timeouts: a 0.5 s timeout behaves like 2 s at L = 20 ms (round trip 41 ms). A 10 s timeout cuts Central's cut-off unavailability denials to about a third (one per 15 s instead of 7 s) and adds up to 10 s to recovery. |
| E12 | TLC: spec 01's configurations still pass. `OptimisticBudget` violates `GlobalBudgetSafety` with and without a cut (corrected during task A2: Optimistic overshoots even without failures, as spec 01's E6 showed), but without a cut the overshoot stays within `(|Subs| − 1) · S · MaxW`, while with a cut it is larger and limited only by `B − c0` and the model's bounds. The outbox model satisfies safety and liveness. |
| E13 | Emulator: every section 3.5 check passes; no `Converse` call is sent from the cut-off side under Central while cut; a second flush of the outbox applies nothing. |

## 5. Actual results

Simulation only. The formal results are in section 6 and the emulator results in section 7.

### 5.1 Base cases (skewed, ranks 1–3 cut off, 120–420 s, B ≈ $10.26)

| Metric | Central | Static quota | Hierarchical | Optimistic |
|---|---|---|---|---|
| Liveness of the cut-off side | 0 | 1.00 | 0.220 ± 0.014 | 1.00 |
| Unavailability, per attempt / per request (cut-off side) | 0.553 / 0.073 | 0 | 0 | 0 |
| Spend of the money held at the start | – | 0.94 | 0.98 | – |
| Peak held money | $0.28 | 0 | 0 | 0 |
| Held money cleared after heal | 0.74 s | – | – | – |
| Recovery after heal | 0.28 s | – | 7.8 s | 0.04 s |
| Overshoot from the partition | 0 | 0 | 0 | 0 |
| Utilization (change against the paired run) | 0.998 (−0.0001) | 0.771 (0) | 0.946 (−0.013) | 0.999 (0) |
| Fairness shortfall change | −$0.87 | 0 | −$0.51 | 0 |
| Messages lost | 1,466 | 0 | 26 | 900 |

The root side is unaffected under Central: its liveness in the window is exactly 1. The cut-off side's 15 workers keep retrying, which makes 577 ± 8 unavailability denials. Each cut-off sub-agent's outbox re-sends one batch per second for the whole partition (888 batches in all), because every unavailable attempt queues a release. The held money is the settlements of the 6 or so calls in flight at the cut. No reply was lost after the root reserved: that needs the cut to start within the 20 ms after a decision.

Hierarchical's three busiest sub-agents held $0.73 between them at the cut and spent 98% of it. Its 26 lost messages per run were all top-up requests, and each failed top-up was followed by a 30 s back-off.

**The other two base cases.** With the three quietest sub-agents cut off, Central's liveness is still 0 (261 unavailability denials), while Hierarchical's and Optimistic's is 100%. The quiet sub-agents spent 35% of their $1.34 and never needed the root. Under uniform demand (B ≈ $33.78), Hierarchical's liveness is 57.2% ± 0.8. Central's fairness shortfall rises by $2.84 there, because the cut-off sub-agents lose their share in the window and nobody else is short.

### 5.2 Sweeps (skewed, busiest cut off)

| Sweep | Central | Hierarchical | Optimistic |
|---|---|---|---|
| Duration 30 / 120 / 300 s | liveness 0; budget runs out at 596 / 652 / 769 s | liveness 0.97 / 0.53 / 0.22 | no overshoot from the partition |
| Partition to the end of the run | utilization 0.637 (−0.361) | utilization −0.230; liveness 0.17 | **overshoot $5.12 ± 0.05 (49.9% of `B`, 93.6 max-cost calls)** |
| Size 1 / 3 / 5 | budget runs out at 682 / 769 / 801 s | liveness 0.16 / 0.22 / 0.32 | no overshoot from the partition |
| Late start, 450–750 s | liveness 0; root side admits 2.1 × its paired run in the window | liveness 0.97 | **overshoot $2.61 ± 0.07 (25.4% of `B`, 47.7 calls)**; cut-off side admits 2.07 × its paired run |
| Full outage, 120–240 s | 381 unavailability denials, held $0.43; utilization 0.998 | liveness 0.69 | no overshoot from the partition |
| Timeout 0.5 / 2 / 10 s | 732 / 577 / 273 unavailability denials; recovery 0.30 / 0.28 / 1.17 s | unchanged | unchanged |
| Sync 250 / 1000 / 4000 ms | – | – | no overshoot from the partition; 3,600 / 900 / 225 lost reports |
| Reserve × top-up (busiest cut off) | – | liveness 0.32 → 0.16 for 25% → 75% at B/(8K); not monotonic at B/(2K); utilization 0.88 (25%) to 0.96 (75%) | – |
| Reserve × top-up (quietest cut off) | – | liveness 1.00 at 25–50%, 0.89–0.90 at 75% | – |

Every Optimistic overshoot from a partition began during the partition, in every seed. In every case where the partition ends before exhaustion it is exactly 0, in every seed.

### 5.3 Expected vs actual

| ID | Verdict | Evidence |
|---|---|---|
| E1 | Confirmed | No overshoot and no assertion in 36 × 30 runs per hard strategy; nothing held 60 s after any heal; held money cleared within 1.0 s |
| E2 | Confirmed | Static quota identical to its paired run in every case and seed; no lost messages |
| E3 | Confirmed | Cut-off side admits 0; root side unaffected; 577 unavailability denials, 10% below the 640 estimated |
| E4 | Confirmed, numbers lower | Utilization 0.998–0.999 in every case that heals; exhaustion 769 s (≈ 800 expected) and 665 s in the full outage (≈ 710 expected); fairness shortfall falls in base-busy |
| E5 | Confirmed | Liveness 22% busy (10–35%), 57% uniform (50–75%), 100% quiet (≥ 95%) |
| E6 | **Partly refuted** | Liveness falls with the reserve only at top-up B/(8K); 50% and 75% are identical at B/(4K); base-quiet drops to 89–90% at 75%. No reserve is best for both: confirmed |
| E7 | Confirmed | Overshoot from the partition exactly 0 in every case that ends before exhaustion |
| E8 | **Partly refuted** | Late start $2.61 (25% of `B`), above the expected $1–2 and at the bound; to the end $5.12 (50% of `B`), as expected |
| E9 | **Partly refuted** | Optimistic 0.04 s and Central ≤ 3.7 s as expected; Hierarchical 4 of 812 runs above 32 s (up to 42 s), because the metric includes waiting for demand |
| E10 | Confirmed | Peak held $0.28 (2.7% of `B`), cleared 0.74 s after heal; no lost-reply reservations |
| E11 | **Partly refuted** | 0.5 s gives 27% more denials than 2 s; 10 s gives 47%, not a third; recovery +0.9 s, not up to +10 s |
| E12 | Confirmed | Section 6 |
| E13 | Confirmed | Section 7 |

Details and reasons are in `expected-vs-actual.md`. Two of the corrections matter for the conclusions. First, demand did not limit Optimistic's late-start overshoot below its bound: the cut-off sides had enough demand to spend all the money they believed was free. Second, the root reserve's effect on a cut-off busy sub-agent ends once that sub-agent has spent its initial share. From then on it lives on top-ups, whose size matters more than the reserve.

## 6. Formal model

Each result names the strategy it covers. All are checks within bounds, not proofs for every tree and budget.

**Hierarchical (spec 01's model, rerun).** Spec 01's `HierarchicalBudget.tla` never forces a sync between parent and child. A partition of any length, a permanent one, and a lost transfer message are therefore already behaviours of the model, and TLC checked all of them in spec 01. The four spec 01 configurations were rerun unchanged with the same results: 14,056, 337,673 and 6,069,144 distinct states with every invariant holding, and the negative control violated. No new Hierarchical model is needed.

**Optimistic (`OptimisticBudget.tla`, two sub-agents, `B = 4`, `MaxW = 2`).** A sub-agent admits while its own committed total plus its view of the other's stays `≤ B`. While the channel is up it may admit at most `S = 1` call per sync, and a cut stops syncs for good.

| Check | Distinct states | Result |
|---|---|---|
| No cut, `GlobalBudgetSafety` | 3,878 when stopped | violated: Optimistic overshoots even with a healthy channel (8-state trace) |
| No cut, overshoot ≤ 2 | 319,513 | holds; the smallest bound is 2 (0 and 1 violated) |
| Cut, overshoot ≤ 2 | 685 when stopped | violated: 6-state trace reaching `B + 3` |
| Cut, smallest bound | 303,838 | 4 = `B`: twice the no-cut bound, and each sub-agent alone stays within `B` |
| Cut, `CutBound` | 303,838 | holds: committed ≤ `B + 2 + max(0, B − k0)` |

The first version of `CutBound` used the true committed total at the cut. TLC rejected it with a cut that came while both views were stale. What limits the extra overshoot is the budget the sides believe is free, through their views `k0`, not the budget that is truly free. The design was corrected before the simulation ran; E8's numbers did not change.

**Central's settlement outbox (`SettlementOutbox.tla`, one sender, two ids, `B = 2`).** Requests, replies, settlements, releases and acknowledgements may be lost while the link is down and arrive in any order otherwise. The outbox re-sends until acknowledged, and the root applies each id at most once.

| Config | Distinct states | Result |
|---|---|---|
| With tombstones | 50,576 | `AppliedAtMostOnce`, `CommittedSafety`, `GlobalBudgetSafety`, `Conservation`, `NeverReleaseARunningCall`, `ChargedOnlyIfItRan` hold; `Liveness` (everything drains after heal) holds under weak fairness of delivery |
| Without tombstones | 51,688 | every safety property holds; **`Liveness` violated**: a request delivered after its own release reserves `w` for a sender that has given up, and `w` stays held |

The design said a release for an unreserved id changes nothing. TLC showed that this leaks budget whenever a request can be delayed past its timeout. The simulator cannot produce that order, because its latencies are fixed below the timeout, but a real network can. Tombstones were added to the requirements and to both implementations.

## 7. Emulator validation

The partition is injected in the client: all ledgers live in one local AWS Emulator (1.0.1302). While a sub-agent is cut off, its `PartitionedLedger` fails every operation on the root's ledger with a synthetic timeout and does not send it. Operations on its own ledger, and every other sub-agent's operations, pass.

**Keyed settlement.** Reserve, settle and release are now DynamoDB transactions. A reserve also writes the item `res#<id>`, and fails if the tombstone `tomb#<id>` exists. A settle or release deletes `res#<id>` on the condition that it exists. A release with no reservation writes `tomb#<id>`, in a transaction that checks `res#<id>` is still absent.

| Test | Result |
|---|---|
| Keyed operations (7 checks) | A second settle or release applies nothing; a release before its reserve leaves a tombstone that denies the reserve; reusing an open id is refused; 20 concurrent reserve/release pairs leave nothing reserved |
| Fault layer and outbox (4 unit tests, 1 emulator check) | While cut, all 7 operation kinds on the root fail unsent; after heal a flush applies each entry once and a re-send applies nothing |
| Central, 3 × 3 concurrent workers, one sub-agent cut for 3 rounds starting mid-call | 0 Converse calls from the cut-off side while cut; the 3 settlements of calls in flight at the cut were applied once after heal; a second flush applied nothing; 47 calls sent = 47 reservations; within `B`, conserved, nothing left reserved |
| Hierarchical, same setup | The cut-off sub-agent made 5 calls on its own ledger, whose total did not change; its top-ups were blocked unsent, then resumed after heal, each applied once although sent twice |
| Central and Hierarchical, the simulation's team of 10 × 5 workers with 3 sub-agents cut off | The same checks hold. Central: 0 calls from the cut-off side while cut, the 15 settlements of calls in flight applied once after heal, 266 calls sent = 266 reservations. Hierarchical: 24 calls on the cut-off sub-agents' own ledgers, whose totals did not change; every top-up after heal reached the root and was answered |
| Strands orchestrator + 3 sub-agents as tools, sub-agents topping up from the orchestrator's ledger, one cut for 15 of 35 rounds | While cut: 6 model calls on its own ledger, then 9 denials instead of overspending, 13 top-ups blocked; after heal: 5 top-ups. No overshoot; model calls sent = reservations for every agent |

Spec 01's emulator tests pass unchanged. In the 20 concurrent pairs the reserve always landed first, so the collision of a late reserve with its release relies on serializable transactions and on the TLC model. Client-side injection also never produces a lost reply after a reservation, because a blocked request is not sent. Every Central release found no reservation and wrote a tombstone.

These are checks of correctness, not of scale. One cut-off sub-agent next to healthy ones is enough to break any of them, so the 3 × 3 team covers them; the 10 × 5 runs confirm them at the simulation's team size. The sizes of the effects come from the simulation, and each emulator test is one run. What this method tests is the protocol's reaction to a missing reply: unavailability, the outbox, re-sent settlements and top-ups, and applying each at most once. It does not test the network, its latency, a request that reaches DynamoDB but whose reply is lost, or DynamoDB's own availability.

## 8. Threats to validity

- **Spec 01's synthetic workload,** with its illustrative prices and no spawn cost.
- **Clean partitions only.** Links fail in both directions at once, start and end sharply, and do not flap. One-way and partial loss are out of scope.
- **Fixed latencies below the timeout.** In the simulator a message is either delivered on time or lost. A request delayed past its timeout, the case that needs tombstones, appears only in the TLC model.
- **Nodes stay alive.** A cut-off sub-agent keeps its money and eventually returns. Revoking a cut-off sub-agent's share, or reclaiming a crashed one's, is spec 03.
- **One measurement window per case.** Every case has a single partition, and the window metrics assume that.
- **Recovery for Hierarchical is defined as the first top-up after heal,** which mixes protocol delay with waiting for demand.
- **Small formal models.** Two sub-agents and `B = 4` for Optimistic; one sender and two ids for the outbox.
- **Client-side fault injection** on the emulator, with synthetic token counts and a scripted orchestrator.
- **Emulator tests ran once each,** with at most 50 workers. A write that loses to a concurrent DynamoDB transaction on the same item is retried by the ledger, but the emulator produced no such conflict, so that path is untested, and DynamoDB under load is not measured.

## 9. Reproduce

Toolchain: Rust 1.99.1, OpenJDK 21.0.13 with TLC2 2026.12.16, AWS Emulator 1.0.1302, `strands` 0.1.0 (pinned).

```sh
# Simulation: results.csv, summary.md, viz-data.json and trace.json in this folder (30 seeds, < 1 s)
cargo run --release -p budget-sim -- --study 02

# Spec 01's results are unchanged (compares with a committed fingerprint)
cargo test --release -p budget-sim spec01_results_are_unchanged -- --ignored

# Formal models (commands, bounds and traces in formal/02-partition/README.md)
cd formal/02-partition
sh rerun-spec01.sh
sh find-bound.sh
timeout 120 java -cp "$TLA2TOOLS" tlc2.TLC -config cut-bound.cfg -deadlock -workers auto MCOptimisticBudget.tla
timeout 900 java -Xmx8g -cp "$TLA2TOOLS" tlc2.TLC -config outbox.cfg -deadlock -workers auto SettlementOutbox.tla

# Emulator and Strands validation (starts its own emulator; needs aws-emulator and curl)
cargo test -p emulator-validation --test partition
cargo test -p emulator-validation --test strands_partition
```

Details: `summary.md` (all metrics), `expected-vs-actual.md` (verdicts), `emulator-notes.md` (emulator runs), `formal/02-partition/README.md` (models, bounds and traces).
