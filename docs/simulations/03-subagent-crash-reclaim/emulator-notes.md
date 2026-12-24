# Spec 03 Phase D: emulator notes

Working notes for the Emulator validation section of the report (R8). Emulator: aws-emulator 1.0.1302, AWS SDK for Rust 1.x, strands 0.1.0, the harness of specs 01 and 02 (`crates/emulator-validation`). Every test starts its own emulator, or uses `EMULATOR_ENDPOINT`, and its own table.

## What the tests run

| Task | Test | What it shows |
|---|---|---|
| D1 | `tests/reclaim.rs`, D1 checks | Epochs on the ledger (`src/ledger.rs`). An item's `epoch` attribute is 0 when missing, so spec 01's and 02's items and operations are unchanged. `reserve_epoch`, `reserve_keyed_epoch` and `top_up_epoch` add "the item's epoch is the request's" to their condition and report `StaleEpoch` (or, for a top-up, no grant) when it fails. Central's reservation at the root carries a ConditionCheck on the sub-agent's own item, and its `res#` item records the sub-agent and the epoch. `revoke` is one transaction: the child moves to the next epoch with `avail = 0`, on the condition that it holds the epoch and the `avail` just read, and the parent gets that `avail`. |
| D2 | `tests/reclaim.rs`, D2 checks | A crash. Central and Hierarchical with concurrent workers and real Converse calls, at 3 sub-agents × 3 workers with sub-agent 0 crashed, and at the simulation's 10 × 5 with sub-agents 0–2 crashed. The victims' workers stop at a barrier after their model call, before settling, and never run again. The controller revokes each victim twice, then charges each open reservation of epoch 0 at `w`, twice. The other sub-agents run on until no ledger admits another call. |
| D3 | `tests/reclaim.rs`, D3 checks | A false suspicion. As D2, but the victims' workers carry on after the barrier: they settle their calls in flight late and keep making requests with epoch 0. A replacement with epoch 1 starts next to them at each victim. |
| D4 | `tests/strands_reclaim.rs` | Spec 02 D4's Strands orchestrator with 3 sub-agents as tools, each with its own ledger topped up from the orchestrator's. After round 3, `worker_1` is killed: the orchestrator never calls it again, revokes its ledger (twice), and the other two run on until the orchestrator is denied. |

Specs 01's and 02's emulator tests (`ledger`, `partition`, `strands_partition`) pass unchanged after the Phase D changes. The only change to shared code is new methods on `Ledgers`; the existing ones are untouched.

## Results (one run each, 2026-12-24)

Every check passed at both team sizes and for both strategies. A call reserves `w` = 1,299 µ$.

| Run | Calls | Money back at revocation | Calls in flight, charged at `w` | Stale requests (D3) | Replacement calls (D3) | Spent of B |
|---|---|---|---|---|---|---|
| D2 Central 3 × 3 | 43 | 0 µ$ | 3, 3,897 µ$ | | | 28,737 of 30,000 |
| D3 Central 3 × 3 | 43 | 0 µ$ | 3, 3,897 µ$ | 21 | 8 | 28,737 of 30,000 |
| D2 Hierarchical 3 × 3 | 42 | 2,982 µ$ | 3, 3,897 µ$ | | | 28,116 of 30,000 |
| D3 Hierarchical 3 × 3 | 39 | 2,982 µ$ | 3, 3,897 µ$ | 21 | 10 | 26,253 of 30,000 |
| D2 Central 10 × 5 | 249 | 0 µ$ | 15, 19,485 µ$ | | | 164,799 of 166,000 |
| D3 Central 10 × 5 | 249 | 0 µ$ | 15, 19,485 µ$ | 135 | 47 | 164,799 of 166,000 |
| D2 Hierarchical 10 × 5 | 234 | 12,276 µ$ | 15, 19,485 µ$ | | | 155,484 of 166,000 |
| D3 Hierarchical 10 × 5 | 226 | 16,426 µ$ | 15, 19,485 µ$ | 135 | 55 | 150,516 of 166,000 |

In every run:
- Each revocation was sent twice; the second found the epoch already moved and applied nothing. Central's sub-agents hold no money of their own, so their revocation returns 0 and only fences off their epoch.
- Each open reservation of the old epoch was charged at `w` once; a second charge applied nothing.
- Σ spent + Σ reserved ≤ B, nothing was left reserved, every avail ≥ 0, and the ledgers hold B.
- Σ spent equals what the calls settled plus what was charged at `w`, so no call was charged twice.
- Converse calls sent equal successful reservations, and no write was retried after a transaction conflict.
- D2: the crashed sub-agents' ledgers end with nothing available or reserved.
- D3: every request of the old incarnation was refused as `StaleEpoch` and sent no Converse call. Its late settlements found the reservations already charged and applied nothing. Every call the victims made after the revocation came from the replacement.

**D4 Strands** (16 rounds: 3 with three sub-agents, 13 with two):
- The revocation returned `worker_1`'s 5,155 µ$ to the orchestrator once, although sent twice. A top-up sent to the revoked ledger was refused.
- `worker_1` made 3 model calls, all before the kill, and its ledger ends with nothing available or reserved (1,845 µ$ spent).
- The returned money was reused: the orchestrator ended with 1,255 µ$ available, less than the 5,155 µ$ it got back.
- No overshoot: spent $0.0572 of $0.072, nothing left reserved, every avail ≥ 0, and the ledgers hold B.
- All 9 top-ups were applied once although sent twice. Each agent's ledger spend equals what its plugin settled, and model calls sent equal reservations for every agent (30, 15, 3 and 15).

## Findings

- **Correctness, not scale.** As in spec 02, these tests check protocol properties: a revocation moves the money once, an old epoch is refused before any call is sent, a call is charged once, nothing is overspent. One crashed sub-agent next to healthy ones is enough to break any of them, which the 3 × 3 team covers; the 10 × 5 runs repeat the checks with the simulation's team. How much money is stranded, for how long, and what that costs in utilization come from the simulation. Each emulator test is one run, so its counts are examples, not estimates.
- **The late settlement applies nothing, by design.** Design 3.4 says a settlement of an old-epoch call "is still applied once". With Q4's rule, the root charges each open reservation at `w` when it revokes, keyed by reservation id; the late settlement of the same id then finds no reservation and applies nothing. Each call is charged exactly once, at `w` rather than at its actual cost. The excess (here `w` minus about $0.0006 a call) is the overcharge E3 measures in the simulation.
- **Detection is not tested here.** The controller knows which sub-agents it crashed and revokes them at once. Heartbeats and the timeout `T_detect` exist only in the simulator and the TLA+ model. The emulator tests the revocation and fencing that follow a detection, right or wrong.
- **Transaction conflicts are retried, but the emulator produced none.** The new writes use spec 02's retry after `TransactionConflict` (8 tries, back-off 10, 20, 40 … ms); a retried top-up keeps its token. No run reported a conflict, so the retry path is still not exercised.
- **Top-up tokens are account-wide.** DynamoDB's client request token is scoped to the account, not the table, for 10 minutes, and has at most 36 characters. The first version of `tests/reclaim.rs` reused the same tokens in two teams with different tables and got `IdempotentParameterMismatchException`. Each team now has a short tag in its tokens.
- **Round-based, not timed.** The crash falls at a barrier between the victims' model calls and their settlements; D4's kill falls between rounds. Counts vary with scheduling from run to run; what the checks assert does not.

## Limit (R8)

All ledgers live in one local emulator, and a crash is a worker task that stops. This tests the ledger's reaction to a sub-agent that never settles and to an incarnation that keeps running after its revocation. It does not test a process that dies while a transaction is in progress (a `TransactWriteItems` either commits or not, which the emulator does not let us interrupt), detection over a real network, or DynamoDB's own availability.
