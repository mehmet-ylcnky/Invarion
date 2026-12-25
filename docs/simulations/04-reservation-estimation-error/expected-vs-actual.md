# Spec 04: expected vs actual results (task C2)

Source: `summary.md` and `results.csv` in this folder, 30 seeds. Values are mean ± 95% Student's t half-width. Every run is paired with the same scenario and seed under study 01's rule, the exact worst case ("paired run"). Expectations are design section 4. E11 is from Phase A (`formal/04-estimate/README.md`); E12 from Phase D (`emulator-notes.md`).

## Summary

| ID | Topic | Verdict |
|---|---|---|
| E1 | Safe estimates never overshoot; the shortfall bound holds | **Confirmed** |
| E2 | "None" overshoots by about the calls in flight | **Confirmed, smaller** |
| E3 | Quantile policies on Central | **Partly refuted** |
| E4 | Static quota and Hierarchical gain more, overshoot less | **Partly refuted** |
| E5 | Adaptive q95 matches q95 | **Confirmed** |
| E6 | Input-bound and price errors are absorbed | **Partly refuted** |
| E7 | Provider price rise | **Confirmed** |
| E8 | Generous output caps | **Partly refuted** |
| E9 | Larger inputs | **Confirmed** |
| E10 | More workers | **Confirmed** |
| E11 | TLC | **Confirmed, with a correction** |
| E12 | Emulator | **Confirmed, with a nuance** |

## Evidence

| ID | Verdict | Evidence |
|---|---|---|
| E1 | **Confirmed** | Worst case, input bound 110% and 150%, ledger prices 110%, both output caps: 0 overshoot and 0 overdrawn ledgers for the three hard strategies in every run, with study 01's checks asserted after every event. In all 34 cases × 30 seeds, every hard-strategy ledger ended at most its own peak shortfall in flight below zero (asserted). |
| E2 | **Confirmed, smaller** | Central with "none" overshoots in 30 of 30 runs: skewed $0.327 ± 0.036 (3.2% of B, 11 mean calls, max $0.54), against ≈ $0.4, 4%, 14 calls expected; uniform $1.04 ± 0.04 (3.1%), as expected. The overshoot is about 55% of the peak shortfall in flight ($0.59), not close to it: the peak comes before the money runs out, when more calls are in flight. |
| E3 | **Partly refuted** | q90, q95, q99 as expected: overshoot in 0, 1 and 0 of 30 runs, never more than a cent. Utilization gain: q50 +0.21 points (0.998 → 1.000), as expected. But **q50 overshoots in 29 of 30 runs** ($0.041, max $0.098), not about half. Reason: a call's duration grows with its output (15 ms per token), so at any moment the calls in flight are biased towards long outputs, and those are the under-held ones. A hold at the median of all calls is below the median of the calls in flight. |
| E4 | **Partly refuted** | Smaller holds gain little: q95 +0.09 points for Static quota and +0.13 for Hierarchical, not up to +2. Only "none" gains more: +3.9 and +3.8 points (to 0.810 and 0.997). With "none" both overdraw many ledgers (4.8 and 7.7 of 10 sub-agents), and their team overshoot is smaller than Central's, as expected: **Static quota 0 in every run**, because quiet sub-agents keep unspent shares; Hierarchical $0.154 in 23 of 30 runs. |
| E5 | **Confirmed** | Adaptive q95: utilization equal to q95 within the intervals for every strategy. It under-holds 2.1% of calls against q95's 4.7%, because its estimate is the upper edge of a histogram bin. |
| E6 | **Partly refuted** | Input bound 80% under-holds 9.3% of calls and 90% 4.1% (5–15% expected); no hard strategy overshoots in any run. Ledger prices at 90% under-hold 15.4% of calls, and **Central overshoots in 7 of 30 runs**, more often than the < 10% of runs expected, but by $0.0006 on average and $0.004 at most. Overestimates cost less than expected: input bound 150% and prices 110% lose 0.05 points for Central and 0.2–0.4 points for Static quota and Hierarchical, not up to 1 and 1–3. |
| E7 | **Confirmed** | Provider +10% at 450 s: 3.7% of calls under-held; Central overshoots in 2 of 30 runs, by $0.0001 on average. |
| E8 | **Partly refuted** | Cap 32k, worst case: Central 0.920 (≈ 0.95 expected), Static quota 0.506 and Hierarchical 0.493, as expected much worse. Cap 128k: Central **0.507** (0.6–0.8 expected), Static quota **0** (as expected), Hierarchical **0.173** (0 expected): its top-up rule asks for money below 2 maximum worst cases, so the root keeps sending top-ups until a sub-agent holds one `w`. q95 restores Central (0.998) and Static quota (0.772) at both caps, but not Hierarchical (0.825 and 0.807), whose top-up threshold still scales with the cap. **Adaptive q95 leaves Static quota at 0** at 128k: during warm-up it holds the cap, so no call is ever admitted and nothing is learned. "None" overshoots as at the default cap for Central ($0.327). |
| E9 | **Confirmed** | Worst case's slack ratio 0.49 → 0.130 (32k inputs) and 0.037 (128k), against ≈ 0.15 and ≈ 0.04 expected. "None" on Central: $1.06 and $3.69, 2.7% of B in both, near the 3.2% of the default. |
| E10 | **Confirmed** | "None" on Central: M = 2 $0.137 (3.3% of B), M = 5 $0.327 (3.2%), M = 10 $0.634 (3.1%): linear in M in $, constant as a share of B. Expected $0.16 and $0.8. |
| E11 | **Confirmed, with a correction** | `formal/04-estimate/README.md`. A deficit `d` breaks `GlobalBudgetSafety`; `spent ≤ B + MaxOpen · d` holds and is tight. For "none" the tight bound is `MaxOpen · MaxW − 1`, not `MaxOpen · MaxW`: with integer money, admitting while avail > 0 means at most `B − 1` was spent at the last admission. |
| E12 | **Confirmed, with a nuance** | `emulator-notes.md`. Central and Hierarchical at 3 × 3 and 10 × 5: holding the worst case, no ledger overdrawn and the team within B; holding nothing, every overdrawn ledger short by less than the shortfall of its last round (e.g. Central 10 × 5: 20,300 µ$ against 31,050), conservation in every run. Strands: holding nothing overdrew the orchestrator's ledger by 1,440 µ$, less than its largest call; the **team** stayed within B, because the sub-agents' ledgers still held money. The design expected a team overshoot there; the local overdraft is what appeared. |

## Findings not covered by an expectation

- **The worst case is cheap at study 01's cap and very expensive at a generous one.** At the 2,048-token cap, every smaller hold gains at most 0.2 points for Central. At 128k, worst-case reservation halves Central's utilization and stops Static quota; a q95 hold restores it. What makes worst-case reservation costly is the ratio of cap to typical output, not the reservation itself.
- **A local bound can fail while the team bound holds.** With "none", Static quota overdraws about half of its ledgers and never overshoots `B`. A per-agent budget is broken; the team's is not.
- **Optimistic overshoots under every policy**, as in study 01 (worst case $0.007), more with smaller holds (q50 $0.053, none $0.336).
- **Learning needs a way to start.** A policy that holds the cap until it has data never gets data when no ledger can afford the cap.
