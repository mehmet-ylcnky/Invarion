# What should a budget do with a call whose outcome it never learns?

**Spec 05: uncertain outcome.** Technical white paper, Invarion project, December 2026.

## Summary

Studies 01–04 assumed that a worker always learns how its call ended and what it cost. In practice the client often times out while the provider is still generating, or the connection breaks after the request was sent, and the provider bills the call anyway. The ledger then holds a reservation for a call whose bill is unknown. This study compares four things the ledger can do at the timeout: free the hold (the rule a deployed harness uses), charge the worst case (study 03's rule), hold until the provider's usage record arrives, or free the hold and charge the record later. The bound that matters becomes the provider's bill, not the ledger's total. The evidence is a TLA+ model checked with TLC, a deterministic simulation (38 cases, 30 seeds), and ledger and agent code against a local AWS Emulator, with replies dropped after the call ran.

Findings, at 5% of calls uncertain and half of them having run:

1. **Freeing the hold overspends in every run.** The central counter's bill exceeded B in 30 of 30 runs, by $0.25 (2.4% of B): the cost of the uncertain calls that ran. At 20% uncertain, by $1.20 (12%).
2. **Charging the worst case is safe and expensive.** No overspend, but $0.50 counted as spent that was never spent: 5 points of the budget gone. At 20% uncertain, 18 points.
3. **Holding until the provider's record arrives costs almost nothing.** No overspend, the ledger ends charging exactly the bill, and the budget used is unchanged (99.8%). About $0.23 is held at the peak while records are on their way.
4. **Its safety rests entirely on the record source.** A deadline shorter than the record delay, or records that go missing, turn it back into "free the hold" for those calls: $0.08 over in 28 of 30 runs with a 60 s deadline against 300 s records.
5. **Freeing the hold and correcting later is safe only if records are quick.** With records in 60 s, a few runs go over by under a cent; in 300 s, $0.09 in 28 of 30 runs; after the run ends, as much as never correcting.
6. **Retries pay twice.** About 9 uncertain calls per run had run and were sent again: $0.26 of work paid twice, under every policy.
7. **The overspend of a late correction is not bounded by the calls in flight.** TLC shows that money freed at a timeout is reused before the record arrives, so the overspend grows with the number of records still on their way.

So: hold until reconciled, with a deadline longer than the provider's record delay. It keeps the bound and costs almost nothing, provided the provider's usage records are complete and the deadline is set from their real delay.

## 1. Theory

**Two totals.** For a call whose outcome the worker learns, the ledger charges exactly what the provider bills. For an uncertain call it must decide without knowing, so the ledger's total (charged) and the provider's (billed) drift apart. The bound that protects the money is the provider's: `Σ billed ≤ B`.

**What each policy risks.** Let an uncertain call hold `w` and have bill `b` (its actual cost `a` if it ran, 0 if not).

| Policy | Ledger charges | Can the bill exceed B? | Cost |
|---|---|---|---|
| Release | 0 | yes: by every uncertain call that ran, `Σ a` | none while it lasts |
| Worst case | `w` | no: `w ≥ b` | `w − b` per call, counted but never spent |
| Reconcile | `b`, at the record; 0 at the deadline if no record | no, if every record arrives before the deadline | `w` held from timeout to resolution |
| Release, then correct | `b`, at the record | yes: by the records still on their way when the money runs out | none |

**Why Reconcile is safe.** Until resolution the ledger holds `w ≥ b`, as for a call in flight. At the record it settles at `b`; at the deadline it releases `w`, and if every call that ran has a record before the deadline, a release only happens for a call that did not run (`b = 0`). Its safety rests entirely on the record source: a missing record, or a deadline shorter than the record delay, turns it into Release for that call.

**The overshoot of Release-then-correct.** It is study 04's "hold nothing" applied to the uncertain calls only, between the timeout and the record: at most the costs of the ran calls whose records are still outstanding when the budget is reached. With rate `λ_ran` of such calls, window `R + d − T` (record time minus timeout, `d` the call's duration, at least 0) and mean cost `ā`: about `λ_ran · E[max(0, R + d − T)] · ā`.

**What waiting costs.** Reconcile holds `w` for each uncertain call from its timeout to its resolution: `R + d − T` for one that ran (if positive), `G` for one that did not. With the budget exhausted well before the end of the run, money that comes back is spent later by others, so the loss is small unless the resolution comes after the run's end.

**Retries.** A retried call that had in fact run is paid for twice. That cost exists under every policy, and the ledger can only see it under Worst case, Reconcile and Release-then-correct.

## 2. Purpose

1. Measure, per policy, the billed overshoot, the overcharge and the money held while waiting.
2. Show which conditions (missing records, short deadlines, late records) break Reconcile, and by how much.
3. Measure how all of this grows with the share of uncertain calls and the share of them that ran.
4. Check the safety and liveness of each policy formally, and exactly-once reconciliation on DynamoDB and with Strands.

## 3. Methodology

**Three kinds of evidence**, kept apart throughout:

| Evidence | Covers | Does not cover |
|---|---|---|
| TLA+ model, checked with TLC | One ledger holding the worst case; calls with an unknown outcome, a provider bill, records that may be late or lost, a deadline; the four policies | Several ledgers; time; record delays as numbers |
| Deterministic simulation (Rust, std only) | All four strategies, study 01's workload, 38 cases × 30 seeds, each paired with the same run with every outcome known | Real timeout and record-delay distributions; partial billing of cut-off streams |
| AWS Emulator + Strands | DynamoDB keyed reservations, late charges applied once, concurrent workers with real Converse calls whose replies are dropped after they ran; Strands agents whose model calls fail after the provider billed them | Real provider usage logs; real network timeouts; scale |

**Uncertainty model.** Each admitted call is uncertain with probability `p` (5%), drawn from a hash of seed and reservation id so no worker's random stream changes. An uncertain call ran with probability `f_ran` (50%): the provider bills its actual cost when it ends; one that did not run is billed 0. The worker sees a timeout 60 s after admission (longer than any call, 31 s), then retries the same request. A usage record exists for every call that ran (unless missing) and reaches the deciding ledger 60 s after the call ends.

**Policies at the timeout:**
- **release:** free the hold, charge nothing, ignore records (Agensh);
- **worst case:** charge the hold (study 03);
- **reconcile:** keep the hold; settle at the record's cost when it arrives; release if none has arrived 120 s after the timeout, and charge a record that comes later;
- **release then correct:** free the hold; charge the record's cost when it arrives.

Every resolution is keyed by reservation id and applied at most once.

**Workload, budget and strategies** are study 01's, with its worst-case hold at admission. `B = floor(D · 2/3)` with `D` the demand of the run with every outcome known, so each case and its paired run share a budget (B ≈ $10.26 skewed). Sweeps: `p` 1% and 20%; `f_ran` 10% and 90%; record delays 10, 300 and 900 s (deadline = delay + 60 s); a 60 s deadline against 300 s records; 10% of records missing; no retries; timeouts of 35 s and 180 s. 38 cases; mean ± two-sided 95% Student's t intervals over 30 seeds.

**Metrics** (study 01's and 04's, plus): the provider's bill and the ledger's total; billed overshoot and billed utilization; overcharge and undercharge of uncertain calls; money held for them after their timeout (peak and $·s); time to resolution; duplicate cost of retried calls that had run; late charges.

**Safety checks.** Conservation after every event. For Worst case and for Reconcile with a deadline at least the record delay and no missing record, `billed ≤ B` and study 01's checks after every event. At the end of every run, every uncertain call resolved and nothing reserved. Studies 01–04 checked unchanged against committed fingerprints.

## 4. Expected results (fixed before running)

Study 01's numbers (skewed, B ≈ $10.26): about 350 calls admitted, budget exhausted near 590 s, mean call $0.0296, mean `w` $0.044, Central utilization 0.998. At `p` = 5% that is about 18 uncertain calls per run, 9 of which ran ($0.26 of bills).

| ID | Expectation |
|---|---|
| E1 | Worst case and Reconcile (with `G ≥ R`, no missing records) never let the bill exceed `B` (asserted); every uncertain call is resolved in every run. |
| E2 | **Release:** Central's bill exceeds `B` in almost every run, by about the bills of the uncertain calls that ran: ≈ $0.26 (2.5% of B) at `p` 5%, ≈ $1.0 (10%) at 20%. Static quota rarely exceeds `B` (its quiet shares are never spent); Hierarchical sometimes. |
| E3 | **Worst case:** no overshoot; overcharge ≈ 9 × ($0.044 − $0.030) + 9 × $0.044 ≈ $0.53 (5% of B), so Central's billed utilization falls to ≈ 0.95; at `p` 20% to ≈ 0.80. |
| E4 | **Reconcile:** no overshoot; charged = billed; unknown held peak ≈ $0.2–0.4; billed utilization within 1 point of the paired run, because held money returns before the run ends and is spent. |
| E5 | **Release, then correct:** with `R` 60 s the window between timeout and record is ≈ 16 s, so the billed overshoot is small: a few cents at most, in a minority of runs. With `R` 300 s it grows to ≈ $0.1; with `R` 900 s (after the run) it equals Release's. |
| E6 | **Record delay for Reconcile:** `R` 10 s and 300 s keep utilization within 1–2 points; `R` 900 s holds every uncertain call's `w` to the end and costs about as much as Worst case (≈ 5 points). |
| E7 | **Short deadline (`G` 60 s < `R` 300 s):** Reconcile releases every uncertain call before its record and then charges late: it behaves like Release-then-correct at `R` 300 s (≈ $0.1 overshoot). |
| E8 | **Missing records (10%):** Reconcile releases the ran calls whose records are missing: overshoot ≈ 10% of Release's (≈ $0.03), in some runs. |
| E9 | **Share ran:** Release's overshoot grows with `f_ran` (≈ $0.05 at 0.1, ≈ $0.47 at 0.9); Worst case's overcharge falls slowly with it, because a call that did not run is overcharged by its whole `w`. |
| E10 | **Retries:** with retries, ≈ 9 calls per run are paid twice (duplicate cost ≈ $0.26 under every policy); without retries, Release's overshoot is unchanged but the uncertain calls' work is lost. |
| E11 | **Timeout:** a longer timeout (180 s) holds each uncertain call longer before any policy acts, so Release-then-correct's window closes (no overshoot) and Reconcile holds more; 35 s widens the window. |
| E12 | TLC: Worst case and Reconcile keep `BillSafety`; Release, Release-then-correct and Reconcile with a missing record violate it; Release-then-correct's overshoot is bounded by the calls still awaiting records, at most `MaxOpen · MaxW`; `Resolved` holds. Studies 01–04's configurations give their recorded results. |
| E13 | Emulator: at both sizes, Worst case and Reconcile keep the bill within `B`, Release does not; every record is applied once although delivered twice; conservation holds. |

## 5. Actual results

Simulation only. The formal results are in section 6 and the emulator results in section 7.

### 5.1 Policies (skewed, `p` 5%, half ran, records in 60 s, B ≈ $10.26)

| Policy | Central: bill over B (runs) | Central: budget used (billed) | Overcharge | Held while waiting (peak) | Hierarchical: over (runs) / used |
|---|---|---|---|---|---|
| release | **$0.251 (30 of 30)** | 100% | 0 (undercharge $0.27) | 0 | $0.004 (2 of 30) / 98.0% |
| worst case | 0 | **94.9%** (−4.9 pts) | $0.50 | 0 | 0 / 91.7% |
| reconcile | 0 | 99.8% (0.0 pts) | 0 | $0.23 | 0 / 95.8% |
| release then correct | $0.0045 (9 of 30) | 99.9% | 0 | 0 | 0 / 96.2% |

About 18 calls per run are uncertain and 9 of them ran. Release leaves their $0.27 off the ledger, and the central counter keeps admitting until its ledger is full, so the bill passes B by about that much. Static quota never passes B under any policy, but with Release its sub-agents spend 1.7 points more than their quotas allow, unseen by the ledger. Worst case counts $0.50 that was never spent. Reconcile charges exactly the bill: its resolution takes 69 s on average after the timeout. Under uniform demand (B ≈ $33.78) Release overshoots by $0.82, Worst case uses 95.2%, Reconcile 99.9%.

### 5.2 Sweeps (Central unless stated)

| Sweep | Release | Worst case | Reconcile | Release then correct |
|---|---|---|---|---|
| `p` 1% / 5% / 20% | over $0.033 / $0.251 / $1.20 | used 98.8% / 94.9% / 81.4% | used 99.8% / 99.8% / 99.3% | over $0.003 / $0.005 / $0.009 |
| ran 10% / 90% | over $0.039 / $0.459 | overcharge $0.70 / $0.30 | used 99.7% / 99.8% | |
| record delay 10 / 300 / 900 s | | | used 99.8% / 99.1% / 94.9% | over 0 / $0.094 (28 runs) / $0.251 (30) |
| deadline 60 s, records 300 s | | | **over $0.080 (28 of 30)** | |
| 10% of records missing | | | over $0.011 (14 of 30) | over $0.021 (18 of 30) |
| no retry | over $0.251 | used 95.0% | used 99.8% | |
| timeout 35 / 180 s | | | held peak $0.24 / $0.17 | over $0.013 (12 runs) / 0 |

Retries: with retries on, the uncertain calls that ran and were sent again cost $0.26–0.27 per run under every policy. Records in 10 s reach the ledger before the timeout, so Reconcile and Release-then-correct settle at once and equal the paired run.

### 5.3 Expected vs actual

| ID | Verdict | Evidence |
|---|---|---|
| E1 | Confirmed | Worst case and Reconcile never let the bill exceed B; every uncertain call resolved |
| E2 | Confirmed | Release: $0.251 (2.4% of B), every run; $1.20 at 20% |
| E3 | Confirmed | Overcharge $0.50; billed utilization 0.949; 0.814 at 20% |
| E4 | Confirmed | Reconcile: no overshoot, exact charge, held peak $0.23, utilization unchanged |
| E5 | Confirmed, more often | Release then correct at 300 s: $0.094 as expected, but in 28 of 30 runs |
| E6 | Confirmed | Reconcile at 900 s records: 0.949, as Worst case |
| E7 | Confirmed | Short deadline: $0.080, close to Release then correct at 300 s |
| E8 | Confirmed, smaller | Missing records: $0.011 in 14 runs (≈ $0.03 expected) |
| E9 | **Partly refuted** | Worst case's overcharge falls fast with the share that ran ($0.70 → $0.30), not slowly |
| E10 | Confirmed | $0.26 paid twice per run; no-retry overshoot unchanged |
| E11 | **Partly refuted** | A 180 s timeout makes Reconcile hold less after it, not more: records arrive first |
| E12 | Confirmed, with a correction | Section 6 |
| E13 | Confirmed | Section 7 |

Details and reasons are in `expected-vs-actual.md`. One correction matters for the conclusions: a call that never ran is overcharged its whole worst case by Worst case, three times more than one that ran, so Worst case is cheapest exactly where timeouts are most often real successes, and most expensive where failures are real.

## 6. Formal model

All results are bounded checks of one ledger (`formal/05-outcome/UncertainOutcome.tla`) that holds each call's worst case: `B = 2`, calls of worst case 1–2, at most 2 in flight and 3 in a behaviour (4 in the `-large` configs). A running call ends known (settle at its cost) or unknown: the provider bills `b` (0 if the call never ran), a record of `b` is sent for a call that ran and may be lost if `Missing`, records are delivered at any later step, and Reconcile's deadline may fire once no record of the call is on its way (or at any time, with `EarlyDeadline`). The ledger's total `spent` and the provider's `billed` are kept apart.

| Config | Policy | Checked | Distinct states | Result |
|---|---|---|---|---|
| `worst` | Worst case | `billed ≤ B`, conservation | 184 | hold |
| `reconcile` | Reconcile | `billed ≤ B`, conservation | 185 | hold |
| `release` | Release | `billed ≤ B` | 226 when stopped | **violated**, 5 states |
| `release-correct` | Release then correct | `billed ≤ B` | 406 when stopped | **violated** |
| `reconcile-missing` | Reconcile, a record may be lost | `billed ≤ B` | 421 when stopped | **violated** |
| `reconcile-early` | Reconcile, deadline may come first | `billed ≤ B` | 317 when stopped | **violated** |
| `release-correct-bound` / `-tight` | Release then correct | `billed ≤ B + 4` / `B + 3` | 1,408 / 1,377 | holds / **violated** |
| `release-correct-bound-large` / `-tight-large` | the same, 4 calls | `B + 6` / `B + 5` | 14,188 / 9,179 | holds / **violated** |
| `reconcile-live`, `worst-live` | under fairness | `Resolved` | 185, 184 | hold |

Every violation has the same shape: a call times out after it ran, the ledger frees its hold, and the freed money admits another call before the first call's record is charged. `release`'s trace: a call of worst case 1 bills 1 and is released; a call of worst case 2 is admitted with the money and bills 2: billed 3 against `B = 2`.

**Correction.** The design expected Release-then-correct's overshoot to be bounded by the calls in flight, `MaxOpen · MaxW`. The bound search found `B + 4` with 3 calls and `B + 6` with 4, with one or two in flight alike. `release-correct-tight`'s trace releases three calls in a row, each reusing the money the last one freed, while all three records are still on their way. The overshoot is bounded by the records outstanding, which in time is the record delay times the rate of such calls.

**Regression.** The 26 configurations of studies 01–04 were rerun unchanged; each gave its recorded distinct states or violated property. The regression rule no longer compares depth: one liveness configuration reported depths 21–23 for the same 15,392 states depending on how TLC's workers were scheduled.

## 7. Emulator validation

The ledger code of studies 01–04 against a local AWS Emulator (DynamoDB, Bedrock Converse), with one new operation: `charge_late(pk, id, a)` writes `late#<id>` on the condition it does not exist and moves `a` from avail to spent in one transaction, so a record delivered twice is charged once. In `tests/outcome.rs`, every 5th admitted call is made with a real Converse call whose reply is dropped (it ran), and every 10th is dropped before it is sent (it did not run). A provider-side log keeps the real cost of each call that ran; a reconciler delivers each record twice, one round later. Details: `emulator-notes.md`.

| Run (10 × 5, B = 166,000 µ$) | Billed | Charged | Bill over B |
|---|---|---|---|
| Central, Release | 212,382 | 165,186 | **+27.9%** |
| Central, Worst case | 111,780 | 164,880 | no |
| Central, Reconcile | 165,186 | 165,186 | no |
| Central, Release then correct | 165,186 | 165,186 | no |
| Hierarchical, Release | 201,825 | 155,250 | **+21.6%** |
| Hierarchical, Worst case | 106,191 | 158,613 | no |
| Hierarchical, Reconcile | 155,250 | 155,250 | no |
| Hierarchical, Release then correct | 155,250 | 155,250 | no |

At 3 × 3 the picture is the same (Release +26.3% and +13.8%). In every run conservation held, every uncertain call was resolved, Converse calls sent equal the calls that ran, and every record was applied once although it was delivered twice. Release's ledger always ended within B: only the provider's log shows the overspend. Release then correct kept the bound here because its records arrive one round later, before the budget runs out, as with the simulation's 60 s records.

A Strands team (an orchestrator with 3 sub-agents as tools) ran once per policy, with a model wrapper that bills some calls and then returns a network error. Release undercharged by 14% (billed 53,235 µ$, charged 45,855), Worst case overcharged (34,785 billed, 51,975 charged), and Reconcile and Release then correct charged exactly the bill.

The overshoot shares are larger than the simulation's because 1 call in 5 is uncertain-and-ran here (2.5% there) and every call of a round starts at once; the tests check correctness, not scale. The reconciler is driven by the test, so missing records and short deadlines are checked only in the simulation and TLC.

## 8. Threats to validity

- **A fixed record delay.** Every record takes exactly `R`; real usage logs arrive with a spread, and a deadline must be set from its tail, not its mean.
- **All or nothing billing.** A call that ran is billed in full; a stream cut part way is billed for what was generated, which lies between the two cases modelled.
- **One timeout for every call.** Real clients time out on idle gaps as well as totals.
- **Retries resend the same request,** as a new reservation; duplicates of the same request id are study 06.
- **Study 01's synthetic workload,** illustrative prices and no spawn cost.
- **Small formal model** (one ledger, up to 4 calls); the emulator tests ran once each, round-based, with a reconciler driven by the test rather than a real usage log.

## 9. Reproduce

Toolchain: Rust 1.99.1, OpenJDK 21.0.13 with TLC2 2026.12.16, AWS Emulator 1.0.1302, `strands` 0.1.0 (pinned).

```sh
# Simulation: results.csv, summary.md, viz-data.json and trace.json in this folder (30 seeds, < 1 s)
cargo run --release -p budget-sim -- --study 05

# Studies 01-04's results are unchanged (compare with committed fingerprints)
cargo test --release -p budget-sim -- --ignored

# Formal model (commands, bounds and traces in formal/05-outcome/README.md)
cd formal/05-outcome
TLA2TOOLS=~/tools/tla2tools.jar sh rerun-regression.sh
for c in worst reconcile release release-correct reconcile-missing reconcile-early release-correct-bound release-correct-tight reconcile-live; do
  timeout 600 java -cp "$TLA2TOOLS" tlc2.TLC -config $c.cfg -deadlock -workers auto MCUncertainOutcome.tla
done

# Emulator and Strands validation (starts its own emulator; needs aws-emulator and curl)
cargo test -p emulator-validation --test outcome
cargo test -p emulator-validation --test strands_outcome
```

Details: `summary.md` (all metrics), `expected-vs-actual.md` (verdicts), `emulator-notes.md` (emulator runs), `formal/05-outcome/README.md` (model, bounds and traces).
