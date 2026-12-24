# Agent overheads and how real systems spawn agents

Notes that motivate spec 09 and the reservation-slack metric in spec 01.

## What counts as overhead

| Overhead | What it is | Typical size |
|---|---|---|
| Spawn tokens | Every sub-agent first reads a system prompt, a task description and tool definitions as input tokens; the orchestrator also spends output tokens writing the task description. | Thousands of tokens per sub-agent; often the largest overhead |
| Planning tokens | The orchestrator's own calls to decide on and split up the work. | One or more calls per task |
| Result aggregation | Each sub-agent's summary is read back into the orchestrator's context as input tokens. | Grows with the number of sub-agents |
| Spawn latency | Starting a process, container or microVM, plus the first model call. | Milliseconds to seconds; small next to calls that take seconds |
| Reservation slack | Worst-case reservations hold money that is never spent, so concurrent calls can be denied while budget is effectively left. | With spec 01's workload, the mean worst case is about 1.5× the mean actual cost |
| Enforcement overhead | Ledger round trips, top-up and sync messages. | Measured in spec 01 |
| Wasted work | Denied calls, retries, and sub-agents stopped partway when their budget runs out; what they spent produced nothing. | Depends on the strategy |
| Provider rate limits | Tokens-per-minute limits throttle many parallel agents. | Deferred |

## How real systems decide how many agents to spawn

Source: Anthropic, *How we built our multi-agent research system* (https://www.anthropic.com/engineering/multi-agent-research-system), read 2026-12-17.

- The lead agent decides, in an LLM planning step guided by scaling rules in its prompt: simple fact-finding uses 1 agent with 3–10 tool calls, direct comparisons 2–4 sub-agents with 10–15 calls each, complex research more than 10 sub-agents.
- Early versions spawned 50 sub-agents for simple queries. This is a concrete case for a deterministic budget limit outside the model.
- The lead agent starts 3–5 sub-agents in parallel and waits for each batch (synchronous execution).
- Agents use about 4× the tokens of a chat interaction, multi-agent systems about 15×.
- Token usage alone explained 80% of the performance variance on BrowseComp.

Other common patterns (general practice, not surveyed systematically):

- **Fan-out per work item:** one sub-agent per document, search result or file (map-reduce graphs).
- **Fixed team:** a predefined set of roles.
- **Configured cap:** a maximum number of parallel agents or turns.

I know of no widely used framework that decides how many agents to spawn based on budget. That is an impression, not a survey result.

## What the simulations can and cannot reflect

Can model well:

- a token cost and a latency per spawned sub-agent, charged to the parent's budget;
- dynamic spawning with three policies: fixed fan-out, fan-out proportional to task size, and budget-aware (spawn only if the remaining budget covers the expected sub-agent cost plus spawn cost);
- delegation at spawn time: hierarchical grants a share on spawn and reclaims it on finish;
- aggregation cost and wasted work as measured overhead;
- parameters taken from published figures such as the ones above.

Cannot model:

- whether more agents give a better answer (quality is not simulated);
- how an LLM orchestrator actually chooses; only a parameterized policy;
- real traces; none are available, which every report states as a threat to validity.

## Decision

- Spec 01 keeps a fixed set of agents started at time 0 at no cost, as a clean baseline, and states this assumption. It adds the reservation-slack metric.
- Spec 09 covers dynamic spawning and spawn overhead, after spec 08 (delegation depth); it reuses spec 03's reclaim.
