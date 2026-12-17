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
- **Why the Bedrock traces fail.** The emulator answers Converse with the stub text "No language model runs in this emulator. … generated no text for this request", so traces that assert on generated text cannot pass; token usage and `maxTokens` behave as spec 01 needs.

## Spike D1b (`crates/emulator-validation/tests/spike_d1b.rs`)

Strands `strands` 0.1.0, all four checks passed:

| Question | Result |
|---|---|
| Bedrock provider with custom endpoint and CA | Works via `BedrockModel::builder().sdk_config(..)`; stub text, usage 6 in / 39 out |
| Usage in `AfterModelCallEvent` | `stop_data().message.metadata.usage`; `BeforeModelCallEvent` shows messages, system prompt, tool specs, `max_tokens` 64, projected input tokens 8 |
| Output cut at `max_tokens` | `MaxTokensError`; its partial message carries usage 8 in / 5 out |
| Failure after sending (unknown model) | `ModelError`, `AfterModelCallEvent` fires once |
| Failure before sending (connection refused) | `ModelNetworkError`; strands retries, `AfterModelCallEvent` fires 6 times |
| Hook error in `BeforeModelCallEvent` | 0 model requests, invocation fails with the hook's message, no `AfterModelCallEvent` |
| `set_cancel` instead | 0 model requests, `AfterModelCallEvent` fires with no usage, invocation succeeds with the cancel text |
| Denied sub-agent (agent as tool) | 0 sub-agent requests; orchestrator gets a tool result with status Error and continues (2 orchestrator requests) |

Consequences for the budget plugin are in design 3.4.1 ("Decisions for D6").
