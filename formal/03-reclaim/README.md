# Formal evidence for spec 03: sub-agent crash and reclaim

Each result names the strategy it covers. All results are bounded checks on small models, not proofs for every tree and budget.

| Task | Model | Covers | Status |
|---|---|---|---|
| A1 | specs 01 and 02, rerun unchanged | Hierarchical, Optimistic, Central's outbox | **done**: every configuration gives its recorded result |
| A2 | `ReclaimBudget.tla`, `MCReclaimBudget.tla` | Hierarchical with crash, revocation and epochs | **done**: model written; parses; smoke check passes |
| A3–A4 | `reclaim*.cfg` | Hierarchical | to do |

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
