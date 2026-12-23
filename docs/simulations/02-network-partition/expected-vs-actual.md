# Spec 02: expected vs actual results (task C2)

Source: `summary.md` and `results.csv` in this folder, 30 seeds, git commit 7526891. Values are mean ± 95% Student's t half-width. Every run is compared with the same scenario and seed without the partition ("paired run"). Expectations are design section 5. E12 is from Phase A (`formal/02-partition/README.md`); E13 comes after Phase D.

## Summary

| ID | Topic | Verdict |
|---|---|---|
| E1 | Hard strategies safe, outboxes and grants drain | **Confirmed** |
| E2 | Static quota unaffected | **Confirmed** |
| E3 | Central admits nothing on the cut-off side | **Confirmed** |
| E4 | Central utilization unchanged; exhaustion later | **Confirmed, numbers lower** |
| E5 | Hierarchical liveness ranges | **Confirmed** |
| E6 | Hierarchical reserve trade-off | **Partly refuted** |
| E7 | Optimistic overshoot unchanged when the partition ends before exhaustion | **Confirmed** |
| E8 | Optimistic overshoot when the partition is open at exhaustion | **Partly refuted** |
| E9 | Recovery times | **Partly refuted** (Hierarchical) |
| E10 | Central held money | **Confirmed** |
| E11 | Timeout sweep | **Partly refuted** |
| E12 | TLC | **Confirmed** (Phase A) |
| E13 | Emulator | pending (Phase D) |

## Evidence

| ID | Verdict | Evidence |
|---|---|---|
| E1 | **Confirmed** | Over 36 cases × 4 strategies × 30 seeds, Central, Static quota and Hierarchical never overshoot. Committed ≤ B, avail ≥ 0 and conservation were asserted after every event and never fired. Nothing is open 60 s after any heal (`undrained_after_heal` = 0 everywhere). In every case that heals, nothing is left reserved, queued or in flight at the end. Held money clears at most 1.0 s after heal (timeout 500 ms, seed 7), within the expected ≈ 2 s. |
| E2 | **Confirmed** | Static quota: no lost messages, and utilization, fairness and overshoot equal the paired run in all 1,080 runs. The unit tests check the whole result for equality on 5 partition shapes. Liveness is 1 wherever it is defined. It is undefined in 14 late-start runs, where the busiest sub-agents have used their quota before 450 s, so the paired run admits nothing in the window either. |
| E3 | **Confirmed** | Central admits 0 calls on the cut-off side during every partition. The root side is unaffected: its liveness is exactly 1.000 in the base cases, and it has no unavailability. Unavailability denials in base-busy: 577 ± 8, about 10% below the estimate of 640, because workers that are in a call or thinking at the cut start retrying later. Base-quiet 261 ± 19, base-uniform 617 ± 3. In the late start the root side admits 2.1 × as many calls in the window as without the partition: the paired run has run out of budget by then, while with the partition money is still free. |
| E4 | **Confirmed, numbers lower** | Utilization stays at 0.998–0.999 in every case that heals, and changes by less than ±0.0003 against the paired run, with every interval including 0. The budget runs out later instead: 769 ± 5 s in base-busy (expected ≈ 800 s) and 665 ± 5 s in the full outage (expected ≈ 710 s), against 587 s without a partition. Fairness shortfall falls in base-busy by $0.87 ± 0.07 (expected to fall). Not predicted: it rises by $2.84 ± 0.08 in base-uniform and by $0.13 ± 0.02 in base-quiet, because the cut-off sub-agents lose their share in the window and no other sub-agent is short. A partition to the end of the run cuts utilization to 0.637 ± 0.008. |
| E5 | **Confirmed** | Hierarchical cut-off liveness (calls admitted in the window, against the paired run): base-busy 22.0% ± 1.4 (expected 10–35%), base-uniform 57.2% ± 0.8 (expected 50–75%), base-quiet 100% (expected ≥ 95%). The cut-off side runs dry: in base-busy it spends 98% of the $0.73 it held at the start ($0.24 per sub-agent, less than the ≈ $0.36 assumed), and in base-uniform 101% (a few calls admitted at the end of the window settle after it). Base-quiet spends 35% of what it held. |
| E6 | **Partly refuted** | Base-busy liveness falls as the reserve rises only for top-up B/(8K): 32% → 18% → 16%. For B/(4K) the 50% and 75% reserves give identical results in all 30 seeds (22%): by 120 s the busiest sub-agents have spent their initial share under both reserves and live on top-ups of the same size, so the reserve no longer matters for them. For B/(2K) it is not monotonic (43%, 27%, 42%). Base-quiet does change at a 75% reserve: 89–90% instead of 100%, because a quiet sub-agent's initial share, B/40 ≈ $0.26, no longer covers its demand in 300 s. Confirmed: no single reserve is best for both, since the 25% reserve gives the highest liveness and the lowest utilization (0.88), and 50–75% give 0.95–0.97 utilization. |
| E7 | **Confirmed** | Optimistic's overshoot attributable to the partition is exactly 0 in every seed of every case where the partition ends before exhaustion: the base cases, the 30–300 s durations, sizes 1–5, the full outage, and the sync and timeout sweeps. Its overshoot equals the paired run's, e.g. $0.007 ± 0.006 in base-busy and $0.055 ± 0.022 in base-uniform, as in spec 01. A lost sync before exhaustion changes nothing, because no admission is near B then. |
| E8 | **Partly refuted** | In every seed of both cases the overshoot starts during the partition. Late start (450–750 s): $2.61 ± 0.07, 25.4% ± 0.7 of B, 47.7 ± 1.3 maximum-cost calls. That is above the expected $1–2 (10–20% of B, 20–35 calls) and at the computed bound of ≈ $2.6–2.7, so demand did not limit it (refuted). Busiest cut off from 120 s to the end: $5.12 ± 0.05, 49.9% ± 0.1 of B, 93.6 ± 0.9 calls, at the top of the expected $4–5 (40–50% of B) and below the ≈ $8 bound (confirmed). The cut-off side admits 2.07 × (late start) and 1.63 × (to the end) as many calls in the window as without the partition. |
| E9 | **Partly refuted** | Optimistic: always 0.04 s, the first sync after heal plus one round trip (expected ≤ 1 s + 2L). Central: mean 0.48 s, at most 3.7 s, with a 10 s timeout (expected ≤ 7 s + 2L). Hierarchical: mean 8.5 s. In base-busy at most 24 s (expected ≤ 32 s). Over all cases 4 of 812 runs take longer, up to 42 s, all with the quietest cut off. The metric counts the first top-up with money after heal. A quiet sub-agent asks for one only when its balance runs low, so this time includes waiting for demand, not only the protocol's delay. In 238 of 1,050 runs that heal there is no top-up after heal at all. The expectation holds for sub-agents that need a top-up at heal, but the metric does not isolate them. |
| E10 | **Confirmed** | Central, base-busy: peak held $0.28 ± 0.03 (2.7% of B; expected ≈ $0.27, 2.6%), all of it from settlements of calls in flight at the cut. There are no lost-reply reservations (0 in every seed): a reply is lost only when the cut starts in the 20 ms after the root decides. Everything is settled 0.74 ± 0.08 s after heal (expected ≤ ≈ 2 s). |
| E11 | **Partly refuted** | A 0.5 s timeout gives the same liveness (0) and recovery (0.30 s against 0.28 s) as 2 s, but 27% more unavailability denials (732 against 577), because each retry cycle is 5.5 s instead of 7 s (7 / 5.5 = 1.27). A 10 s timeout cuts the denials to 273, 47% of the 2 s count. That matches the cycle arithmetic, 7 s / 15 s = 0.47, not "about a third". Recovery becomes 1.2 ± 0.3 s on average, at most 3.7 s, not "up to 10 s" longer: after heal a worker is usually already waiting out its 5 s retry delay, or its pending request is answered at once. |
| E12 | **Confirmed** | See `formal/02-partition/README.md`. Spec 01's four configurations give identical results. `OptimisticBudget` violates `GlobalBudgetSafety` with and without a cut. The smallest overshoot bound is 2 without a cut and 4 (= B) with one. The corrected `CutBound` holds (303,838 states). The outbox model satisfies safety and liveness (50,576 states), and without tombstones liveness fails. |
| E13 | pending | Phase D. |

## Findings not covered by an expectation

- **Utilization hides Central's loss.** Whole-run utilization does not move when the partition heals (E4). Only the window metrics show it: the cut-off side does no work for the whole partition, and in the base cases 39–55% of its attempts over the whole run fail as unavailable.
- **The partition shifts who gets the money.** Under skew with the busiest cut off, Central becomes fairer. Under uniform demand it becomes less fair. The cut-off side's money is spent by the others after heal, or before exhaustion.
- **Optimistic is unaffected until the budget runs out, then much worse.** An overshoot of 25–50% of B, compared with < 1% without a partition, is the main safety result of the simulation.
- **Duplicate cases.** "300 s", "3 cut off", "timeout = 2000 ms" and "reserve 50% / top-up B/(4K)" are the base-busy case, and their results are identical to it, as one-parameter-at-a-time sweeps require.
