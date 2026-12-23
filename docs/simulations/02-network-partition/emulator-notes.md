# Spec 02 Phase D: emulator notes

Working notes for the Emulator validation section of the report (R8). Emulator: aws-emulator 1.0.1302, AWS SDK for Rust 1.x, strands 0.1.0, the harness of spec 01 Phase D (`crates/emulator-validation`). Every test starts its own emulator, or uses `EMULATOR_ENDPOINT`, and its own table.

## What the tests run

| Task | Test | What it shows |
|---|---|---|
| D1 | `tests/partition.rs`, D1 checks | Keyed ledger operations (`src/ledger.rs`). `reserve_keyed` writes `res#<id>` in the transaction that reserves, and fails if `tomb#<id>` exists. `settle_keyed` and `release_keyed` delete `res#<id>` on the condition that it exists. A second settle or release of an id applies nothing. A release for an id with no reservation writes `tomb#<id>`, in a transaction that checks `res#<id>` is still absent, and a later reserve with that id is denied. |
| D2 | `src/partition.rs` unit tests; `tests/partition.rs`, D2 check | The fault layer `PartitionedLedger` and the in-memory `Outbox`. While a sub-agent is cut off, all 7 operation kinds on the root's ledger fail with a synthetic timeout and are not sent; its own ledger and the other sub-agents are unaffected. After heal, a flush applies each entry once, and sending the same entries again applies nothing. |
| D3 | `tests/partition.rs`, D3 checks | Central and Hierarchical with concurrent workers and real Converse calls, at two team sizes: 3 sub-agents × 3 workers with sub-agent 0 cut off, and the simulation's team of 10 × 5 with sub-agents 0–2 cut off. The cut lasts 3 rounds and starts in the middle of the cut-off side's calls; then the rounds continue until no ledger can admit another call. At heal, each cut-off Hierarchical sub-agent sends a top-up request at once. |
| D4 | `tests/strands_partition.rs` | Spec 01 D7's Strands orchestrator with 3 sub-agents as tools. Each sub-agent tops up from the orchestrator's ledger through `PartitionedLedger`, and `worker_1` is cut for 15 of 35 rounds. |

Spec 01's ledger, llm and strands tests pass after the Phase D changes, with the same results. The changes to shared code are the keyed operations, `Ledgers::new`, `Llm::converse` (the sending half of `Llm::call`), and the retries after a transaction conflict in every ledger write.

## Results (one run each, 2026-12-23; the 10 × 5 runs and the conflict retries were added 2026-12-24)

**D3 Central** (47 calls, 37 denials, 6 unavailable):
- The cut-off side sent no Converse call while cut. 3 calls were in flight when the cut started.
- Their 3 settlements timed out, waited in the outbox, and were applied once after heal.
- The 6 releases of unavailable attempts were tombstoned: their requests had never been sent.
- A second flush applied nothing (3 already applied, 6 tombstoned) and left every ledger unchanged.
- Σ spent + Σ reserved ≤ B, nothing left reserved, conservation held, and Σ spent equals the actual cost of the calls, so each call was charged once.
- Converse calls sent equal successful reservations (47). The run ended exhausted.

**D3 Hierarchical** (45 calls, 45 denials):
- The cut-off sub-agent made 5 calls while cut, all on its own ledger, whose total did not change. Its top-ups were blocked and none was sent.
- After heal it got a top-up, applied once although sent twice (9 grants in all).
- The same safety, conservation and call-count checks held (45 calls). The run ended exhausted.

**D3 at the simulation's team size, 10 × 5 workers, sub-agents 0–2 cut off, B = 166,000 µ$:**
- Central (266 calls, 30 unavailable): no Converse call from the cut-off side while cut, with 15 calls in flight at the cut. Their 15 settlements were applied once after heal, the 30 releases were tombstoned, and a second flush applied nothing. Spent 165,186, nothing left reserved, conservation held, and calls sent equal reservations (266).
- Hierarchical (250 calls): the cut-off sub-agents made 24 calls while cut, all on their own ledgers, whose totals did not change; 7 top-ups were blocked and none was sent. At heal all 3 top-up requests reached the root again and were answered. The root had already handed out its reserve (30 grants in all, each applied once although sent twice), so they came back "root empty". Spent 155,250, conservation held, calls sent equal reservations (250).
- Whether the root still holds money at heal depends on the run: in reruns of the 3 × 3 team the heal request was sometimes granted and sometimes answered "root empty". The check therefore asks that every request after heal reaches the root and is answered, not that it is granted.

**D4 Strands** (35 rounds: 3 before, 15 cut, 17 healed):
- While cut, `worker_1` made 6 model calls on its own ledger, then was denied 9 times instead of overspending. All 13 of its top-up requests were blocked and none was sent, and its ledger's total did not change.
- After heal it received 5 top-ups. All 20 grants of the run were applied once although sent twice.
- No overshoot: spent $0.1436 of $0.162, nothing left reserved, every avail ≥ 0.
- Each ledger holds its start plus its top-ups. Each agent's ledger spend equals what its plugin settled.
- Model calls sent equal reservations for every agent (69, 35, 26 and 35), and there were no usage bound violations.

## Findings

- **Correctness, not scale.** These tests check protocol properties: nothing overspent, each settlement applied exactly once, no request sent from the cut-off side, calls sent equal reservations. A violation of any of them needs only one cut-off sub-agent next to a healthy one, which is why the 3 × 3 team covers them, and why the TLA+ models use two sub-agents or one sender. The 10 × 5 runs show that the same properties hold with the simulation's team and five times the concurrent writes. The sizes of the effects (liveness, overshoot, recovery) come from the simulation, not from here. Each emulator test is one run, so its counts are examples, not estimates.
- **Transaction conflicts are retried, but the emulator produced none.** DynamoDB cancels a transaction with the reason `TransactionConflict`, or a plain write with `TransactionConflictException`, when another transaction holds the same item. The AWS SDKs do not retry these, so the ledger now retries them itself, up to 8 times with a back-off of 10, 20, 40 … ms; a retried top-up keeps its client request token. A check that sends 100 top-ups and 100 reserve-and-settle pairs on the same two items at once applied all 200, and the emulator reported no conflict in it or in any other run. So the retry path is in place but has not been exercised against real conflicts, and nothing here measures DynamoDB's behaviour under load (about 1,000 writes per second on one item).

- **Transactions behave as the design needs.** `TransactWriteItems` with an Update, a Put and a ConditionCheck, or a Delete and an Update, commits or cancels as a whole. The cancellation reasons are reported per item (`ConditionalCheckFailed` or `None`), which is how a denial is told apart from a duplicate id or an applied settlement.
- **The race between a late reserve and its release was not triggered.** In 20 concurrent pairs the reserve always landed first, even when the release was started first. A release needs two round trips before it writes a tombstone, and a reserve needs one. The release-before-reserve order is covered by a sequential check. That a race of the two transactions leaves nothing reserved rests on the transactions' serializability and on the TLC model (A4), not on this test.
- **The lost-reply path cannot occur with this fault layer.** A blocked request is never sent, so no reservation is ever made whose reply is lost. Every Central release in D3 found no reservation and wrote a tombstone. The path where the root reserves but the worker never learns it is covered by the simulator and by `SettlementOutbox.tla`, not by the emulator.
- **Hierarchical needs money at the root after heal.** With spec 01's 50% root reserve the root was usually empty by the heal, so a top-up after heal could not be shown. D3 uses a 75% reserve.
- **Round-based, not timed.** Partitions start and end between rounds, or, for the first D3 cut, at a barrier between the model call and the settlement. Results are deterministic in what they check, but the counts (calls, denials) vary with scheduling from run to run.

## Limit of client-side fault injection (R8.5)

All ledgers live in one local emulator, so the partition is a flag in the client. While it is set, operations on the root's items fail before they are sent. This tests the protocol's reaction to a missing reply: unavailability denials, the outbox, re-sent settlements and top-ups, and applying each at most once. It does not test the network itself, its latency or its partial failures. It does not cover a request that reaches DynamoDB but whose reply is lost, or DynamoDB's own availability. Those belong to a test with real network faults between separate processes, which this spec does not include.
