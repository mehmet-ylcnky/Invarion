# Formal models for spec 02

Spec 02 asks what happens while some sub-agents are cut off from the root. This folder holds its formal evidence. Each result names the strategy it covers. All results are bounded checks on small models, not proofs for every tree and budget.

| Task | Model | Strategy covered | Status |
|---|---|---|---|
| A1 | spec 01's `HierarchicalBudget.tla`, rerun unchanged | Hierarchical (and StaticQuota, its special case without transfers) | **done**: all four configurations give spec 01's results |
| A2 | `OptimisticBudget.tla`, no cut | Optimistic | **done**: overshoot bound 2 holds; hard bound violated, as expected |
| A3 | `OptimisticBudget.tla`, cut and bound search | Optimistic | not started |
| A4 | `SettlementOutbox.tla` | the settlement path of every strategy that settles at the root (Central) | not started |

## A1: why spec 01's model already covers partitions (R7.1)

**Claim.** For Hierarchical, every partition is already a behaviour of spec 01's model, and so are a permanent partition and lost transfer messages. TLC checked all of them when it checked spec 01. No new model is needed for Hierarchical safety during a partition.

**Argument.**

1. **A partition only delays messages.** Writes to a node's own state are local. In the model, `Delegate` (the parent writes `given[c]`), `Return` (the child writes `returned[c]`), `Reserve` and `Settle` change only the acting node's own state. A partition does not prevent them, because each node and its own ledger are co-located (requirements R2.2). A partition prevents only the messages between parent and child, and the model's sync actions, `SyncDown` and `SyncUp`, represent those messages.
2. **No sync is ever forced.** The specification is `Init ∧ [][Next]_vars`, with no fairness condition. A behaviour in which `SyncDown` or `SyncUp` does not happen for any number of steps, or never happens again, is therefore a behaviour of the model. A partition from step `i` to step `j` is one such behaviour: no sync step between `i` and `j`, any other actions in between, and syncs allowed again after `j`. A permanent partition is the special case with no sync step after `i`.
3. **A lost message is a view that skips a value.** A view only moves forward, and `SyncDown(c, v)` and `SyncUp(c, v)` may set it to any value up to the true counter. A message that is lost while a later one arrives is a jump past the lost value. A message that is lost with nothing after it is a view that never catches up. Both are already allowed transitions. A duplicate or reordered message is a jump to a value the view already passed, which `SyncDown` and `SyncUp` do not allow, and which a real receiver ignores by taking the maximum.
4. **TLC explored every reachable state.** Spec 01's runs ended with "0 states left on queue": TLC visited every state reachable within the bounds. Safety properties are checked in every state, so they hold on every finite prefix of every behaviour, including all partition behaviours above. Only the reachable states matter for a safety invariant, not the infinite behaviours.
5. **Hence:** within the bounds, Hierarchical keeps `HierarchySafety`, `CommittedSafety`, `GlobalBudgetSafety` and `Conservation` during and after any partition. During a partition a cut-off node can spend only its own `avail`, because nothing reaches it. Its view of `given` stays conservative, as `ViewsConservative` states.

**What this does not cover.**
- **Liveness.** No property says the cut-off side keeps working, or that views catch up after heal. That is measured in the simulation (R5.1, R5.5), not checked here.
- **Requests and timeouts.** The model has no top-up requests. A parent delegates on its own initiative, so a lost top-up request is simply "no `Delegate`", which is already a behaviour.
- **Settlements at the root.** Central settles at the root over a link that can be cut. The model has no Central and no remote settlement; that path is task A4 (`SettlementOutbox.tla`).
- **Optimistic.** Optimistic is not modelled here; that is task A2 (`OptimisticBudget.tla`).
- **Bounds.** As in spec 01: one tree `r → a → c` and the bounds in `formal/01-baseline/README.md`.

**StaticQuota.** StaticQuota is Hierarchical with no transfer after the initial split: the behaviours in which `Delegate` happens only at the start and `Return` never. Those behaviours are a subset of the model's, so the same result covers it.

## A1: rerun (evidence)

`rerun-spec01.sh` reruns spec 01's four configurations unchanged and compares each with spec 01's recorded result. It writes the new logs to `spec01-rerun/` and leaves spec 01's logs untouched.

```sh
cd ~/multi-agent-iam
TLA2TOOLS=~/tools/tla2tools.jar sh formal/02-partition/rerun-spec01.sh
```

The comparison depends on the kind of run:
- **Passing configuration:** TLC explored the whole state graph, so the distinct states and the depth must be identical.
- **Failing configuration** (`estimate.cfg`): TLC stops at the first violation. With several worker threads, both the number of states explored before it stops and which of the shortest counterexamples it prints depend on thread scheduling. The script therefore compares the violated invariant and the length of the counterexample.

| Config | Distinct states | Depth | Result |
|---|---|---|---|
| `baseline.cfg` | 14,056 | 31 | all invariants hold |
| `baseline-large.cfg` | 337,673 | 41 | all invariants hold |
| `baseline-xl.cfg` | 6,069,144 | 51 | all invariants hold |
| `estimate.cfg` | 739 | 6 | `GlobalBudgetSafety` violated (negative control) |

**Result** (TLC2 2026.12.16, 14 workers): all four configurations give spec 01's results.

| Config | Rerun |
|---|---|
| `baseline.cfg` | 14,056 distinct states, depth 31, all invariants hold |
| `baseline-large.cfg` | 337,673 distinct states, depth 41, all invariants hold |
| `baseline-xl.cfg` | 6,069,144 distinct states, depth 51, all invariants hold |
| `estimate.cfg` | `GlobalBudgetSafety` violated, counterexample of 5 states |

The `estimate.cfg` rerun found a different shortest counterexample than spec 01, after 682 instead of 739 distinct states:
1. `c` reserves 0 for a call that may cost 1.
2. `r` reserves 1 for a call that may cost 2.
3. Both calls settle at their worst case, so 3 is spent against `B = 2`.

It is the same violation by the same mechanism (reserving `w − 1`). The first comparison, by distinct-state count, reported this as a difference. That was a flaw in the script, not in the model, and the script was changed to compare the invariant and the trace length.

## A2: Optimistic without a cut (R7.2)

`OptimisticBudget.tla` models spec 01's Optimistic rule (R3.4): sub-agent `i` admits a call with worst case `w` if `Committed(i) + known[i] + w ≤ B`, where `known[i]` is its view of the others' committed total. `MCOptimisticBudget.tla` binds two sub-agents `s1`, `s2`.

**How the model stands in for time.** The model has no clock. While the channel is up, `sinceSync[i] < S` limits a sub-agent to `S` admissions between two of its syncs; this plays the role of the simulator's sync period (1 s, against calls of 1.9–31 s). `Sync(i)` copies the others' current committed total into `known[i]`. That is the freshest value a real root could report, so the model's views are at least as fresh as the simulator's. `Cut` (task A3) disables `Sync` for the rest of the behaviour and lifts the `S` limit, because time goes on with no syncs.

**Correction to the design.** Design E12 expected the model to pass `GlobalBudgetSafety` without a cut. That was wrong: Optimistic overshoots even with a healthy channel, as spec 01 measured (E6), because a sub-agent does not see the others' admissions since its last sync. So the comparison between "no cut" and "cut" is about the size of the overshoot, not about whether there is one. A2 checks a bound on it; A3 searches for the exact bound with and without a cut.

**Bounds (`nocut.cfg`, `nocut-global.cfg`).**

| Constant | Value | Why this is enough |
|---|---|---|
| `Subs` | `{s1, s2}` | The smallest set in which one sub-agent's view of the others can be stale |
| `B` | 4 | Twice `MaxW`, so two full-size calls fit and a third does not; the overshoot can be smaller than `B` and still visible |
| `MaxW` | 2 | Calls of two sizes, as in spec 01's model |
| `MaxRes` | 4 per sub-agent | Enough calls for a sub-agent alone to reach `B` (4 × 1) and to overshoot with full-size calls (4 × 2 = 8 > `B`) |
| `S` | 1 | The strictest sync: one admission per sync interval |
| `Bound` | 2 | The hypothesis `(|Subs| − 1) · S · MaxW`: with the channel up, a sub-agent misses at most the other's admissions since its last sync, at most `S` calls of up to `MaxW` each |

`OvershootAtMost` checks the committed total (spend plus open worst cases), which bounds the spend, because every open reservation settles at `a ≤ w`.

**Expected.**
- `nocut.cfg`: `TypeOK` and `OvershootAtMost` (`Bound = 2`) hold. If TLC finds a counterexample, the hypothesis is wrong and A3's search gives the real bound.
- `nocut-global.cfg`: `GlobalBudgetSafety` is violated. The trace shows two sub-agents admitting on views that miss each other's last call.

**Run.**

```sh
cd ~/multi-agent-iam/formal/02-partition
timeout 120 java -XX:+UseParallelGC -cp "$TLA2TOOLS" tlc2.TLC \
  -config nocut.cfg -deadlock -workers auto -cleanup -metadir /tmp/tlc-02-nocut \
  MCOptimisticBudget.tla 2>&1 | tee nocut.out

timeout 120 java -XX:+UseParallelGC -cp "$TLA2TOOLS" tlc2.TLC \
  -config nocut-global.cfg -deadlock -workers auto -cleanup -metadir /tmp/tlc-02-nocut-global \
  MCOptimisticBudget.tla 2>&1 | tee nocut-global.out
```

**Results** (TLC2 2026.12.16, 14 workers):

| Config | Distinct states | Depth | Time | Result |
|---|---|---|---|---|
| `nocut.cfg` | 319,513 (2,293,019 generated) | 25 | 5 s | `TypeOK` and `OvershootAtMost` (`Bound = 2`) hold, as expected |
| `nocut-global.cfg` | 3,878 when it stopped | 10 | < 1 s | `GlobalBudgetSafety` violated, as expected; trace of 8 states |

The `nocut-global.cfg` counterexample, with the channel up throughout:

| State | Action | `s1`: committed, view of `s2` | `s2`: committed, view of `s1` | Spent |
|---|---|---|---|---|
| 1 | initial | 0, 0 | 0, 0 | 0 |
| 2 | `s2` admits w = 2 | 0, 0 | 2, 0 | 0 |
| 3 | `s2`'s call settles at 2 | 0, 0 | 2, 0 | 2 |
| 4 | `s2` syncs (sees `s1` = 0) | 0, 0 | 2, 0 | 2 |
| 5 | `s1` admits w = 1: 0 + 0 + 1 ≤ 4, but its view of `s2` is still 0 | 1, 0 | 2, 0 | 2 |
| 6 | `s2` admits w = 2: 2 + 0 + 2 ≤ 4, its view of `s1` was taken before `s1`'s call | 1, 0 | 4, 0 | 2 |
| 7–8 | both calls settle at their worst case | | | **5 > B = 4** |

Each sub-agent admitted exactly one call on a view that missed the other's last activity, which is the most the `S = 1` limit allows. The overshoot is 1, within the hypothesis of 2. Neither sub-agent did anything wrong; the overshoot comes only from views that are one admission old. This is the failure-free overshoot spec 01 measured in simulation (E6: $0.007 ± 0.006 under skewed demand).

What A2 establishes, within these bounds: with the channel up, Optimistic's committed total never exceeds `B + 2` = `B + (|Subs| − 1) · S · MaxW`. The bound is checked, not proved for larger models; task A3's search tests whether 2 is the smallest bound and what a cut does to it.

