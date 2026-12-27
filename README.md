<p align="center"><img src="logo.png" alt="Invarion" width="420"></p>

<h3 align="center">Many agents. One budget. It always holds.</h3>

<div align="justify">

A research project on enforcing hard global limits, such as a total budget, across many AI agents that act independently. It starts with one question: can an orchestrator and its sub-agents share an LLM budget in dollars so that it can never be exceeded, without sending every call through one central counter, and is that worth doing?

## The problem

Each agent may be allowed to spend, yet together they can still exceed what the organization can afford. Local authorization does not imply global safety. Typical cases:

- sub-agents that together spend more than the orchestrator's budget;
- an agent stuck in a retry loop;
- a crashed sub-agent whose unused budget nobody can reuse;
- agents cut off from a central service that must either stop or risk overspending.

The core invariant is `Σ spend ≤ B`. For LLM agents it needs three refinements, which this project models and checks:

| Rule | Meaning |
|---|---|
| Hierarchy | an agent's own spend plus what it delegated never exceeds what it was given |
| Worst-case reservation | a call reserves `input · p_in + max_tokens · p_out` before it runs, and settles at its actual cost after |
| Epoch-checked reclaim | a revoked agent can no longer spend, so a crashed agent's share can be safely reused |

## Intended outcomes

These are goals, not results. Each simulation report states what was actually shown.

- **Agentic AI users and developers:** a spending limit for a whole team of agents, in tokens or dollars, that an orchestrator can split among its sub-agents, that no agent or retry can exceed, and that recovers the share of an agent that crashes.
- **AI service providers:** a tested, formally specified way to enforce customer token and cost limits across many agents, sessions and servers without overbilling, plus evidence of when a simple central counter is enough and when it isn't.
- **Engineering managers and FinOps:** a cap on a team's AI spend that can be trusted, the measured cost of enforcing it (delay, unused budget), and a plain statement of the choice that remains: who may spend first when the budget runs low.
- **Cloud platform engineers:** a governance layer that holds the cloud credentials, so that agents provisioning infrastructure can never collectively exceed a resource or cost budget, even during network failures or after agent crashes, with the guarantees and their assumptions written down.

## Approach

Each simulation follows the same steps:

1. **Theory and expected results** written down before any code.
2. **Formal model** in TLA+, checked with TLC, including a negative control that must fail.
3. **Deterministic Rust simulation** comparing four strategies: a central counter, static quotas, hierarchical delegation, and optimistic accounting.
4. **AWS Emulator validation:** the ledger operations run against DynamoDB and Bedrock Runtime APIs on a local [AWS Emulator](https://github.com/aws/aws-emulator), with no AWS account and no cost. Real agent code drives the calls: [Strands Agents](https://strandsagents.com/) with a budget plugin that reserves before every model call and settles after it.

A central counter is a real contender, not a strawman. LLM calls take seconds and a ledger round trip takes milliseconds, so if the central counter wins, that is a valid result. The contribution then has to come from availability and delegation, not speed.

## Plan

| # | Simulation | Question | Status |
|---|---|---|---|
| 01 | Central vs local baseline | With no failures, what do central and local enforcement cost and lose? | **done**: [report](docs/simulations/01-central-vs-local-baseline/report.md) |
| 02 | Network partition | Who can still spend while cut off, and does anyone overspend? | **done**: [report](docs/simulations/02-network-partition/report.md) |
| 03 | Sub-agent crash and reclaim | Can a crashed agent's budget be reused safely, even if it was only slow? | **done**: [report](docs/simulations/03-subagent-crash-reclaim/report.md) |
| 04 | Reservation estimation error | What does worst-case reservation cost, and what if the ledger's token bound or prices are wrong? | **done**: [report](docs/simulations/04-reservation-estimation-error/report.md) |
| 05 | Uncertain outcome | What if a call times out after it actually succeeded? | **done**: [report](docs/simulations/05-uncertain-outcome/report.md) |
| 06 | Duplicate and retried requests | Is a retried call admitted and charged exactly once? | planned |
| 07 | Runaway and compromised agents | When one agent loops or is hijacked, does the shared budget protect the rest of the team, and can an agent that bypasses the plugin still be stopped? | planned |
| 08 | Delegation depth | How do deeper trees and sibling transfers behave? | planned |
| 09 | Dynamic spawning and spawn overhead | What do spawning, planning and result aggregation cost, can spawning be budget-aware, and what do batch fan-out bursts do? | planned |
| 10 | Budget windows and replenishment | Can the limit be enforced per hour, day or month, with reservations open across a window boundary? | planned |

What studies 01–05 found, in one place: `docs/research/07-research-findings.md`. The properties every model checks: `docs/research/08-invariant-catalogue.md`. What the budget must withstand, and what it trusts: `docs/research/09-threat-model.md`.

Candidates that were considered and placed elsewhere (fairness, bursts, ledger scaling) are recorded in `docs/research/06-candidate-scenarios.md`.

**Trust boundary.** The simulations and the Strands experiment assume cooperative agents: the budget plugin runs inside the agent, which holds its own credentials. A hard limit against an agent that ignores the plugin needs a gateway that holds the provider credentials. Study 07 builds and tests one; no result before it claims such a limit.

Results for each simulation are published under `docs/simulations/<id>/` as Markdown (report, summary, notes). The data (CSV, JSON) and the presentation are generated locally; each report's "Reproduce" section has the commands.

Later: selected results will be checked against a real AI system (agents run through a Kiro subscription). That check gets its own plan once the way to connect to it is settled.

## Repository layout

| Path | Contents |
|---|---|
| `docs/research/` | literature notes, system model, analysis of the four approaches, agent overheads, Strands notes, candidate scenarios, findings so far, invariant catalogue, threat model |
| `docs/simulations/` | per-simulation reports and summaries (added as each one completes); `assets/` holds D3.js v7.9.0 (ISC license) for the offline presentations |
| `formal/` | TLA+ models; the existing `.cfg` files are kept as reference from an earlier exploration |
| `crates/` | Rust code, added per simulation |

Specifications (requirements, design, tasks) are kept locally under `.kiro/` and are not published.

## Toolchain

| Tool | Version used |
|---|---|
| Rust | 1.99.1 |
| OpenJDK + TLA+ tools (`tla2tools.jar`) | 21.0.13 + TLC2 2026.12.16 (rev 7c00e6c), SANY2 2.2 |
| AWS Emulator | 1.0.1302 |
| Strands Agents, Rust (`strands`) | 0.1.0 (developer preview, pinned) |

## Principles

- Deterministic enforcement: an AI model may propose actions, but never decides whether a limit holds.
- Every guarantee states its assumptions, such as durable ledgers and all spending passing through the enforcement point.
- Expected results are fixed before running, and refuted expectations are reported.
- The smallest implementation that answers the question.

## Key references

- Balegas et al. 2015, *Extending Eventually Consistent Cloud Databases for Enforcing Numeric Invariants* (Bounded Counter), arXiv:1503.09052
- O'Neil 1986, *The Escrow Transactional Method*
- Bailis et al. 2014, *Coordination Avoidance in Database Systems*
- Raghavan et al. 2007, *Cloud Control with Distributed Rate Limiting*
- Lamport, *Specifying Systems* (TLA+)
- Zhan et al. 2026, *Agensh: Scaling Organizational Intelligence to 1,024 Agents*, arXiv:2609.26781, [github.com/microsoft/Agensh](https://github.com/microsoft/Agensh): a self-organized harness for teams of coding agents, whose team token budget admits calls on consumed tokens only

See `docs/research/01-literature-notes.md` for what has been read and what has not.

## License

[PolyForm Noncommercial License 1.0.0](LICENSE), with the required notice in [NOTICE](NOTICE).

You may use, copy, modify and share this work for any noncommercial purpose, including personal study, research, teaching and use by noncommercial organizations. Commercial use is not permitted. For commercial licensing, contact the author.

This is a source-available license, not an OSI-approved open-source license.

</div>
