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

## Ledger and Strands integration (D3–D7)

All checks passed, against a fresh emulator per run.

| Test | Result |
|---|---|
| D3 ledger (`tests/ledger.rs`) | 12/12: reserve, denial, settle, release, refusals of invalid input with no write, idempotent top-up replay, SourceShort, missing receiver, conservation |
| D4 Converse under a reservation (`tests/llm.rs`) | 8/8: input tokens within the UTF-8 byte bound (10 ≤ 124, multibyte 15 ≤ 118), max_tokens 5 gives 5 output tokens and stop `max_tokens`, denial sends nothing, an invalid model settles at w (1,182 µ$), calls sent = reservations (4) |
| D5 Central, 3 × 3 concurrent workers, B = 30,000 µ$ | 47 calls, spent 29,187 (utilization 0.973), 813 left at the root < w = 1,299; calls sent = reservations = 47 |
| D5 Hierarchical, same workers, root keeps 50% | 44 calls, spent 27,324 (0.911); 6 top-ups of 2,500, each sent twice with the same token and applied once; root ends at 0, sub-agents hold 685, 701, 1,290, each < w |
| D5 Central, the simulation's team: 10 × 5 workers, B = 166,000 µ$ (added 2026-12-24) | 266 calls, spent 165,186 (0.995), 814 left at the root < w; calls sent = reservations = 266 |
| D5 Hierarchical, 10 × 5 workers, root keeps 50% (added 2026-12-24) | 250 calls, spent 155,250 (0.935); 20 top-ups of 4,150, each sent twice and applied once; every ledger ends below one call |
| D6 plugin with MockModel-scripted usage (`tests/plugin.rs`) | 6/6: settles at response usage, at a MaxTokensError's partial usage, at w after a failure or a bound violation; denial and missing max_tokens send no request |
| D7 orchestrator + 3 sub-agents as tools (`tests/strands.rs`) | 30 rounds until the orchestrator was denied; orchestrator 59 calls (72,300 of 80,000), each sub-agent 14 Bedrock calls (8,610 of 10,000) then 16 denials; calls sent = reservations for every agent; no call after a first denial; each ledger's spend equals its own plugin's total; no violations |

Central spends 6 points more of B than Hierarchical, for the same reason as in the simulation (E5): money left in sub-agent ledgers in pieces smaller than one call.

**What these tests show, and what they don't** (added 2026-12-24). They check protocol properties: no call without a reservation, nothing overspent, conservation, a top-up applied once, a denial that sends nothing. A violation of any of them needs only a few agents, so the 3 × 3 team covers them; the 10 × 5 runs, at the simulation's team size, show that they still hold with five times the concurrent writes. Utilization and fairness numbers come from the simulation, not from here, and each emulator test is one run. The ledger now retries a write that loses to a concurrent transaction on the same item (`TransactionConflict`), which the AWS SDKs do not retry; the emulator produced no such conflict in any run, so that path is untested, and nothing here measures DynamoDB under load.

Model use in D7 (R8.11): sub-agents on the Strands Bedrock provider against the emulator; the orchestrator on strands' MockModel with scripted tool calls and usage, because the emulator's stub text cannot decide to call a tool. Every orchestrator call still went through its own plugin and ledger.
