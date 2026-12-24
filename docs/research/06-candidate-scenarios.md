# Candidate scenarios beyond 01–07

**Renumbered 2026-12-24.** The plan now has 10 studies, in this order: 04 reservation estimation error (below), 05 uncertain outcome, 06 duplicate and retried requests (was 04), 07 runaway and compromised agents (new, from the trust boundary below), 08 delegation depth (was 06), 09 dynamic spawning (was 07), 10 budget windows (below). References below use the new numbers.

A review suggested six more simulations (numbered 08–13 in the review) and a sensitivity study. This note records what was done with each. When it was written, simulations 02–07 were planned, not implemented, so "already covered" below means covered by the plan.

## Triage

| Suggestion | Decision | Where it goes |
|---|---|---|
| Reservation estimation error | **New simulation, narrowed** | Study 04 |
| Fairness and starvation | **Metric, not a simulation** | Spec 01 metrics (R5.10, R5.11, expectation E10); later specs report it too. Priorities and weighted entitlements wait for a need |
| Burst traffic, correlated demand | **Workload of an existing simulation** | Study 09: batch fan-out (orchestrator starts 3–5 sub-agents together and waits, see `04-agent-overheads.md`) |
| Budget replenishment, time windows | **New simulation, later** | Study 10 |
| Ledger contention and scaling | **Analytic estimate, not a simulation** | Section "Ledger scaling" below |
| Uncooperative or compromised agents | **New study, with a gateway prototype** | Study 07; section "Trust boundary" below |
| Sensitivity analysis | **Rule for every spec** | Section "Sensitivity" below |

## Study 04: reservation estimation error

Question: what does the hard bound cost, and what happens when the ledger's cost estimate is wrong?

Kept:

- **Input-token bound error.** The ledger must bound input tokens before the call. Spec 01's emulator uses the byte length of the serialized request (R8.13); a tokenizer or a tighter bound may under- or over-shoot.
- **Price-list mismatch.** The computed cost equals the provider's bill only if the ledger's prices match the provider's (`02-system-model.md` §5). Includes a price change during a run.
- **Reservation policy.** Worst case vs. a quantile of the output length (for example p95) vs. adaptive vs. **none**: admit while the spend of finished calls is below `B` and charge each call when it ends, the rule a deployed harness uses (Agensh, `01-literature-notes.md`). Spec 01 measured 0.49 × the actual spend as slack; this measures how much utilization a soft bound gains and how much it overshoots.

Dropped:

- Missing or delayed usage information: spec 05 (uncertain outcome).
- Plain underestimation: spec 01's negative control (`estimate.cfg`) already shows it breaks the bound.

Decide after spec 01: if worst-case slack causes few false denials near exhaustion, the quantile and adaptive policies lose most of their value. Spec 01 found Central's utilization at 0.998, so little is lost to slack. The "none" policy keeps its value either way: it puts a number on the overshoot of a rule that is in use. Outline: `.kiro/specs/04-reservation-estimation-error/README.md`.

## Study 10: budget windows and replenishment

Question: can the protocol enforce a budget per hour, day or month instead of a lifetime total?

Interesting parts: reservations open across a window boundary, carry-over vs. discard of unused budget, several windows at once. The invariant changes from `Σ spend ≤ B` to a bound per window, which `02-system-model.md` §9 notes needs different algorithms (Raghavan et al. 2007). Last in the plan.

## Ledger scaling (analytic)

The simulation cannot measure ledger throughput: it would return whatever service time it is given. The emulator is not for performance (spec 01 R8.6). A back-of-envelope estimate is enough for now.

- A DynamoDB partition delivers at most 1,000 write units per second, one unit per write of an item up to 1 KB ([DynamoDB partition key design](https://docs.aws.amazon.com/amazondynamodb/latest/developerguide/bp-partition-key-design.html), read 2026-12-17). A single item lives in one partition, so a single-item central ledger has that limit.
- Each call needs 2 writes (reserve, settle), so the central ledger saturates at about 500 calls/s. A transactional write costs more units, which only matters for top-ups.
- With a mean call of 16.5 s and short think times, one worker makes at most about 0.06 calls/s, so the limit is reached at roughly 8,000 concurrently active workers.
- Spec 01's default (50 workers) uses well under 1% of it.

Hierarchical ledgers spread writes over one item per sub-agent and so remove this limit. That is a scaling argument for delegation, but only at thousands of concurrent workers. Measuring it needs real AWS and is deferred until a deployment needs that scale.

## Trust boundary

`02-system-model.md` §3 assumes the enforcement point holds the provider credentials, so agents cannot bypass it. Spec 01's Strands experiment does not implement that: each agent holds its own emulator credentials, and its budget plugin runs in the agent's process.

What this means:

- With client-side enforcement, an agent with credentials can call the model without a reservation. This is true by construction; no simulation is needed to show it.
- With a gateway that holds the credentials, an agent without credentials cannot reach the model at all. That is the property to build and test.
- Reusing an old reservation and settling twice are idempotency questions (spec 06). Spending after revocation is an epoch question (spec 03, `NoStaleAdmit`).

Plan (now study 07, runaway and compromised agents): a threat model and a small gateway prototype, tested by showing that an agent without credentials cannot reach the model and that every call through the gateway is reserved. Until then, no report claims a hard limit against untrusted agents.

## Sensitivity

A full factorial over all parameters is too large to read and mostly uninformative. The rule instead: each spec sweeps one parameter at a time around its defaults, and only parameters that its conclusion depends on. Spec 01 does this with the root-latency sweep and the conditional Hierarchical sweep (R6.4). Reservation conservatism is simulation 08.
