# Formal evidence for spec 05: uncertain outcome

All results are bounded checks of one ledger that holds each call's worst case, not proofs for every budget. They cover any strategy whose ledgers admit against their own balance, one ledger at a time.

| Task | What | Status |
|---|---|---|
| A1 | studies 01–04, rerun unchanged | **done**: all 26 configurations give their recorded result (see the rule below) |
| A2 | `UncertainOutcome.tla`, `MCUncertainOutcome.tla` | **done** |
| A3 | safety configs and the bound search | **done**: Worst case and Reconcile hold; the others fail; Release-then-correct's bound grows with the number of calls, not with the calls in flight |
| A4 | `reconcile-live.cfg`, `worst-live.cfg` | **done**: `Resolved` holds |
| A5 | `export_trace.py formal/05-outcome` | **done**: 38 runs, 6 counterexamples; studies 01–04's `tlc.json` byte-identical |

## A1: regression (R7.5)

`rerun-regression.sh` is study 04's script with study 04's 11 configurations added. **Rule corrected:** a passing configuration must match its distinct states; its depth is printed but no longer compared. In this task's first run `reclaim-live` (study 03, a liveness check) reported depth 22 against a recorded 23, with the same 15,392 distinct states. Rerun alone it reported 23, 22 and 23 with 14 workers and 21 with one: for liveness checks TLC's reported depth depends on how its workers are scheduled. A failing configuration must still violate the same property. With that rule, all 26 match (2026-12-25).

## A2: the model (R7.1)

One ledger with budget `B` that holds each call's worst case `w ∈ 1..MaxW` at admission (study 01's rule). A running call ends in one of two ways:
- **Known(x, a):** the worker learns the cost `a ≤ w`; ledger and provider both record `a`.
- **Unknown(x, b, lost):** the worker sees a timeout. The provider billed `b` (0: the call never reached it). For a call that ran, a usage record of `b` is sent, unless `Missing` allows it to be lost. The ledger then applies `Policy`.

Records are delivered at any later step (`Deliver`), so any delay is covered. `Deadline` releases a call still held by Reconcile; with `EarlyDeadline = FALSE` it may fire only once no record of the call is on its way, which is "the deadline is longer than the record delay". A record for a released call is charged then (late charge); a record for a resolved call does nothing, so every call is resolved once.

Variables `spent` (the ledger's total) and `billed` (the provider's) are kept apart. Invariants: `BillSafety == billed ≤ B`, `OvershootAtMost == billed ≤ B + Bound`, `Conservation == avail + Reserved + spent = B` (avail may go negative).

**Bounds:** `B = 2`, `MaxW = 2`, `MaxOpen = 2`, `MaxCalls = 3`: two calls can be in flight, and a third can be admitted with money a policy freed, which is how every violation below happens. The `-large` configs use `MaxCalls = 4`.

## A3, A4: results (R7.2–R7.4)

TLC2 2026.12.16, 14 workers.

| Config | Policy | Checked | Distinct states | Result |
|---|---|---|---|---|
| `worst` | Worst case | `BillSafety`, `Conservation` | 184 | hold |
| `reconcile` | Reconcile | `BillSafety`, `Conservation` | 185 | hold |
| `release` | Release | `BillSafety` | 226 when stopped | **violated**, 5 states |
| `release-correct` | Release, then correct | `BillSafety` | 406 when stopped | **violated**, 5 states |
| `reconcile-missing` | Reconcile, records may be lost | `BillSafety` | 421 when stopped | **violated**, 6 states |
| `reconcile-early` | Reconcile, deadline may come first | `BillSafety` | 317 when stopped | **violated**, 6 states |
| `release-correct-bound` | Release, then correct | `billed ≤ B + 4` | 1,408 | holds |
| `release-correct-tight` | Release, then correct | `billed ≤ B + 3` | 1,377 when stopped | **violated**, 7 states |
| `release-correct-bound-large` | Release, then correct, MaxCalls 4 | `billed ≤ B + 6` | 14,188 | holds |
| `release-correct-tight-large` | Release, then correct, MaxCalls 4 | `billed ≤ B + 5` | 9,179 when stopped | **violated**, 9 states |
| `reconcile-live` | Reconcile, under fairness | `Resolved` | 185 | holds |
| `worst-live` | Worst case, under fairness | `Resolved` | 184 | holds |

**The three ways to overspend have the same shape.** `release`: a call of worst case 1 times out after it ran and billed 1; the ledger frees its hold; a call of worst case 2 is admitted with the freed money and bills 2: billed 3 against `B = 2`. `reconcile-missing` is the same with Reconcile, once its deadline releases a call whose record was lost. `reconcile-early` is the same once the deadline comes before the record. Reconcile is safe exactly when every call that ran has a record before its deadline.

**Release, then correct: a correction to E12.** The design expected its overshoot to be at most `MaxOpen · MaxW`. The bound search (`OvershootAtMost` for `Bound = 0, 1, …`) found 4 for `MaxCalls = 3` and 6 for `MaxCalls = 4`, the same with one or two calls in flight. `release-correct-tight`'s trace: a call of worst case 2 is admitted, times out after billing 2, and is released; a second call reuses the money, bills 2 and is released; a third does the same. Billed 6 = `B + 4`, while all records are still on their way. Every released call frees its money for the next one, so the overshoot is bounded by the calls whose records are outstanding, `(MaxCalls − 1) · MaxW` here, not by the calls in flight. In time, that is the record delay times the rate of such calls.

What this establishes, within these bounds, for one ledger:
- Worst case keeps the provider's bill within `B`, and so does Reconcile if every record of a call that ran arrives before its deadline;
- releasing on a timeout, with or without a later correction, does not;
- under fairness of delivery and of the deadline, every call is resolved (`Resolved`).
