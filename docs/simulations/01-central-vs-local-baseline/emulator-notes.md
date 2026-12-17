# Spec 01 Phase D: emulator notes

Working notes for the Emulator validation section of the report. Emulator: aws-emulator 1.0.1302 (commit 1bb98662), AWS SDK for Rust 1.x, run 2026-12-17.

## Compatibility check (before any code)

The emulator skill's compatibility check, against the score report of v1.0.1302 and corpus commit f50b34c6, one verdict per operation:

| Operation as used | Verdict | Direct traces |
|---|---|---|
| `dynamodb:CreateTable` on-demand | WILL WORK | describe-table-returns-each-member-create-table-set |
| `dynamodb:PutItem` | WILL WORK | put-get-all-scalar-types |
| `dynamodb:UpdateItem` reserve (numeric condition, arithmetic SET, ConditionalCheckFailed) | WILL WORK | update-item-capped-counter-admits-exactly-the-cap-of-ten-concurrent-increments, condition-comparison-operators |
| `dynamodb:UpdateItem` settle (arithmetic SET) | WILL WORK | update-item-set-decimal-arithmetic-updated-old-new |
| `dynamodb:TransactWriteItems` token replay | WILL WORK | transact-write-token-replay-does-not-reapply, transact-write-idempotency-token |
| `dynamodb:TransactWriteItems` failed Update condition cancels | WILL WORK | transact-update-condition-needs-item-cancels-the-passing-sibling |
| `dynamodb:Scan` | WILL WORK | scan-returns-all-items |
| `bedrock-runtime:Converse` | WILL NOT WORK (FAILING_TRACE) | converse-max-tokens-truncates-stop-reason passed; converse-basic-text-roundtrip mismatch |
| `bedrock-runtime:ConverseStream` | WILL NOT WORK (FAILING_TRACE) | converse-stream-reassembly-matches-stop-reason and converse-stream-reassembles-exactly-what-converse-returns mismatch |

The report gives no failure detail for the Bedrock mismatches; those traces also assert on generated text, which the emulator does not produce (it runs no language model).

## Spike D1 (`crates/emulator-validation/tests/spike_d1.rs`)

All 10 steps passed, both with a fresh emulator started by the test and against a persistent `emupersist` service (`EMULATOR_ENDPOINT=http://127.0.0.1:4566`):

- reserve admitted; second reserve denied with ConditionalCheckFailedException and the ledger unchanged;
- settle at `a ≤ w` gives exact balances;
- a transactional top-up sent twice with the same ClientRequestToken is applied once; one larger than the root's balance is cancelled with TransactionCanceledException and changes nothing;
- Scan shows conservation (Σ avail + Σ reserved + Σ spent = initial budget);
- Converse and ConverseStream with `maxTokens` 64 return token usage within the limit (input 6, output 39, `end_turn`; the stream carries usage in its final metadata event, 10 text deltas).

So the parts of Bedrock that spec 01 uses work, although the compatibility check's verdict for both operations stays WILL NOT WORK.

## Findings

- **Trust.** The SDK trusts the per-run CA through `SSL_CERT_FILE`, set before the Tokio runtime starts. The custom rustls trust store planned in design 3.4 is not needed.
- **Endpoint and CA.** The emulator's log has no `port` field; its "emulator server information" JSON line carries `endpoint_url` and `ca_file`, which the harness reads.
- **Model ID.** The emulator, like AWS, rejects the bare `amazon.nova-micro-v1:0` for on-demand use ("Retry your request with the ID or ARN of an inference profile"); the inference profile `us.amazon.nova-micro-v1:0` works.
- **Token counts are synthetic.** 6 input tokens for a 30-character prompt; usage validates the API path, not cost realism.
- **Persistent mode.** With `EMULATOR_ENDPOINT`, each run uses its own table (`budget-ledger-<run id>`) and client request tokens, so runs neither collide nor depend on earlier state; the tables remain for inspection.
