# Spec 05: expected vs actual results (task C2)

Source: `summary.md` and `results.csv` in this folder, 30 seeds. Values are mean ± 95% Student's t half-width; "runs" counts the seeds of 30 in which the provider's bill exceeded B. Every run is paired with the same scenario and seed in which every outcome is known ("paired run"); B is set from that run's demand, B ≈ $10.26 skewed. Expectations are design section 4. E12 is from Phase A (`formal/05-outcome/README.md`); E13 from Phase D (`emulator-notes.md`).

## Summary

| ID | Topic | Verdict |
|---|---|---|
| E1 | Worst case and Reconcile keep the bill within B | **Confirmed** |
| E2 | Release overspends by the uncertain calls that ran | **Confirmed** |
| E3 | Worst case's overcharge | **Confirmed** |
| E4 | Reconcile costs almost nothing | **Confirmed** |
| E5 | Release-then-correct and the record delay | **Confirmed, more often** |
| E6 | Reconcile and the record delay | **Confirmed** |
| E7 | A deadline shorter than the record delay | **Confirmed** |
| E8 | Missing records | **Confirmed, smaller** |
| E9 | Share of uncertain calls that ran | **Partly refuted** |
| E10 | Retries | **Confirmed** |
| E11 | Timeout | **Partly refuted** |
| E12 | TLC | **Confirmed, with a correction** |
| E13 | Emulator | **Confirmed** |

## Evidence

| ID | Verdict | Evidence |
|---|---|---|
| E1 | **Confirmed** | In 38 cases × 30 seeds, Worst case and Reconcile (deadline ≥ record delay, no missing record) never let the bill exceed B for the three hard strategies; asserted after every event, with study 01's checks. Every uncertain call was resolved and nothing was left reserved in every run (asserted). |
| E2 | **Confirmed** | Release, Central: bill over B in 30 of 30 runs, by $0.251 ± 0.032 (2.4% of B), against ≈ $0.26 expected; the uncertain calls that ran billed $0.271. At `p` 20%: $1.20 (11.7%, 30 runs; ≈ $1.0 expected). Static quota never over; Hierarchical in 2 of 30 runs, by $0.004 on average. Uniform: Central $0.82, Static quota $0.62, Hierarchical $0.59, every run. |
| E3 | **Confirmed** | Worst case, Central: overcharge $0.501 (≈ $0.53 expected), billed utilization 0.949 (≈ 0.95), 4.9 points below the paired run; at `p` 20% 0.814 (≈ 0.80). Never over. |
| E4 | **Confirmed** | Reconcile, Central: never over; charged = billed (no over- or undercharge); unknown held peak $0.23 (≈ $0.2–0.4); billed utilization 0.998, unchanged against the paired run (0.0000 ± 0.0004). Hierarchical −0.08 points, Static quota +0.4. |
| E5 | **Confirmed, more often** | Release then correct, Central: record delay 60 s: over in 9 of 30 runs, by $0.0045 on average, as expected small. 300 s: $0.094 (≈ $0.1 expected) but in 28 of 30 runs, not a minority. 900 s, after the run: $0.251 in 30 runs, equal to Release, as expected. |
| E6 | **Confirmed** | Reconcile, Central: record delay 10 s 0.998 (no change), 300 s 0.991 (−0.7 points), 900 s 0.949 (−4.9 points, the same as Worst case's 0.949). |
| E7 | **Confirmed** | Record delay 300 s with a 60 s deadline: Reconcile releases first and charges late: $0.080 over in 28 of 30 runs, close to Release-then-correct at 300 s ($0.094). |
| E8 | **Confirmed, smaller** | 10% of records missing: Reconcile over in 14 of 30 runs, by $0.011 on average (≈ $0.03 expected); undercharge $0.025, which is 9% of Release's. Release-then-correct: $0.021, 18 runs. |
| E9 | **Partly refuted** | Release's overshoot grows with the share that ran as expected: $0.039 at 10% (≈ $0.05), $0.459 at 90% (≈ $0.47). But Worst case's overcharge falls **fast**, $0.70 → $0.50 → $0.30 for 10%, 50%, 90% ran, not slowly: a call that never ran is overcharged its whole `w` ($0.044), one that ran only `w − a` ($0.015), three times less. |
| E10 | **Confirmed** | With retries, uncertain calls that ran and were retried cost $0.26–0.27 per run under every policy (Central), the work paid twice. Without retries, Release's overshoot is unchanged ($0.251). |
| E11 | **Partly refuted** | 180 s timeout: Release-then-correct never overshoots, as expected (every record arrives before the timeout). But Reconcile holds **less** after the timeout (peak $0.17 against $0.23), not more: the records of the calls that ran arrive before the timeout, so only the calls that never ran are held after it. The longer wait is spent before the timeout, inside the call's own reservation, and costs 0.4 points of billed utilization. 35 s: Release-then-correct over in 12 of 30 runs, by $0.013 (wider window, as expected). |
| E12 | **Confirmed, with a correction** | `formal/05-outcome/README.md`. Worst case and Reconcile keep `BillSafety`; Release, Release-then-correct, Reconcile with a lost record and Reconcile with an early deadline violate it; `Resolved` holds. The design expected Release-then-correct's overshoot to be bounded by `MaxOpen · MaxW`; it is bounded by the calls whose records are outstanding (`B + 4` with 3 calls, `B + 6` with 4, the same with 1 or 2 in flight): released money is reused while the records are on their way. |
| E13 | **Confirmed** | `emulator-notes.md`. Central and Hierarchical at 3 × 3 and 10 × 5: Worst case and Reconcile kept the provider's bill within B in every run; Release exceeded it in every run, by 13.8–27.9% of B, while its ledger stayed within B. Every record was applied once although delivered twice, conservation held and nothing was left reserved. Release then correct also kept the bound, because its records arrive one round later, before the budget runs out (as with the simulation's 60 s records). The Strands team gave the same picture: Release undercharged by 14%, Worst case overcharged, Reconcile and Release then correct charged exactly the bill. |

## Findings not covered by an expectation

- **Releasing hides overspending from local budgets.** With Release, Static quota never exceeds B, but its billed utilization rises from 0.771 to 0.787 (+1.7 points at `p` 5%, +6.7 at 20%): sub-agents spend more than their quota and the ledger never sees it. Hierarchical: +2.1 points.
- **Optimistic overspends with every policy**, as in study 01, and Release adds to it: $0.285 (Release), $0.033 (Reconcile), $0.032 (Release then correct), 0 (Worst case, whose overcharge more than covers it).
- **Records that arrive quickly make every policy but Release exact.** With a 10 s record delay the record reaches the ledger before the timeout, so Reconcile and Release-then-correct settle at once and are identical to the paired run.
