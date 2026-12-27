# Invariant catalogue

Every property the TLA+ models check, under one name, with the study that checks it and how. Use these IDs in specs, reports and new models. A new study either reuses a property here or adds one with a new ID. The TLA+ names in the last column are the definitions in `formal/<study>/`.

**Accounting.** At every ledger, money is available (`A`), reserved for calls in flight (`R`) or spent (`S`). Delegation moves budget between ledgers, and the provider bills what calls really cost. The project's guarantee is P1.

## Safety (every reachable state)

| ID | Property | Meaning | Studies | TLA+ name |
|---|---|---|---|---|
| P1 | Bill safety | What the provider bills never exceeds B | 05 | `BillSafety` |
| P2 | Global budget safety | What the ledgers have spent never exceeds B | 01–04 | `GlobalBudgetSafety` |
| P3 | Committed safety | Spent plus reserved never exceeds B: `S + R ≤ B` | 01–03 | `CommittedSafety` |
| P4 | Hierarchy safety | At every ledger, spent + reserved + delegated to children ≤ its budget | 01, 03 | `HierarchySafety` |
| P5 | Conservation | Money is only moved, never created or lost: `A + R + S + in transit = B` | 01–05 | `Conservation` |
| P6 | No negative balance | No ledger's available money goes below zero | 01, 03 | `AvailNonNegative` |
| P7 | Conservative views | A sub-agent's view of what it was given never runs ahead of the real counter | 01, 03 | `ViewsConservative` |
| P8 | Bounded overshoot | Spending exceeds B by at most a stated bound: optimistic's in-flight bound; holding less than the worst case; a late correction's outstanding records | 02, 04, 05 | `OvershootAtMost` |
| P9 | Partition bound | Optimistic's overshoot after a cut is bounded by the money each side believed free at the cut | 02 | `CutBound` |
| P10 | Applied at most once | A settlement, release or late charge is applied at most once, however often it is delivered | 02 | `AppliedAtMostOnce` |
| P11 | No release of a running call | A reservation is released only for a call that never ran | 02 | `NeverReleaseARunningCall` |
| P12 | No stale admission | No call is admitted for an incarnation whose epoch is no longer current | 03 | `NoStaleAdmit` |

Every model also checks `TypeOK`, the types of its variables.

## Liveness (under stated fairness)

| ID | Property | Meaning | Studies | TLA+ name |
|---|---|---|---|---|
| L1 | Drained | Eventually nothing is held or pending, for good: every reservation is settled or released | 02 | `Liveness` (`<>[]Drained`) |
| L2 | Reclaim | A dead sub-agent's money all gets back to the root's side | 03 | `ReclaimLiveness` |
| L3 | Resolved | Every admitted call is eventually resolved, including those that ended without an answer | 05 | `Resolved` |

The fairness each liveness check assumes (delivery of messages, revocation of dead children, delivery of usage records) is stated in its config file and its study's `formal/README.md`.

## Negative controls

Each model also runs configurations that must fail, to show that its checks can find a violation:

| Study | Configuration breaks | By |
|---|---|---|
| 01 | P2 | reserving an estimate below the worst case |
| 02 | P2, L1 | optimistic accounting; an outbox without tombstones |
| 03 | P12 | revocation without epochs |
| 04 | P2, P8 at a tighter bound | holding one unit less than the worst case, or nothing |
| 05 | P1, P8 at a tighter bound | freeing the hold at a timeout; a lost record; a deadline before the record |

## Not yet checked

| ID | Property | Study |
|---|---|---|
| P13 | A request is admitted and charged at most once, whatever its retries and duplicates | 06 |
| P14 | No billable call reaches the provider without passing the gateway | 07 |
| P15 | A child's budget never exceeds what its parent may delegate, at any depth | 08 |
| P16 | A reservation open across a budget renewal is charged to the right period | 10 |

The model results are bounded: small budgets, few calls and a few agents. Each study's `formal/README.md` gives its bounds and why they were chosen.
