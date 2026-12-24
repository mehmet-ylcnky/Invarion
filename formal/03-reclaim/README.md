# Formal evidence for spec 03: sub-agent crash and reclaim

Each result names the strategy it covers. All results are bounded checks on small models, not proofs for every tree and budget.

| Task | Model | Covers | Status |
|---|---|---|---|
| A1 | specs 01 and 02, rerun unchanged | Hierarchical, Optimistic, Central's outbox | **done**: every configuration gives its recorded result |
| A2 | `ReclaimBudget.tla`, `MCReclaimBudget.tla` | Hierarchical with crash, revocation and epochs | **done**: model written; parses; smoke check passes |
| A3 | `reclaim.cfg`, `reclaim-noepoch.cfg`, `reclaim-noepoch-budget.cfg` | Hierarchical | **done**: with epochs every invariant holds; without, the budget invariants hold and `NoStaleAdmit` fails |
| A4 | `reclaim-live.cfg`, `reclaim-live-noforward.cfg` | Hierarchical | **done**: `ReclaimLiveness` holds; without the two reclaim rules it fails |
| A5 | `export_trace.py formal/03-reclaim` | (all of the above, for the slides) | **done**: 16 runs, 2 counterexamples; spec 01's and 02's files unchanged |

## A1: regression reruns (R7.5)

`rerun-regression.sh` reruns the 10 TLC configurations of specs 01 and 02 unchanged and compares each with its recorded log. New logs go to `regression/<study>/`; the recorded logs are not touched. Spec 02's bound search (`formal/02-partition/find-bound.sh`) is not rerun: `cut-bound.cfg`, which checks the corrected bound, is.

```sh
cd ~/multi-agent-iam/formal/03-reclaim
TLA2TOOLS=~/tools/tla2tools.jar sh rerun-regression.sh
```

**Rule.**
- **Passing configuration:** the same distinct states and depth, since TLC explored the whole state graph.
- **Failing configuration:** the same violated property.

The counterexample is not compared: TLC picks a random fingerprint seed and runs 14 workers, so the trace it reports first changes from run to run. The first version of this script also compared trace lengths. It reported three differences (5 → 6, 6 → 7 and 18 → 17 states), each of them the same violation by the same mechanism, so the rule was corrected. Spec 02's `rerun-spec01.sh` still compares lengths, and only matched in its own run by chance.

**Results** (TLC2 2026.12.16, 14 workers, 2026-12-24):

| Study | Config | Recorded | Now |
|---|---|---|---|
| 01 | `baseline` | 14,056 states, depth 31 | same |
| 01 | `baseline-large` | 337,673, depth 41 | same |
| 01 | `baseline-xl` | 6,069,144, depth 51 | same |
| 01 | `estimate` | `GlobalBudgetSafety` violated, 5 states | violated, 6 states: reserve 1 for a call of up to 2, reserve 1 at the child, reserve 1 for a call of up to 2, both settle at their worst case |
| 02 | `nocut` | 319,513, depth 25 | same |
| 02 | `nocut-global` | `GlobalBudgetSafety` violated, 8 states | violated, 8 states |
| 02 | `cut` | `OvershootAtMost` violated, 6 states | violated, 7 states: an extra settle before the cut, then the same frozen-view admissions to `B + 3` |
| 02 | `cut-bound` | 303,838, depth 26 | same |
| 02 | `outbox` | 50,576, depth 21 | same |
| 02 | `outbox-notomb` | `Liveness` violated, 18 states | violated, 17 states: the same mechanism with other details. The request for id 1 is lost during the cut; id 2's request is delayed past its own release, as before, and after heal the root holds id 2 for a sender that gave up, with no tombstone |

## A2: the model (R7.1)

`ReclaimBudget.tla` is spec 01's `HierarchicalBudget.tla` plus crash, revocation and epochs. Spec 01's file is not changed. `MCReclaimBudget.tla` binds the same tree, r → a → c.

| Addition | Meaning |
|---|---|
| `epoch[n]` | the ledger's epoch; the root's stays 0, because the root is never revoked |
| `live[n]` | the epochs of the incarnations still running at `n`; starts as `{0}` |
| `Reserve(n, w, e)` | incarnation `e` asks to admit a call; with `Epochs = TRUE` only if `e = epoch[n]`. Each reservation records its epoch |
| `Crash(c, e)` | incarnation `e` of `c` stops for good; its open reservations stay |
| `Revoke(c)` | enabled at any time, so it covers a real crash and a false suspicion. In one step at `c`'s ledger: `epoch[c] + 1`, and `c`'s whole `avail` goes back through `returned[c]`. The parent learns it through `SyncUp`, so it is in flight until then. Open reservations stay |
| `Restart(c)` | a replacement: a new incarnation with `c`'s current epoch |
| `Settle` | unchanged, and allowed for reservations of any epoch. Its range `a ∈ 0..w` covers both a late settlement and the root charging a revoked reservation at `w` |
| `stale` | ghost flag, set when a call is admitted for an epoch that is no longer current. `NoStaleAdmit == ~stale` |

Only admissions carry epochs, because `NoStaleAdmit` is about who may start a call. A stale incarnation's `Delegate` and `Return` only move money between ledgers, which the budget invariants cover either way.

**Smoke check** (`smoke.cfg`, smallest bounds: `B = 1`, `MaxW = 1`, `MaxRes = 1`, `MaxCounter = 2`, `MaxEpoch = 1`): SANY parses both modules. With `Epochs = TRUE`, TLC explores 23,296 distinct states, depth 29, and every invariant holds. The real checks, with spec 01's bounds, are task A3.

**Found while checking that the stale case is reachable** (`Epochs = FALSE`, same bounds, one worker): TLC's 5-state trace is

1. the root delegates 1 to `a`;
2. the root revokes `a` before the delegation arrives, so `a`'s ledger has nothing to return;
3. the delegation arrives at the revoked ledger;
4. `a`'s old incarnation reserves it.

So money that is in flight to a node when it is revoked lands in the revoked ledger. With epochs it is safe there, but only a replacement or another revocation can use it. This is a stranding case for the liveness check (task A4), and the simulator's revocation must handle a grant in flight at revocation time (task B4).

## A3: safety with and without epochs (R7.2, R7.3)

**Two protocol rules added after A2.** The A2 finding (money that reaches a revoked ledger stays there) needs a rule, not only a note. `ReclaimBudget.tla` now has:
- **Sent on:** while a node is revoked and no replacement has started (`Orphaned`), any money that reaches its ledger is passed to the parent at once, through `returned`. That covers a delegation in flight at the revocation, the refund of a late settlement, and a grandchild's return.
- **No new money for a revoked node:** the parent delegates to a node only while its current incarnation exists.

`Forward = FALSE` turns both rules off (the negative control of A4). `Replace = FALSE` disables replacements.

**Bounds** (spec 01's baseline, plus one revocation per node):

| Constant | Value | Why this is enough |
|---|---|---|
| tree | r → a → c | as spec 01: a middle node that is revoked while it has a child, and a leaf |
| `B`, `MaxW` | 2, 2 | as spec 01: two calls of 1 or one of 2, so a revoked node can hold money and have a call open |
| `MaxRes` | 2 per node | one reservation before the revocation and one after it, by either incarnation |
| `MaxCounter` | 3 | as spec 01: a delegation, a revocation's return and a refill all fit |
| `MaxEpoch` | 1 | one revocation per node. A stale admission needs one revocation; a second one repeats the same steps |
| `Replace` | TRUE | a replacement, so the root may refill the ledger the old incarnation can still reach |

**Results** (TLC2 2026.12.16, 14 workers):

| Config | Epochs | Distinct states | Depth | Time | Result |
|---|---|---|---|---|---|
| `reclaim.cfg` | on | 956,696 | 37 | 14 s | every invariant holds: `TypeOK`, `ViewsConservative`, `AvailNonNegative`, `HierarchySafety`, `CommittedSafety`, `GlobalBudgetSafety`, `Conservation`, `NoStaleAdmit` |
| `reclaim-noepoch-budget.cfg` | off | 1,563,544 | 37 | 27 s | every budget invariant holds (`NoStaleAdmit` not checked, so TLC explores everything) |
| `reclaim-noepoch.cfg` | off | 1,768 when it stopped | 10 | 1 s | **`NoStaleAdmit` violated**, as expected |

The `reclaim-noepoch.cfg` counterexample, 6 states:
1. the root delegates 1 to `a`;
2. the root revokes `a` before the delegation arrives (a false suspicion: `a`'s incarnation 0 is still running);
3. a replacement, incarnation 1, starts on `a`'s ledger;
4. the delegation arrives, for the replacement;
5. incarnation 0 reserves it.

Without epochs, the old incarnation spends money meant for its replacement. With epochs the same reservation is refused, and nothing in the budget invariants depends on it. This re-establishes the finding of `docs/research/02-system-model.md` section 6: epochs protect who may spend, not the total.

## A4: reclaim liveness (R7.4)

`ReclaimLiveness`: whenever a child is dead (no incarnation runs), eventually nothing is left available or reserved at it and nothing is in flight to or from it. It is checked under `LiveSpec`, which adds weak fairness of:
- revoking a dead child (the failure detector eventually acts);
- delivering each transfer (`SyncDown`, `SyncUp`);
- the root charging each stale reservation at its worst case.

Bounds are one step below A3 (`MaxRes = 1`, `MaxCounter = 2`), because liveness checking explores the behaviour graph, not only the states. `Replace = FALSE`: a replacement that crashed in turn would need a second revocation, which `MaxEpoch = 1` does not allow.

| Config | Rules | Distinct states | Depth | Result |
|---|---|---|---|---|
| `reclaim-live.cfg` | on | 15,392 | 23 | `ReclaimLiveness` and the invariants hold |
| `reclaim-live-noforward.cfg` | off | 18,368 | 22 | **`ReclaimLiveness` violated**, as expected |

The negative control's trace (15 states): `a` is revoked and crashes; the root then delegates 2 to it anyway; the money arrives at the revoked ledger, and `a` ends with 1 available forever, since its one revocation is used up. With the two rules, that delegation is not sent, and anything already on its way is passed back.

What A3 and A4 establish, within these bounds, for **Hierarchical**:
- revocation at any time, of a crashed or a live child, keeps every budget invariant, with or without epochs;
- epochs are what keeps a revoked incarnation from spending;
- with the two rules, a dead child's money always gets back to the parent.

These are checks on a three-node tree with `B = 2`, not proofs for larger trees or budgets.

## A5: results for the slides

`python3 formal/01-baseline/export_trace.py formal/03-reclaim` writes `docs/simulations/03-subagent-crash-reclaim/tlc.json`:
- the counts and verdict of every log in this folder and in `regression/`;
- the counterexamples of this folder's own logs, converted to JSON.

Spec 01's and spec 02's `tlc.json` are byte-identical after the change.
