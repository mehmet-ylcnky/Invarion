# Strands Agents: what it gives this study

Sources: [Strands docs](https://strandsagents.com/docs/user-guide/sdk/), [hooks](https://strandsagents.com/docs/user-guide/sdk/agents/hooks/), [Rust hooks API](https://strandsagents.com/docs/api/rust/reference/strands/hooks/index.html), [Rust release post](https://strandsagents.com/blog/strands-agents-rust-harness-sdk/). Read 2026-12-17; content paraphrased.

## Facts checked

- SDKs in Python, TypeScript and Rust. Rust crates `strands` and `strands-harness` are 0.1.0, a developer preview released 2026-12-01 (semver 0.x: minor releases may break the API).
- Hooks fire before and after each invocation, model call and tool call (`BeforeModelCallEvent`, `AfterModelCallEvent`, `BeforeToolCallEvent`, ...). Hooks can be async. In Rust, a hook that returns an error fails the invocation; tool calls can also be cancelled or interrupted.
- Multi-agent patterns: subagents, agents as tools, swarm, graph, workflow.
- Model providers: Amazon Bedrock, Anthropic, OpenAI and custom providers.
- OpenTelemetry tracing and token usage reporting.
- Tool approval by a human, a model or Cedar policies.
- The release post reports, for Rust on Lambda, a 50 ms cold start and 48 MB peak memory (Python: 2,428 ms, 192 MB).

## Use in this study

| Use | Where |
|---|---|
| Budget plugin: reserve before each model call, settle after, using reported token usage | spec 01, Phase D |
| Real orchestrator and sub-agent trees, one ledger per agent | spec 01, Phase D; spec 07 |
| Measure spawn, planning and aggregation tokens from traces | spec 07 |
| Budget-aware spawning as a plugin | spec 07 |
| Cedar-based tool approval | later authorization work (RQ2) |
| Custom model provider with configurable usage, for deterministic and free runs | spec 01 fallback; spec 07 |

## Limits

- Not for the main experiments: real agent loops are slow and their decisions are not repeatable. The deterministic simulation stays the main instrument.
- The plugin runs inside the agent process, so it is a client of the ledger, not the authority.
- The Rust SDK is a preview; versions are pinned.
- Unverified: whether the Bedrock provider accepts the emulator's endpoint and CA, and whether `AfterModelCallEvent` exposes token usage. Spec 01 task D1b checks this.

## Real AI system check (later)

Results may later be compared with runs on a real AI system through the user's Kiro subscription. How to connect (for example, running Kiro agents as the system under test) is still open.
