# Analysis of the four baselines (analytical, before simulation)

| | Centralized | Static quota | Escrow (Bounded Counter) | Optimistic accounting |
|---|---|---|---|---|
| Hard `Σx ≤ B` | yes | yes | yes (needs durable local state) | **no** |
| Messages on critical path | 2 per op | 0 | 0 if local rights suffice, else 1 transfer round trip | 0 |
| Available under partition | only the coordinator's side | yes, within quota | yes, within held rights | yes |
| False denials | none while reachable | high under skewed demand | moderate, until rights rebalanced | none (it overshoots instead) |
| Failed-agent capacity | n/a | lost | lost (stranded rights) | n/a |
| Bottleneck | coordinator | none | none | none |

Expected overshoot bound for optimistic accounting: with gossip staleness `Δ` ticks and per-agent max rate `ρ`, overshoot ≤ `N · ρ · Δ` (each agent can spend up to `ρΔ` on a stale view). Partition makes `Δ` unbounded, so overshoot is unbounded.

Hypotheses for the simulation:

- H1: Escrow has zero overshoot in every run, including partitions. Optimistic overshoots, and the overshoot grows with `N` and partition length.
- H2: Static quota has the highest false-denial rate under skewed demand.
- H3: Escrow's false-denial rate and message cost lie between static and centralized, and depend on the rebalancing policy. **This gap is the candidate "problem worth solving".**

## Iteration 1: LLM budget with an orchestrator and sub-agents

The flat comparison above assumed a coordination round trip is expensive relative to an operation. For LLM agents that is not true: a call takes seconds, a ledger round trip takes milliseconds. So the central counter is the baseline to beat, not a strawman.

| | Central counter | Static quota | Hierarchical (delegated + reclaim) | Optimistic |
|---|---|---|---|---|
| Hard bound (CommittedSafety) | yes | yes | yes | no |
| Where a call is admitted | one ledger at the root | sub-agent's EP | sub-agent's EP | sub-agent's EP |
| Messages per call | 2 (admit, settle) | 0 | 0, plus occasional top-up | periodic sync |
| Cut off from the root | no calls | spends its fixed share | spends its current share | spends freely (overshoot) |
| Crashed sub-agent's share | n/a | stranded | reclaimed after detection timeout | n/a |

Hypotheses:

- H4: With call durations of seconds, the central counter's overhead is below 1% of call time and it has the best utilization and false-denial rate when nothing fails. If so, speed is not the contribution.
- H5: Under a partition, the central counter serves no calls on the cut-off side, while hierarchical keeps serving them within its share and never exceeds `B`.
- H6: After sub-agent crashes, hierarchical recovers the stranded budget and static quotas do not.
