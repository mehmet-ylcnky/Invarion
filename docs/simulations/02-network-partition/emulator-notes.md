# Spec 02 Phase D: emulator notes

Working notes for the Emulator validation section of the report (R8). Emulator: aws-emulator 1.0.1302, AWS SDK for Rust 1.x, strands 0.1.0, the harness of spec 01 Phase D (`crates/emulator-validation`). Every test starts its own emulator, or uses `EMULATOR_ENDPOINT`, and its own table.

## What the tests run

| Task | Test | What it shows |
|---|---|---|
| D1 | `tests/partition.rs`, D1 checks | Keyed ledger operations (`src/ledger.rs`). `reserve_keyed` writes `res#<id>` in the transaction that reserves, and fails if `tomb#<id>` exists. `settle_keyed` and `release_keyed` delete `res#<id>` on the condition that it exists. A second settle or release of an id applies nothing. A release for an id with no reservation writes `tomb#<id>`, in a transaction that checks `res#<id>` is still absent, and a later reserve with that id is denied. |
| D2 | `src/partition.rs` unit tests; `tests/partition.rs`, D2 check | The fault layer `PartitionedLedger` and the in-memory `Outbox`. While a sub-agent is cut off, all 7 operation kinds on the root's ledger fail with a synthetic timeout and are not sent; its own ledger and the other sub-agents are unaffected. After heal, a flush applies each entry once, and sending the same entries again applies nothing. |
| D3 | `tests/partition.rs`, D3 checks | Central and Hierarchical with 3 sub-agents × 3 concurrent workers and real Converse calls. Sub-agent 0 is cut for 3 of the rounds, starting in the middle of its calls, then the rounds continue until no ledger can admit another call. |
| D4 | `tests/strands_partition.rs` | Spec 01 D7's Strands orchestrator with 3 sub-agents as tools. Each sub-agent tops up from the orchestrator's ledger through `PartitionedLedger`, and `worker_1` is cut for 15 of 35 rounds. |

Spec 01's ledger, llm and strands tests pass unchanged after the Phase D changes. The only changes to shared code are additions: the keyed operations, `Ledgers::new`, and `Llm::converse`, the sending half of `Llm::call`.

## Results (one run each, 2026-12-23)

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

**D4 Strands** (35 rounds: 3 before, 15 cut, 17 healed):
- While cut, `worker_1` made 6 model calls on its own ledger, then was denied 9 times instead of overspending. All 13 of its top-up requests were blocked and none was sent, and its ledger's total did not change.
- After heal it received 5 top-ups. All 20 grants of the run were applied once although sent twice.
- No overshoot: spent $0.1436 of $0.162, nothing left reserved, every avail ≥ 0.
- Each ledger holds its start plus its top-ups. Each agent's ledger spend equals what its plugin settled.
- Model calls sent equal reservations for every agent (69, 35, 26 and 35), and there were no usage bound violations.

## Findings

- **Transactions behave as the design needs.** `TransactWriteItems` with an Update, a Put and a ConditionCheck, or a Delete and an Update, commits or cancels as a whole. The cancellation reasons are reported per item (`ConditionalCheckFailed` or `None`), which is how a denial is told apart from a duplicate id or an applied settlement.
- **The race between a late reserve and its release was not triggered.** In 20 concurrent pairs the reserve always landed first, even when the release was started first. A release needs two round trips before it writes a tombstone, and a reserve needs one. The release-before-reserve order is covered by a sequential check. That a race of the two transactions leaves nothing reserved rests on the transactions' serializability and on the TLC model (A4), not on this test.
- **The lost-reply path cannot occur with this fault layer.** A blocked request is never sent, so no reservation is ever made whose reply is lost. Every Central release in D3 found no reservation and wrote a tombstone. The path where the root reserves but the worker never learns it is covered by the simulator and by `SettlementOutbox.tla`, not by the emulator.
- **Hierarchical needs money at the root after heal.** With spec 01's 50% root reserve the root was usually empty by the heal, so a top-up after heal could not be shown. D3 uses a 75% reserve.
- **Round-based, not timed.** Partitions start and end between rounds, or, for the first D3 cut, at a barrier between the model call and the settlement. Results are deterministic in what they check, but the counts (calls, denials) vary with scheduling from run to run.

## Limit of client-side fault injection (R8.5)

All ledgers live in one local emulator, so the partition is a flag in the client. While it is set, operations on the root's items fail before they are sent. This tests the protocol's reaction to a missing reply: unavailability denials, the outbox, re-sent settlements and top-ups, and applying each at most once. It does not test the network itself, its latency or its partial failures. It does not cover a request that reaches DynamoDB but whose reply is lost, or DynamoDB's own availability. Those belong to a test with real network faults between separate processes, which this spec does not include.
