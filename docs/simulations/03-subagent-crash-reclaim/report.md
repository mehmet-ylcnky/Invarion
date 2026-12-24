# What happens to a shared budget when an agent crashes?

**Spec 03: sub-agent crash and reclaim.** Technical white paper, Invarion project, December 2026.

## Summary

Specs 01 and 02 kept every agent alive. This study lets sub-agents crash while they hold part of the team's dollar budget `B`, and asks three questions. How much money is stranded with a crashed sub-agent, and for how long? How much of it can the root take back, and what is that worth? Can taking it back be made safe when the root is wrong, and the sub-agent it gave up on is still alive? It uses spec 01's four strategies, workload and seeds, and every crash run is compared with the same run without the crash. The evidence is TLA+ models checked with TLC, a deterministic simulation (22 cases, 30 seeds), and ledger and agent code against a local AWS Emulator.

The reclaim protocol: sub-agents send a heartbeat every 5 s, and the root suspects one it has not heard from for 30 s. It then revokes the sub-agent's ledger. In one step, the ledger moves to a new **epoch**, sends its available balance back, and from then on refuses requests from the old incarnation. Calls still open are charged at their worst case.

Findings:

1. **The hard strategies stay within budget.** Central, static quotas and hierarchical delegation never exceeded `B` in any of their 1,980 runs (22 cases × 30 seeds × 3 strategies). With epochs, no call was ever admitted for a revoked incarnation.
2. **Without a reclaim protocol, a crash strands the crashed sub-agents' whole share.** With the three quietest sub-agents crashed at 120 s, static quotas strand $2.92 (28% of `B`) for the rest of the run, and utilization falls from 0.77 to 0.65. Hierarchical without detection loses 11 points the same way.
3. **Reclaim gets the money back in 26 s and turns a loss into a gain for Hierarchical.** It recovers the $1.38 the quiet sub-agents held, and utilization rises from 0.96 to 0.98: the reclaimed money goes to the busy sub-agents, which needed it. Stranded money × time is 63 × smaller than static quotas'.
4. **Central strands almost nothing,** only the crashed workers' calls in flight ($0.28 with the busiest crashed). Charging them at worst case overcharges by about 21% of that.
5. **Epochs protect who may spend, not the total.** TLC and the simulator agree: revoking a live sub-agent keeps every budget invariant with or without epochs. Without epochs, though, the old incarnation spends money meant for its replacement: 55 calls per run for Hierarchical and 180 for Central after spec 02's partition.
6. **TLC found two missing rules.** Money that reaches a ledger after its revocation stayed there for good. The root must stop sending money to a revoked sub-agent, and the revoked ledger must pass on anything that still arrives.
7. **The protocol works on DynamoDB and from Strands agents.** A revocation sent twice moved the money once, the revoked incarnation sent no model call, and a Strands orchestrator reused a killed sub-agent's money with no overshoot.

So a crash is cheap for Central, expensive for static quotas, and worth reclaiming for Hierarchical. A timeout-based detector will sometimes revoke a live sub-agent; epochs make that safe for authority, and the budget is safe either way.

## 1. Theory

**What a crash strands.** At the crash a sub-agent holds two kinds of money:
- its **available balance**, which nobody else can spend until the root takes it back;
- its **open reservations**, the worst cases of calls in flight. Those calls may or may not have reached the provider, so their cost is unknown.

| Strategy | Stranded at the crash | What reclaim can do |
|---|---|---|
| Central | the crashed workers' open reservations at the root | charge them at `w` on suspicion; nothing else is stranded |
| Static quota | the sub-agent's whole remaining share, plus its open reservations | nothing: there is no protocol to take a share back |
| Hierarchical | its available balance, plus its open reservations | take the balance back on suspicion; charge the reservations at `w` |
| Optimistic | no money, but the others keep counting its last reported total, including reservations that never settle | nothing to take back; the headroom stays lost |

**Why a timeout is not enough for safety.** The root cannot tell a crashed sub-agent from a slow or cut-off one, so a revocation based on a timeout will sometimes hit a live sub-agent. Reclaim is safe only if, once the root has taken a ledger's money back and possibly given it to someone else, the old incarnation can no longer spend from that ledger. Epochs do that. Every request carries the epoch of the incarnation that sent it, a revocation moves the ledger to the next epoch in the same step that takes the money, and the ledger admits only requests of its current epoch (`NoStaleAdmit`).

**Why epochs are not needed for the budget.** The ledger holds the money, not the agent. A revocation empties the ledger's available balance atomically, so whatever the old incarnation still does, it can spend only what the ledger still holds. The budget invariants therefore hold with or without epochs. What epochs prevent is spending by the wrong agent. Once the root has refilled the ledger for a replacement, a falsely revoked incarnation could spend the replacement's money, and two incarnations would do the same work. No bound breaks, but budget is wasted.

**Where the ledger sits.** As in spec 02, a sub-agent's ledger is on the sub-agent's side of any partition, durable, and outlives the sub-agent's process. After a real crash the link is up, so the revocation reaches the ledger within one round trip. After a false suspicion caused by a partition, the revocation waits in the root's outbox until heal, and the cut-off incarnation keeps spending its own balance meanwhile, which is safe.

**Charging calls in flight at worst case.** A call that did run costs at most `w`, so charging `w` keeps both the ledger's bound and the provider's bill. The price is an overcharge of `w − a` per call. Recovering it needs the real usage, which is spec 05.

## 2. Purpose

For crashes of sub-agents that hold budget, establish:

1. how much money each strategy strands, and for how long;
2. how much of it reclaim recovers, and what that is worth in utilization and fairness;
3. that the hard strategies stay within `B` and conserve money through crashes and revocations;
4. what false suspicions cost, and that epochs prevent stale admissions and duplicate work;
5. how the detection timeout and the root reserve trade reclaim speed against false suspicions and stranded money.

## 3. Methodology

**Three kinds of evidence**, kept apart throughout:

| Evidence | Covers | Does not cover |
|---|---|---|
| TLA+ models, checked with TLC | Hierarchical with crash, revocation at any time, replacement and epochs (three-node tree); specs 01's and 02's models rerun | Central, Static quota, Optimistic; larger trees and budgets; time |
| Deterministic simulation (Rust, std only) | All four strategies, spec 01's workload, heartbeats and a timeout detector, 22 cases × 30 seeds, each paired with the same run without the crash | Real traces; crashes of the root or of a ledger; detectors other than a fixed timeout |
| AWS Emulator + Strands | DynamoDB ledger with epochs and revocation as one transaction, concurrent workers with Converse calls, real agent code | Detection; a process dying in the middle of a transaction; DynamoDB under load |

**Crash model.** Crash-stop: at the crash time the sub-agent and all its workers stop for good. Their open calls never settle, and they send nothing more, including heartbeats. The sub-agent's ledger is durable and keeps its state.

**Detection.** Every sub-agent sends a heartbeat every 5 s, unless it sent another message in that period. The root suspects a sub-agent it has not heard from for `T_detect` (30 s by default). A timeout must exceed the heartbeat period plus a round trip, or idle sub-agents would be suspected while alive, so the sweep starts at 10 s.

**Revocation.** The root sends the revocation through its outbox, re-sending until acknowledged. At the ledger, in one step: the epoch moves on, the available balance goes back to the root, and the old epoch's open reservations are charged at `w`. Central's reservations sit at the root, which charges them there. Until the acknowledgement arrives, the money is counted as in flight. Two rules, found by TLC (section 6), apply while a sub-agent is revoked and not replaced: the root sends it no money, and money that still reaches its ledger is passed back. A replacement, where a case has one, starts 10 s after the revocation is applied, with the next epoch; its workers continue the crashed workers' request streams. Static quota has no reclaim, and Optimistic keeps counting the crashed sub-agent's last total.

**Workload, budget and strategies** are spec 01's: K = 10 sub-agents × M = 5 workers, skewed or uniform demand, L = 20 ms one-way, 900 s, `B = floor(D · 2/3)`. The Hierarchical root keeps 50%.

**Protocol.** The base cases crash three sub-agents at 120 s with no replacement: the busiest (ranks 1–3) and the quietest (ranks 8–10) under skew, and ranks 1–3 under uniform demand. The sweeps crash the **quietest** by default. The busiest three are 66% of the demand, so crashing them leaves demand below `B`, and a lower utilization would show lost demand, not stranded money. One-parameter-at-a-time sweeps around the quietest case vary:
- crash time: 120, 450, 750 s;
- number crashed: 1, 3, 5;
- `T_detect`: 10, 30, 120 s;
- Hierarchical root reserve: 25, 50, 75%, with the busiest and the quietest crashed;
- detection off (no reclaim at all).

Two more cases: the busiest crashed and replaced after 10 s, and a **false suspicion**: spec 02's base partition (ranks 1–3 cut off from 120 s to 420 s) with detection on, a replacement after 10 s, and epochs on or off. Results are mean ± two-sided 95% Student's t intervals over 30 seeds.

**Metrics** (spec 01's, plus R5):
- **stranded money:** money no live agent can spend, that is, a crashed sub-agent's ledger and revoked money on its way back. Its timeline every 10 s, its peak, and its integral over time in $·s;
- **reclaim time,** from the crash to the money being back at the root, split into detection and transfer;
- **charged at worst case,** and the excess `Σ (w − a)` of those calls;
- **false suspicions, stale admissions** (calls admitted for a revoked incarnation) and **stale denials;**
- heartbeat, revocation and return messages;
- utilization and fairness shortfall, against the paired run.

**Safety checks.** For Central, Static quota and Hierarchical the simulator asserts `committed ≤ B`, `avail ≥ 0` and conservation after every event, with money in revocation and return messages counted as in flight. With epochs on, it also asserts that no call is admitted for a stale epoch. Spec 01's results are checked unchanged against a committed fingerprint, and spec 02's against a second one.

## 4. Expected results (fixed before running)

Estimates use spec 02's numbers for seed means at 120 s (base partition window start): B ≈ $10.26 skewed. Holdings at 120 s:

| Holder at 120 s | Busiest 3 (ranks 1–3) | Quietest 3 (ranks 8–10) |
|---|---|---|
| Hierarchical, available | $0.73 | $1.34 |
| Static quota, available | $1.66 | $2.88 |
| Central, open reservations | ≈ $0.27 (6 calls) | ≈ $0.03 (1 call) |

| ID | Expectation |
|---|---|
| E1 | Central, StaticQuota and Hierarchical never exceed `B` and conserve money in every crash case (asserted). With epochs, no stale admission in any run. |
| E2 | Static quota strands the crashed sub-agents' whole remaining share until the end: $2.88 (28% of B) when the quietest crash at 120 s. Utilization falls by the part of it the quiet sub-agents would have spent, about $1.1 (11 points, 0.77 → ≈ 0.66). The other sub-agents keep being denied while that money sits unused. |
| E3 | Central strands only the open reservations: ≈ $0.27 (busiest) and ≈ $0.03 (quietest), charged at worst case 25–30 s after the crash. The overcharge is about a third of that: ≈ $0.09 and ≈ $0.01. With the quietest crashed, utilization stays ≥ 0.99. With the busiest crashed, demand falls below B and utilization drops to about 0.65–0.75, from lost demand, not from stranding. |
| E4 | Hierarchical reclaims the available balance 25–30 s after the crash (T_detect after the last heartbeat, plus one round trip). Peak stranded with the quietest crashed is ≈ $1.37, about 13% of B, for about 30 s. Utilization with the quietest crashed is at least that of the uncrashed run (0.946), possibly higher: in the uncrashed run part of the quiet sub-agents' money is never spent, and reclaim returns it to the root, which tops up the busy ones. |
| E5 | Stranded money × time (the integral) is at least 20 × smaller for Hierarchical than for Static quota with the quietest crashed: about $1.37 × 30 s against $2.88 × 780 s. |
| E6 | Detection timeout: reclaim time grows with `T_detect` (≈ 10, 30 and 120 s), and the stranded integral grows with it. No false suspicion occurs without a partition at any of the three timeouts, because every sub-agent sends at least every 5 s. |
| E7 | Root reserve: with the quietest crashed, Hierarchical strands more at a 25% reserve (larger shares) than at 75%, but reclaims all of it, so its utilization is ordered as in spec 01 (25% < 50% < 75%). |
| E8 | Crash time: crashing the quietest at 450 s or 750 s strands less (they have spent more of their share), and the effect on utilization shrinks for every strategy. At 750 s, after the budget has run out (≈ 590 s), reclaim changes nothing. |
| E9 | Replacement (busiest crashed, replaced after 10 s): the replacement's workers resume the crashed request streams, so demand returns. Utilization returns close to the uncrashed run for Central and Hierarchical. The calls in flight at the crash are charged at `w` and some are repeated by the replacement, which shows in the excess charged. |
| E10 | False suspicion (spec 02 base partition, `T_detect` 30 s, replacement after the revocation is applied):<ul><li>During the cut nothing changes against spec 02: the revocation cannot reach the cut-off ledgers, which keep spending their balance (Hierarchical liveness ≈ 22%).</li><li>At heal the revocations are applied and the replacements start 10 s later.</li><li>**With epochs:** 0 stale admissions. The old incarnations' first requests after heal are stale denials and those workers stop.</li><li>**Without epochs:** the old incarnations keep admitting calls on the replacements' ledgers (Hierarchical) or at the root (Central). Stale admissions and duplicate calls are > 0, of the order of the old workers' call rate (busy sub-agents: ≈ 0.4 calls/s for the three) times the rest of the run before exhaustion, which is tens to hundreds of calls. Budget safety holds in both variants.</li></ul> |
| E11 | Optimistic: no money is stranded, but the crashed sub-agents' last reported totals stay in the others' views. That costs headroom equal to their open reservations at the crash (≈ $0.27 busiest), which is never spent. Overshoot is unchanged against the uncrashed run, within the interval. |
| E12 | TLC: `reclaim.cfg` holds; `reclaim-noepoch.cfg` keeps every budget invariant but violates `NoStaleAdmit`, with a short trace (revoke, refill, stale reserve); `ReclaimLiveness` holds. The regression reruns of specs 01 and 02 give their recorded results. |
| E13 | Emulator: every check of 3.4 passes at both team sizes; a revocation sent twice moves the money once; no Converse call is sent for a stale epoch. |

(Section 3.4 of the design is the emulator test plan; section 7 here.)

## 5. Actual results

Simulation only. The formal results are in section 6 and the emulator results in section 7.

### 5.1 Base cases (skewed, three crashed at 120 s, no replacement, B ≈ $10.26)

**The three quietest crash (ranks 8–10).** Demand stays above `B`, so stranded money shows up as lost utilization.

| Metric | Central | Static quota | Hierarchical | Optimistic |
|---|---|---|---|---|
| Peak stranded | $0.03 (0.3% of B) | $2.92 (28.4%) | $1.38 (13.4%) | $0.03 |
| Stranded money × time | $0.8·s | $2,274·s | $35.8·s | $25·s |
| Detection / money back at the root | 26 / 26 s | – | 26 / 26.04 s | – |
| Charged at worst case (excess) | $0.032 ($0.005) | – | $0.032 ($0.005) | – |
| Utilization (change against the paired run) | 0.998 (0) | 0.648 (−0.123) | **0.980 (+0.021)** | 0.996 (−0.003) |
| Fairness shortfall change | +$0.56 | +$1.26 | +$0.82 | +$0.60 |
| Overshoot | 0 | 0 | 0 | $0.006 (paired: $0.007) |

Static quota's crashed shares are never spent: the busiest sub-agent waits 716 s for money on average while $2.92 sits unused. Hierarchical's three quiet sub-agents held $1.38 at the crash. 26 s later it was back at the root, which had money to top up the busy sub-agents again. Without the crash those quiet sub-agents never spend most of their share (spec 01's stranding), so the crash plus reclaim leaves Hierarchical better off than no crash at all. Every fairness shortfall rises, because the crashed sub-agents' own demand goes unserved.

**The three busiest crash (ranks 1–3).** Two thirds of the demand disappears with them, and no strategy can spend `B` any more.

| Metric | Central | Static quota | Hierarchical | Optimistic |
|---|---|---|---|---|
| Peak stranded | $0.28 (2.7%) | $1.94 (18.9%) | $1.01 (9.9%) | $0.28 |
| Stranded money × time | $7.3·s | $1,511·s | $26.4·s | $219·s |
| Charged at worst case (excess) | $0.28 ($0.06) | – | $0.28 ($0.06) | – |
| Utilization (change) | 0.665 (−0.333) | 0.589 (−0.182) | 0.665 (−0.294) | 0.638 (−0.361) |

Utilization falls by a third for every strategy because the demand is gone, not because money is stuck. Optimistic's $0.28 is headroom: the crashed sub-agents' open reservations stay in the others' views to the end, which is why its integral is large.

**Uniform demand** (B ≈ $33.78, ranks 1–3 crashed): Static quota strands $8.34 (24.7% of `B`) and loses 24 points of utilization; Hierarchical strands $3.27 for 26 s and ends at 0.995 (+0.002); Central at 0.999.

### 5.2 Sweeps (quietest crashed unless stated)

| Sweep | Static quota | Hierarchical | Central |
|---|---|---|---|
| No detection (no reclaim) | as with reclaim: it has none | **utilization 0.848 (−0.111)**, $1,073·s stranded | utilization 0.995 (−0.003): the open reservations stay held |
| `T_detect` 10 / 30 / 120 s | unchanged | money back after 6 / 26 / 116 s; $8.3 / $35.8 / $160·s; utilization 0.980 in all three | 6 / 26 / 116 s; utilization unchanged |
| Crash at 120 / 450 / 750 s | strands $2.92 / $2.41 / $1.91; utilization −12.3 / −7.3 / −2.5 points | strands $1.38 / $0.88 / $0.41; utilization +2.1 / +2.3 / +1.6 points | strands $0.03 / $0.06 / 0 |
| 1 / 3 / 5 crashed | strands $0.96 / $2.92 / $4.79; utilization 0.72 / 0.65 / 0.52 | strands $0.44 / $1.38 / $2.22; utilization 0.963 / 0.980 / 0.987 | utilization 0.998 throughout |
| Root reserve 25 / 50 / 75% | – | strands $2.15 / $1.38 / $0.67; utilization 0.970 / 0.980 / 0.980; change +8.6 / +2.1 / +1.8 points | – |
| Busiest crashed, replaced after 10 s | 0.589: no replacement for a quota | 0.959 (change −0.0002) | 0.998 (change +0.0003) |

No false suspicion occurred without a partition, at any timeout: suspicions equal the number of crashed sub-agents in every run. Detection takes `T_detect` minus 4 s: the crashed sub-agents' last heartbeat reaches the root at 115.02 s, and the detector, which checks once a second, suspects them at the first whole second `T_detect` after it (146 s for 30 s).

**False suspicion** (busiest cut off 120–420 s, `T_detect` 30 s, replacement after 10 s):

| | Hierarchical, epochs on | Hierarchical, epochs off | Central, epochs on | Central, epochs off |
|---|---|---|---|---|
| False suspicions | 3 | 3 | 21 | 21 |
| Stale admissions | **0** | 54.8 ± 2.0 | **0** | 180.3 ± 5.0 |
| Stale denials | 15 | 0 | 105 | 0 |
| Utilization (change) | 0.946 (+0.001) | 0.956 (+0.010) | 0.998 (0) | 0.998 (0) |
| Fairness shortfall change | −$0.01 | +$0.21 | +$0.01 | +$1.61 |
| Overshoot | 0 | 0 | 0 | 0 |

Hierarchical behaves as expected: the revocations wait in the root's outbox until the heal, the old incarnations keep spending their own balances, and after heal each old worker's first request is a stale denial (15, one per worker). Central differs. Its revocation is applied at the root at once, 26 s into the cut, so each replacement starts while still cut off, is suspected 30 s later, and so on: 7 suspicions per sub-agent. Without epochs, old and new incarnations then work side by side after heal, and the fairness shortfall grows by $1.61. In every variant the budget holds.

### 5.3 Expected vs actual

| ID | Verdict | Evidence |
|---|---|---|
| E1 | Confirmed | No overshoot and no assertion in 22 × 30 runs per hard strategy; 0 stale admissions with epochs |
| E2 | Confirmed | $2.92 stranded (28.4% of `B`); utilization 0.771 → 0.648 (−12.3 points, ≈ −11 expected) |
| E3 | Confirmed, overcharge lower | $0.28 busiest, $0.03 quietest, charged 26 s after the crash; excess 21% and 17% of the charge, not a third |
| E4 | Confirmed | Money back after 26.04 s; peak $1.38 (13.4%); utilization 0.959 → 0.980 |
| E5 | Confirmed | 63 × smaller ($35.8·s against $2,274·s) |
| E6 | Confirmed, times 4 s shorter | 6, 26, 116 s; no false suspicion without a partition |
| E7 | **Partly refuted** | Stranding falls with the reserve as expected, but utilization is 0.970, 0.980, 0.980: 50% and 75% tie |
| E8 | **Partly refuted** | Later crashes strand less, but at 750 s Hierarchical still gains 1.6 points: its budget never runs out, so reclaimed money is still spent |
| E9 | Confirmed | Utilization back to the paired run's for Central and Hierarchical; $0.06 excess on the calls the replacements redo |
| E10 | **Partly refuted** | Hierarchical as expected (0 / 54.8 stale admissions). Central's immediate revocation makes replacements churn during the cut: 21 suspicions, 180 stale admissions without epochs |
| E11 | Confirmed | $0.28 of headroom lost with the busiest crashed; overshoot unchanged |
| E12 | Confirmed, with a correction | Section 6 |
| E13 | Confirmed | Section 7 |

Details and reasons are in `expected-vs-actual.md`. Two corrections matter for the conclusions. First, reclaim is worth more to Hierarchical than to recover from the crash: it returns money the quiet sub-agents would never have spent, so it fixes part of the stranding spec 01 measured. Second, a timeout detector cannot tell a cut-off sub-agent from a crashed one, and where the revocation takes effect at once (Central), replacing a cut-off sub-agent repeats until the heal.

## 6. Formal model

Each result names the strategy it covers. All are checks within bounds, not proofs for every tree and budget.

**Regression.** The 10 configurations of specs 01 and 02 were rerun unchanged. Each passing one gave the same distinct states and depth, and each failing one violated the same property.

**Hierarchical with crash and reclaim (`ReclaimBudget.tla`, tree r → a → c, `B = 2`, `MaxW = 2`, one revocation per node).** Spec 01's model plus epochs at each ledger, `Crash`, `Revoke` enabled at any time (so it covers a real crash and a false suspicion), and `Restart` for a replacement. A ghost flag records any admission for an epoch that is no longer current.

| Config | Distinct states | Result |
|---|---|---|
| `reclaim`, epochs on | 956,696 | every invariant holds: `HierarchySafety`, `CommittedSafety`, `GlobalBudgetSafety`, `Conservation`, `NoStaleAdmit` |
| `reclaim-noepoch-budget`, epochs off | 1,563,544 | every budget invariant holds |
| `reclaim-noepoch`, epochs off | 1,768 when stopped | **`NoStaleAdmit` violated**: 6-state trace |
| `reclaim-live`, two reclaim rules on | 15,392 | `ReclaimLiveness` holds: a dead child's money always gets back to its parent |
| `reclaim-live-noforward`, rules off | 18,368 | **`ReclaimLiveness` violated**: 15-state trace |

The `reclaim-noepoch` trace: the root delegates 1 to `a`; it revokes `a` before the money arrives, although `a` is alive; a replacement starts; the money arrives for the replacement; the old incarnation reserves it. With epochs, that reservation is refused. Nothing in the budget invariants depends on it.

**Correction.** The first model let money that was on its way to a node when it was revoked land in the revoked ledger, where only a replacement could use it. The negative control shows the end state: `a` is revoked and dead, the root delegates 2 to it anyway, and 1 stays available at `a` for good. The design had no rule for this. Two were added to the model, the design and the simulator: while a sub-agent is revoked and not replaced, the root sends it nothing, and its ledger passes on anything that still arrives.

Central, Static quota and Optimistic have no crash model. Central's revocation fences an epoch and charges open reservations by reservation id; that a charge by id applies at most once is a property of spec 02's outbox model, not checked again here.

## 7. Emulator validation

All ledgers live in one local AWS Emulator (1.0.1302). Ledger items carry an `epoch` attribute (missing means 0, so specs 01's and 02's items are unchanged). A reservation is a DynamoDB transaction conditional on the request's epoch being the ledger's; for Central, a ConditionCheck on the sub-agent's own item fences the reservation at the root. A revocation is one `TransactWriteItems`: the child moves to the next epoch with `avail = 0`, on the condition that it holds the epoch and the balance just read, and the parent gets the balance.

| Test | Result |
|---|---|
| Ledger operations (2 checks) | A revocation sent twice applies once; a stale request is refused; a top-up into the revoked epoch is refused; the replacement is topped up and reserves; an open reservation is charged once and its late settlement applies nothing |
| Crash, Central and Hierarchical, 3 × 3 and 10 × 5 workers, 1 or 3 sub-agents crashed between their model calls and their settlements | Each revocation moved the money once although sent twice (Hierarchical: 2,982 and 12,276 µ$); the 3 or 15 calls in flight were charged at `w` once; within `B`, conserved, nothing left reserved; Converse calls sent = reservations; the crashed ledgers hold nothing at the end |
| False suspicion, same setup, the revoked workers keep running and a replacement starts | The old incarnation's 21 or 135 requests were refused as stale and sent no Converse call; its late settlements applied nothing; every call at the victims after the revocation came from the replacement; the same budget checks hold |
| Strands orchestrator + 3 sub-agents as tools, one killed after round 3 | The orchestrator revoked it (twice) and got 5,155 µ$ back, which it then spent; a top-up to the revoked ledger was refused; the killed sub-agent sent nothing after the kill; no overshoot; model calls sent = reservations for every agent |

Specs 01's and 02's emulator tests pass unchanged. One deviation from the design's wording: the design says a late settlement of an old-epoch call "is still applied once". With charging at worst case on revocation, the call is charged once, at `w`, when the root revokes, and the late settlement of the same reservation id applies nothing.

These are checks of correctness, not of scale. One crashed sub-agent next to healthy ones is enough to break any of them; the 10 × 5 runs repeat them at the simulation's team size. The controller knows which sub-agents it crashed, so detection is not tested here: the emulator tests the revocation and fencing that follow a detection, right or wrong. The emulator produced no transaction conflict, so the ledger's retry path is still untested.

## 8. Threats to validity

- **Spec 01's synthetic workload,** with its illustrative prices and no spawn cost.
- **Crash-stop only.** A crashed sub-agent never comes back on its own, and the root and the ledgers never crash. A ledger that loses state is excluded by the system model.
- **One detector.** A fixed heartbeat period and timeout; no adaptive or quorum-based detector, and no detector delay beyond the timeout.
- **Crashes at fixed times and ranks.** Every case crashes a fixed set at one time; crashes spread over the run, or correlated with load, are not studied.
- **Worst-case charging.** Calls in flight are charged at `w`. A real system would learn the actual cost later from the provider (spec 05).
- **Replacements resume the crashed request streams.** That models a supervisor restarting the same work; a team that drops the work would see the busiest-crash case's lost demand.
- **Small formal model** (three nodes, `B = 2`, one revocation per node), Hierarchical only.
- **Emulator tests ran once each,** with at most 50 workers, round-based, on one local emulator; no real network faults, and no measurement of DynamoDB under load.

## 9. Reproduce

Toolchain: Rust 1.99.1, OpenJDK 21.0.13 with TLC2 2026.12.16, AWS Emulator 1.0.1302, `strands` 0.1.0 (pinned).

```sh
# Simulation: results.csv, summary.md, viz-data.json and trace.json in this folder (30 seeds, < 1 s)
cargo run --release -p budget-sim -- --study 03

# Specs 01's and 02's results are unchanged (compare with committed fingerprints)
cargo test --release -p budget-sim -- --ignored

# Formal models (commands, bounds and traces in formal/03-reclaim/README.md)
cd formal/03-reclaim
TLA2TOOLS=~/tools/tla2tools.jar sh rerun-regression.sh
timeout 900 java -Xmx8g -cp "$TLA2TOOLS" tlc2.TLC -config reclaim.cfg -deadlock -workers auto MCReclaimBudget.tla
timeout 900 java -Xmx8g -cp "$TLA2TOOLS" tlc2.TLC -config reclaim-noepoch.cfg -deadlock -workers auto MCReclaimBudget.tla
timeout 900 java -Xmx8g -cp "$TLA2TOOLS" tlc2.TLC -config reclaim-live.cfg -deadlock -workers auto MCReclaimBudget.tla

# Emulator and Strands validation (starts its own emulator; needs aws-emulator and curl)
cargo test -p emulator-validation --test reclaim
cargo test -p emulator-validation --test strands_reclaim
```

Details: `summary.md` (all metrics), `expected-vs-actual.md` (verdicts), `emulator-notes.md` (emulator runs), `formal/03-reclaim/README.md` (models, bounds and traces).
