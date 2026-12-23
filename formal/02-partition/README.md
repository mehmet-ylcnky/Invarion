# Formal models for spec 02

Spec 02 asks what happens while some sub-agents are cut off from the root. This folder holds its formal evidence. Each result names the strategy it covers. All results are bounded checks on small models, not proofs for every tree and budget.

| Task | Model | Strategy covered | Status |
|---|---|---|---|
| A1 | spec 01's `HierarchicalBudget.tla`, rerun unchanged | Hierarchical (and StaticQuota, its special case without transfers) | **done**: all four configurations give spec 01's results |
| A2 | `OptimisticBudget.tla`, no cut | Optimistic | **done**: overshoot bound 2 holds; hard bound violated, as expected |
| A3 | `OptimisticBudget.tla`, cut and bound search | Optimistic | **done**: smallest bound 2 without a cut, 4 with one; corrected bound `CutBound` holds |
| A4 | `SettlementOutbox.tla` | the settlement path of every strategy that settles at the root (Central) | **done**: safety and liveness hold with tombstones; without them liveness fails, as expected |
| A5 | `export_trace.py formal/02-partition` → `tlc.json` | (all of the above, for the slides) | **done**: 18 runs, 4 counterexamples; spec 01's file unchanged |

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

## A3: Optimistic with a cut, and the overshoot bound (R7.2, R7.3)

Same model and bounds as A2, with `CutAllowed = TRUE`. `Cut` may happen at any point of a behaviour, including at the start and after an overshoot, and disables `Sync` for good.

**Three checks.**

| Check | What it tests | Expected |
|---|---|---|
| `cut.cfg` | `OvershootAtMost` with `Bound = 2`, the bound that holds without a cut | violated: a cut lets the overshoot grow past the no-cut bound |
| `find-bound.sh` | the smallest `k` with `OvershootAtMost` (committed total ≤ `B + k`), without and with a cut | no cut: `k = 2`. Cut: `k = 4 = B`, because each sub-agent alone can commit up to `B` (every admission keeps its own committed + view ≤ `B`), so the total cannot exceed 2B |
| `cut-bound.cfg` | `CutBound`: after a cut, committed total ≤ `B + 2 + max(0, B − k0)`, where `k0` is the sum of the sub-agents' views at the cut | holds |

### First run (before the correction)

| Check | Result |
|---|---|
| `cut.cfg` | **violated, as expected.** Trace of 6 states: `s1` admits 1 and `s2` admits 2 on views of 0, then the cut, then `s1` admits 2 and `s2` admits 2 more on the same frozen views. Committed 7 = `B + 3`, above the no-cut bound of `B + 2` |
| `find-bound.sh` | no cut: **smallest k = 2** (0 and 1 violated, 2 holds), confirming A2's bound is also the smallest. Cut: 0–3 violated, then **k = 4 timed out** at 120 s after 3.2 million distinct states, with 0.9 million still queued |
| `cut-bound.cfg` (first version) | **violated.** The first version used `c0`, the true committed total at the cut, as the design's section 1 did. TLC's trace: `s1` and `s2` each admit 2 on views of 0, `s1`'s call settles, then the cut, with `c0 = 4 = B`. So the formula allowed no extra overshoot. Then `s1` admits 1 and `s2` admits 2, still on views of 0: committed 7 > `B + 2 + 0` |

### What the `CutBound` counterexample corrects

After a cut, each side admits on its **frozen view**, not on the true total. The extra overshoot is therefore bounded by the budget the sides **believe** is free, `B − k0`, where `k0` is the sum of their views at the cut. It is not bounded by `B − c0`. The two differ by how stale the views were at the moment of the cut. In the trace they were stale by everything (views 0, true total 4). The design's formula assumed views were current at the cut.

Without a cut, each view misses at most the other's admissions since its last sync. So `c0 − k0` is at most `|Subs| · (|Subs| − 1) · S · MaxW` (4 here), and in the simulator it is the calls admitted in one sync interval. The corrected bound in the simulator's terms is therefore `B − C₀` plus the calls admitted in the last sync interval before the cut. For design E8 that adds a few calls (about $0.1) to bounds of $2.6 and $8, so the expected numbers do not change. The formula in the design is corrected after the rerun.

### Changes for the rerun

- **`OptimisticBudget.tla`:**
  - `c0` is replaced by `k0` (the sum of the views at the cut), and `CutBound` uses `B − k0`.
  - `sinceSync` is frozen at 0 once the channel is cut. After a cut it is no longer checked, so freezing it changes no behaviour, only the number of distinct states.
- **`MCOptimisticBudget.tla`:** defines `MCSymmetry`. The two sub-agents are interchangeable, so TLC may treat states that only swap them as one. TLC accepts symmetry only over model values, so the cut configs set `Subs = {s1, s2}` (model values) instead of the strings in `MCSubs`. The no-cut configs keep the strings, so A2's runs stay as they were.
- **Configs and script:**
  - `cut.cfg` and `cut-bound.cfg` use the symmetry.
  - `find-bound.sh` uses it for the cut runs and gives them 900 s and an 8 GB heap.
- A2's results stay valid: the no-cut behaviours and invariants are unchanged.

**Run** (the cut search may take several minutes for k = 4):

```sh
cd ~/multi-agent-iam/formal/02-partition
timeout 120 java -XX:+UseParallelGC -cp "$TLA2TOOLS" tlc2.TLC \
  -config cut.cfg -deadlock -workers auto -cleanup -metadir /tmp/tlc-02-cut \
  MCOptimisticBudget.tla 2>&1 | tee cut.out

timeout 900 java -Xmx8g -XX:+UseParallelGC -cp "$TLA2TOOLS" tlc2.TLC \
  -config cut-bound.cfg -deadlock -workers auto -cleanup -metadir /tmp/tlc-02-cut-bound \
  MCOptimisticBudget.tla 2>&1 | tee cut-bound.out

sh find-bound.sh
```

### Results of the rerun (TLC2 2026.12.16, 14 workers)

| Check | Distinct states | Depth | Time | Result |
|---|---|---|---|---|
| `cut.cfg` | 685 when it stopped | 8 | < 1 s | `OvershootAtMost` (`Bound = 2`) **violated, as expected**; trace of 6 states |
| `cut-bound.cfg` | 303,838 (symmetry) | 26 | 3 s | `CutBound` **holds** |
| `find-bound.sh`, no cut | 319,513 at k = 2 | 25 | 3 s | **smallest k = 2**: k = 0 and 1 violated, k = 2 holds |
| `find-bound.sh`, cut | 303,838 at k = 4 (symmetry) | 26 | 4 s | **smallest k = 4 = B**: k = 0–3 violated, k = 4 holds |

The `cut.cfg` trace:
1. `s1` and `s2` each admit 2 on views of 0. That is allowed: each believes the other has committed nothing.
2. The channel is cut, freezing both views at 0.
3. `s1` admits 1 and `s2` admits 2 on the same frozen views. Committed 7 = `B + 3`, past the no-cut bound of `B + 2`.

The symmetry reduction removed the timeout: the cut search at k = 4 needed 4 s instead of more than 120 s.

### What A3 establishes, within these bounds

- **Without a cut:** Optimistic's committed total exceeds `B` by at most 2 = `(|Subs| − 1) · S · MaxW`, and 2 is reached. The bound is tight.
- **With a cut:** the overshoot can reach `B` (here 4), twice the no-cut bound, and no more. Each sub-agent alone stays within `B`, so with two sub-agents the total stays within 2B.
- **The corrected bound holds:** after a cut, committed total ≤ `B + 2 + max(0, B − k0)`. What limits the extra overshoot is the budget the sides believe is free at the cut, through their views, not the budget that is truly free. Design section 1 and E8 are corrected accordingly (the numbers in E8 do not change).

These are checks on two sub-agents with `B = 4`, not proofs for larger teams or budgets.

## A4: the settlement outbox (R7.4)

`SettlementOutbox.tla` models the path that spec 01's model does not have: a sender that is admitted and settled by a remote root (Central), across a link that goes down once and heals once. It covers spec 02's rules for lost messages (requirements R3.1, R3.5, R3.6), in every order of events:

- The sender requests a reservation for each id with its worst case `w`, and waits for the reply.
- **Timeout.** On its timeout the sender gives up for good. It never starts the call, ignores a late reply, and queues `release(id)`. The timer may fire while the reply is still on its way.
- **Settlement.** Otherwise the call runs and the sender queues `settle(id, a)` with `0 ≤ a ≤ w`.
- **Outbox.** The outbox re-sends each message until it is acknowledged.
- **Idempotent apply.** The root applies a settle or release only if the id is open, and acknowledges it either way.
- **Losses and delays.** Messages, replies and acknowledgements are lost only while the link is down. Otherwise they arrive in any order, possibly long after they were sent.

**A gap the model is built to show: the tombstone.** The design says a release for an id the root never reserved "changes nothing". That is not enough when a request can arrive after its own release. If it does, the root reserves `w` for a sender that gave up long ago and will never send a settlement, so `w` is held forever. That is safe, but it is lost budget. The fix is for the root to remember such ids (a tombstone) and deny a request that comes later. The constant `Tombstone` switches it on and off:

| Config | `Tombstone` | Expected |
|---|---|---|
| `outbox.cfg` | TRUE | every invariant holds, and `Liveness` holds |
| `outbox-notomb.cfg` | FALSE | every invariant still holds (held money is safe), but **`Liveness` is violated**: TLC should find a request delivered after its release, with `w` stuck at the root |

The simulator cannot produce this order: its latencies are fixed and below the 2 s timeout, so a request either arrives before the timeout or is lost. A real network can delay a request past the timeout. Requirements R3.1 and the design are updated to include the tombstone.

**Checked properties.**

| Property | Meaning |
|---|---|
| `AppliedAtMostOnce` | each id changes the root's state at most once, however often its settle or release is re-sent or duplicated |
| `CommittedSafety`, `GlobalBudgetSafety` | `spent + reserved ≤ B`, `spent ≤ B` |
| `Conservation` | `avail + reserved + spent = B`; the outbox holds no money, because the root keeps `w` reserved until a settle or release is applied |
| `NeverReleaseARunningCall` | a reservation is released only for a call that never started |
| `ChargedOnlyIfItRan` | only a call that ran is settled |
| `Liveness` | `<>[]Drained`: eventually no reservation is held, no outbox message is pending and no request is unanswered, for good |

**Fairness** (needed for `Liveness`). The model assumes weak fairness of the heal, of every delivery, of re-sending, of the timeout and of the end of a running call. Requests, the cut and losses are not fair: a behaviour may stop requesting, may never be cut, and need not lose anything. So the liveness result means that once the link has healed and messages are delivered, everything drains. It says nothing about how fast.

**Bounds.**

| Constant | Value | Why this is enough |
|---|---|---|
| `Ids` | `{1, 2}` | Two reservations, so one can be settled while the other is released, and their messages can interleave |
| `B` | 2 | Both can be admitted with `w = 1`, or one with `w = 2` while the other is denied |
| `MaxW` | 2 | A settle at `a < w` and at `a = w`, and a denial for lack of budget |

The link goes down at most once and heals at most once, at any point. This is a check on one sender with two reservations, not a proof for many senders.

**Run** (liveness checking is slower than safety checking; both should finish within the limit):

```sh
cd ~/multi-agent-iam/formal/02-partition
timeout 900 java -Xmx8g -XX:+UseParallelGC -cp "$TLA2TOOLS" tlc2.TLC \
  -config outbox.cfg -deadlock -workers auto -cleanup -metadir /tmp/tlc-02-outbox \
  SettlementOutbox.tla 2>&1 | tee outbox.out

timeout 900 java -Xmx8g -XX:+UseParallelGC -cp "$TLA2TOOLS" tlc2.TLC \
  -config outbox-notomb.cfg -deadlock -workers auto -cleanup -metadir /tmp/tlc-02-outbox-notomb \
  SettlementOutbox.tla 2>&1 | tee outbox-notomb.out
```

**Results** (TLC2 2026.12.16, 14 workers):

| Config | Distinct states | Depth | Time | Result |
|---|---|---|---|---|
| `outbox.cfg` | 50,576 (192,250 generated) | 21 | 2 s | every invariant holds, and `Liveness` holds |
| `outbox-notomb.cfg` | 51,688 (197,176 generated) | 21 | 2 s | every invariant holds; **`Liveness` violated, as expected**; counterexample of 17 states, then stuttering |

The `outbox-notomb.cfg` counterexample, shortened (B = 2):

| States | What happens |
|---|---|
| 2–3 | The sender requests id 2 and id 1, both with `w = 2`. |
| 4 | The root reserves id 1. Id 2's request is still on its way. |
| 5 | Id 2's timer fires; the sender gives up on it and queues `release(2)`. |
| 6 | Id 1's reply arrives; its call runs. |
| 7–9 | The link goes down, id 1's call ends (`settle(1, 0)` queued), the link heals. |
| 10–13 | `settle(1)` is delivered, applied and acknowledged. `release(2)` is delivered too, but id 2 is not open at the root, so it changes nothing; its acknowledgement removes it from the outbox. |
| 15 | Id 2's request finally reaches the root, which reserves `w = 2`: `avail` drops to 0. |
| 16–17 | The reply is ignored (the sender gave up), and nothing is left to send. |
| 18 | Stuttering: the reservation is held forever, with no settle or release left to free it. |

Every safety invariant still holds in that trace: the money is held, not lost or overspent. Liveness fails, and in this small model the stuck reservation is the whole budget, so no further call could ever be admitted. With tombstones, step 13 records id 2, and the request in step 15 is denied.

What A4 establishes, within these bounds:
- **Applied once:** a settlement or release made during a partition is applied exactly once after heal, however often it is re-sent or duplicated.
- **Budget safety:** the budget is never exceeded, and no money is lost or created.
- **No wrong release:** a running call's reservation is never released.
- **Drains, with tombstones:** after heal, everything eventually drains.
- **Tombstones are required.** Without them, a request delayed past its own timeout holds its worst case at the root forever. The simulator's fixed latencies cannot produce that order; a real network can, so the emulator ledger (task D1) and the simulator (task B4) both include tombstones.

## A5: results for the slides (`tlc.json`)

`formal/01-baseline/export_trace.py` now takes the model folder as an argument and writes that study's `tlc.json`:

| Folder | Output | Contents |
|---|---|---|
| `formal/01-baseline` (default) | `docs/simulations/01-central-vs-local-baseline/tlc.json` | as before, unchanged: state counts and the `estimate.out` counterexample reduced to the root ledger |
| `formal/02-partition` | `docs/simulations/02-network-partition/tlc.json` | every log in this folder, `spec01-rerun/` and `bound-search/` (model, states, depth, complete or not, violated properties); the smallest overshoot bound per mode from `bound-search/`; every counterexample in this folder and in `spec01-rerun/`, with each state's variables converted from TLC's notation to JSON |

The converter reads records (`[a |-> 1]`), functions (`(s1 :> 0 @@ s2 :> 0)`), sequences, sets, strings, integers, booleans and model values. It stops on anything it cannot read, rather than writing a partial file. The script checks the bound search the same way `find-bound.sh` does: the smallest `k` must hold, and every smaller `k` must be violated.

Only the Markdown files in `docs/simulations/02-network-partition/` are published (`.gitignore`), like spec 01's, so `tlc.json` stays local.

**Run**, and check that spec 01's file did not change:

```sh
cd ~/multi-agent-iam
cp docs/simulations/01-central-vs-local-baseline/tlc.json /tmp/tlc-spec01-before.json
python3 formal/01-baseline/export_trace.py
cmp docs/simulations/01-central-vs-local-baseline/tlc.json /tmp/tlc-spec01-before.json && echo "spec 01 tlc.json unchanged"
python3 formal/01-baseline/export_trace.py formal/02-partition
```

Expected:
- `spec 01 tlc.json unchanged`.
- For spec 02: `18 runs, 4 counterexamples, smallest bounds {'nocut': 2, 'cut': 4}`. The 18 runs are the 6 logs in this folder, the 4 in `spec01-rerun/` and the 8 in `bound-search/` (k = 0–2 without a cut, 0–4 with one). The 4 counterexamples are `nocut-global`, `cut`, `outbox-notomb` and `spec01-rerun/estimate`.

**Result:** spec 01's `tlc.json` is byte-identical to the one written before the change (`cmp`). Spec 02's has 18 runs, 4 counterexamples, and smallest bounds `{'nocut': 2, 'cut': 4}`, as expected.

