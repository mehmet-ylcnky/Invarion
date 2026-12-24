# Spec 03: expected vs actual results (task C2)

Source: `summary.md` and `results.csv` in this folder, 30 seeds, git commit b2c8f8c. Values are mean ± 95% Student's t half-width. Every run is compared with the same scenario and seed without the crash and without reclaim ("paired run"). Expectations are design section 4. E12 is from Phase A (`formal/03-reclaim/README.md`); E13 is from Phase D (`emulator-notes.md`).

## Summary

| ID | Topic | Verdict |
|---|---|---|
| E1 | Hard strategies safe; no stale admission with epochs | **Confirmed** |
| E2 | Static quota strands the whole share | **Confirmed** |
| E3 | Central strands only calls in flight | **Confirmed, overcharge lower** |
| E4 | Hierarchical reclaims in ≈ 30 s | **Confirmed** |
| E5 | Stranded money × time ≥ 20 × smaller with reclaim | **Confirmed** |
| E6 | Detection timeout sweep | **Confirmed, times 4 s shorter** |
| E7 | Root reserve with the quietest crashed | **Partly refuted** |
| E8 | Crash time | **Partly refuted** |
| E9 | Replacement | **Confirmed** |
| E10 | False suspicion, with and without epochs | **Partly refuted** |
| E11 | Optimistic | **Confirmed** |
| E12 | TLC | **Confirmed, with a correction** (Phase A) |
| E13 | Emulator | **Confirmed** (Phase D) |

## Evidence

| ID | Verdict | Evidence |
|---|---|---|
| E1 | **Confirmed** | Over 22 cases × 30 seeds, Central, Static quota and Hierarchical never overshoot; committed ≤ B, avail ≥ 0 and conservation were asserted after every event and never fired. With epochs on, 0 stale admissions in every run. |
| E2 | **Confirmed** | Quietest crash at 120 s: Static quota strands $2.92 ± 0.03, 28.4% of B (expected $2.88, 28%), until the end of the run. Utilization falls from 0.771 to 0.648 ± 0.007, −12.3 points (expected about −11, to ≈ 0.66). Its stranded money × time is $2,274·s. |
| E3 | **Confirmed, overcharge lower** | Central strands only the crashed workers' open reservations: $0.28 ± 0.03 busiest (expected ≈ $0.27) and $0.03 ± 0.01 quietest (expected ≈ $0.03). They are charged at worst case 26 s after the crash (expected 25–30 s). The excess over their real cost is $0.06 (busiest) and $0.005 (quietest), 21% and 17% of what was charged, against the third (≈ $0.09 and ≈ $0.01) expected. With the quietest crashed, utilization is 0.998, unchanged. With the busiest crashed it is 0.665 ± 0.008 (expected 0.65–0.75): demand falls below B. |
| E4 | **Confirmed** | Hierarchical, quietest crashed: the balance is back at the root 26.04 s after the crash (expected 25–30 s: the detection timeout after the last heartbeat, plus one round trip). Peak stranded $1.38 ± 0.03, 13.4% of B (expected ≈ $1.37, 13%). Utilization rises from 0.959 to 0.980 ± 0.003 (+2.1 points; expected "at least the uncrashed run, possibly higher"): the quiet sub-agents' unspent share goes back to the root, which tops up the busy ones. |
| E5 | **Confirmed** | Quietest crashed, stranded money × time: Hierarchical $35.8·s against Static quota's $2,274·s, 63 × smaller (expected ≥ 20 ×). Central: $0.8·s. |
| E6 | **Confirmed, times 4 s shorter** | Detection takes 6, 26 and 116 s for timeouts of 10, 30 and 120 s, every seed (expected ≈ 10, 30, 120 s). The crash at 120 s comes right after a heartbeat sent at 115 s, so suspicion comes `T_detect` after that heartbeat, minus the 5 s since. Stranded money × time grows with the timeout: Hierarchical $8.3, $35.8 and $160·s. There is no false suspicion without a partition at any timeout: suspicions equal the number of crashed sub-agents in every run, and the unit test of 10 and 30 s timeouts with no crash finds none. |
| E7 | **Partly refuted** | Quietest crashed: Hierarchical strands more at a 25% reserve ($2.15) than at 50% ($1.38) and 75% ($0.67), and reclaims all of it (confirmed). But utilization is 0.970, 0.980 and 0.980: 25% < 50% = 75%, not 25% < 50% < 75%. Against the paired runs, the crash raises utilization most at 25% (+8.6 points, from 0.884): there, much of the budget sits in quiet sub-agents' shares, and reclaim returns it to the root. |
| E8 | **Partly refuted** | Crashing the quietest later strands less (confirmed): Static quota $2.92, $2.41, $1.91 at 120, 450, 750 s; Hierarchical $1.38, $0.88, $0.41. The effect on Static quota's utilization shrinks: −12.3, −7.3, −2.5 points (confirmed). But at 750 s reclaim still changes Hierarchical's utilization, +1.6 points (0.959 → 0.976): Hierarchical never reaches global exhaustion (spec 01: money stays in sub-agent ledgers), so the money reclaimed at 776 s is still spent. The expectation assumed the budget had run out for every strategy. |
| E9 | **Confirmed** | Busiest crashed and replaced after 10 s: utilization returns to the paired run's (Central 0.998, change +0.0003 ± 0.0004; Hierarchical 0.959, change −0.0002 ± 0.0008). The calls in flight at the crash are charged at worst case ($0.28, excess $0.06), and the replacements redo them. |
| E10 | **Partly refuted** | **Hierarchical:** 3 false suspicions, the revocations applied at heal, 3 replacements; with epochs 0 stale admissions and 15 stale denials, one per old worker, which then stops (confirmed). Without epochs 54.8 ± 2 stale admissions (expected tens to hundreds), and the budget holds in both variants (confirmed). **Central** behaves differently from the expectation. Its revocation is applied at the root at once, at 146 s, not at heal, so the replacements start 10 s later, still inside the cut. They are cut off too, are suspected again 30 s after they start, and so on, every 40 s until the heal: 21 suspicions and 21 replacements (7 per sub-agent) in every seed. With epochs, 105 stale denials; without, 180 ± 5 stale admissions after heal, when old and new incarnations work in parallel, and the fairness shortfall grows by $1.61. |
| E11 | **Confirmed** | Optimistic holds no money to strand, but the crashed sub-agents' open reservations stay in the others' views: $0.28 of headroom with the busiest crashed (expected ≈ $0.27), $0.03 with the quietest, for the rest of the run. Its overshoot change is within its interval (−$0.007 ± 0.006 busiest, −$0.002 ± 0.007 quietest). |
| E12 | **Confirmed, with a correction** | See `formal/03-reclaim/README.md`. With epochs every invariant holds (956,696 states); without, the budget invariants hold (1,563,544 states) and `NoStaleAdmit` fails in 6 states; `ReclaimLiveness` holds (15,392 states) and fails without the two reclaim rules. The rules were not in the design: TLC showed that money reaching a revoked ledger after the revocation stays there. They were added to the model, the design and the simulator. The regression reruns of specs 01 and 02 give their recorded results. |
| E13 | **Confirmed** | `emulator-notes.md`. Every check of design 3.4 passed for Central and Hierarchical at 3 × 3 and 10 × 5, crash and false suspicion. Each revocation, sent twice, moved the money once (0 µ$ for Central, whose sub-agents hold none; 2,982 to 16,426 µ$ for Hierarchical). The 3 or 15 calls in flight were charged at `w` once. The revoked incarnation's 21 or 135 requests were refused as `StaleEpoch` and sent no Converse call. In the Strands run, the orchestrator revoked the killed sub-agent, got 5,155 µ$ back and spent it, with no overshoot. One wording difference: a late settlement applies nothing, because the call was already charged at `w` at the revocation (Q4). |

## Findings not covered by an expectation

- **Reclaim helps Hierarchical beyond the crash.** With the quietest crashed, Hierarchical uses more of the budget than without any crash, by up to 8.6 points at a 25% reserve: the reclaimed shares go to the root and on to the busy sub-agents. The crash fixes the stranding that study 01 measured.
- **Central churns replacements during a partition.** A detector based on a timeout cannot tell a cut-off sub-agent from a crashed one, and a replacement on the cut-off side is cut off too. Central's revocation, made at the root, is immediate, so it repeats every detection period until the heal.
- **Lost demand is not stranded money.** With the busiest crashed, every strategy loses about a third of its utilization (0.59–0.67) because the demand is gone, not because money is stuck; stranded money is small for Central and Hierarchical.
