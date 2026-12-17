# Formal model for spec 01

`HierarchicalBudget.tla` models a delegation tree of budget ledgers with worst-case reservation, settlement at `a ≤ w`, and transfers over monotone counters whose sync messages may be delayed, reordered or duplicated. `MCHierarchicalBudget.tla` binds the tree `r → a → c`.

The model covers the hierarchical delegation protocol only. It says nothing about the Central, StaticQuota or Optimistic strategies as simulated. Results are bounded checks on one small tree, not proofs for every tree and budget.

## Invariants checked

| Invariant | Meaning |
|---|---|
| `TypeOK` | variables stay in their types |
| `ViewsConservative` | `seenGiven[c] ≤ given[c]` and `seenReturned[c] ≤ returned[c]`: a view never runs ahead |
| `AvailNonNegative` | every ledger's `avail ≥ 0` |
| `HierarchySafety` | at every node `p`: `x_p + R_p + Σ_{c ∈ children(p)} b_c ≤ b_p` |
| `CommittedSafety` | `Σ x + Σ R ≤ B` |
| `GlobalBudgetSafety` | `Σ x ≤ B` |
| `Conservation` | `Σ avail + Σ R + Σ x + in-flight delegations + in-flight returns = B` |

`avail` is a stored variable updated by each action, so `Conservation` checks the bookkeeping rather than holding by definition.

## Bounds (`baseline.cfg`)

| Constant | Value | Why this is enough |
|---|---|---|
| `B` | 2 | Allows one call that takes the whole budget and two calls that share it |
| `MaxW` | 2 | A worst case equal to `B` makes over-admission visible as soon as two reservations overlap |
| `MaxRes` | 2 per node | Two concurrent reservations at one node, and concurrent reservations at different nodes |
| `MaxCounter` | 3 per counter | Above `B`, so budget can be delegated, returned and delegated again (a round trip through the counters) |

Larger bounds grow the state space quickly. The earlier exploratory model used the same sizes (`docs/research/02-system-model.md` §8).

`baseline-large.cfg` raises every bound by one step: `B = 3`, `MaxW = 3`, `MaxRes = 3`, `MaxCounter = 4`. It adds three concurrent reservations per node, calls of three different sizes, and a longer chain of delegations and returns. It is not required by the spec; it strengthens the bounded check while it still fits in the 2-minute limit.

`baseline-xl.cfg` goes one more step: `B = 4`, `MaxW = 4`, `MaxRes = 4`, `MaxCounter = 5`. It runs with a 15-minute timeout and an 8 GB heap as a margin; it finished in about 1 minute, so it also meets R7.2's 2-minute limit.

## Run

Requires Java and `TLA2TOOLS` pointing at `tla2tools.jar`. Every run is capped with `timeout 120` (R7.4). `-deadlock` turns off deadlock checking, because a behaviour stops once the bounds are used up.

```sh
cd ~/multi-agent-iam/formal/01-baseline
timeout 120 java -XX:+UseParallelGC -cp "$TLA2TOOLS" tlc2.TLC \
  -config baseline.cfg -deadlock -workers auto -cleanup \
  MCHierarchicalBudget.tla 2>&1 | tee baseline.out

timeout 120 java -XX:+UseParallelGC -cp "$TLA2TOOLS" tlc2.TLC \
  -config baseline-large.cfg -deadlock -workers auto -cleanup \
  MCHierarchicalBudget.tla 2>&1 | tee baseline-large.out

timeout 900 java -Xmx8g -XX:+UseParallelGC -cp "$TLA2TOOLS" tlc2.TLC \
  -config baseline-xl.cfg -deadlock -workers auto -cleanup \
  MCHierarchicalBudget.tla 2>&1 | tee baseline-xl.out
```

## Results

| Config | Expected | Result | Distinct states | Depth | Time |
|---|---|---|---|---|---|
| `baseline.cfg` | all invariants hold | **all hold**, no error | 14,056 (34,987 generated) | 31 | 1 s |
| `baseline-large.cfg` | all invariants hold | **all hold**, no error | 337,673 (1,324,248 generated) | 41 | 5 s |
| `baseline-xl.cfg` | all invariants hold | **all hold**, no error | 6,069,144 (32,993,378 generated) | 51 | 1 min 3 s |

TLA+ tools: TLC2 Version 2026.12.16.022133 (rev 7c00e6c), SANY2 2.2, OpenJDK 21.0.13 (Ubuntu), 14 workers, 3,495 MB heap. Machine: Intel Core Ultra 7 165U, 14 logical CPUs, 15 GiB RAM, Linux 6.18.58.1 on WSL2. Fingerprint collision probability (optimistic): 1.6E-11 for `baseline.cfg`, 1.8E-8 for `baseline-large.cfg` (2.9E-10 based on actual fingerprints), 8.9E-6 for `baseline-xl.cfg` (5.3E-7 based on actual fingerprints; 7,282 MB heap). Run 2026-12-17.
