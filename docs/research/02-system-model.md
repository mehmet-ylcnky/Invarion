# System model and failure assumptions (RQ3, v1)

v0 (sections 1–3) modelled flat agents spending abstract units. v1 (sections 4–8) adds what matters for LLM agents: an orchestrator that delegates to sub-agents, calls whose cost is only known afterwards, and reclaiming the share of a crashed sub-agent. Deferred items are listed in section 9.

## 1. Entities and quantities (v0)

- `N` agents `a_1..a_N`, global budget `B ∈ ℕ`. Consumption is irreversible.
- `x_i` = units actually consumed by `a_i`, `r_i` = rights held by `a_i`.

Safety invariant:

    GlobalBudgetSafety:  Σ_i x_i ≤ B           (at every reachable state)

## 2. Communication and failures

- Asynchronous messages: may be delayed, reordered, duplicated or lost. Partitions are periods in which some links deliver nothing.
- No bound on clock drift is assumed, so time-based lease expiry is not used for safety.

| Failure | Assumed | Consequence |
|---|---|---|
| Agent crash-stop | yes | its unused share must be reclaimed (section 6) |
| Agent slow or wrongly suspected | yes | must not spend after being revoked (section 6) |
| Enforcement point (EP) crash with state loss | **excluded**, shown unsafe (`formal/BoundedCounter_amnesia.cfg`) | double spend |
| Byzantine agent | excluded at the EP; the agent's decision layer may request anything | — |

## 3. Enforcement point and the limit of coordination-freedom

Every spend passes through an **enforcement point (EP)**: a durable ledger that holds the provider credentials (LLM API key, cloud credentials), admits calls and settles them. Agents (the decision layer, possibly an LLM) never hold credentials, so they cannot bypass it.

`Σ x_i ≤ B` under concurrent spends is not I-confluent (Bailis et al. 2014). No protocol can let every agent spend any part of the *remaining global* budget without coordination and still keep the bound during a partition. Escrow-style designs keep the bound and give up the first property.

## 4. Delegation hierarchy (new)

Agents form a tree: the orchestrator is the root, sub-agents are children, and they may delegate further. Each node `p` has an EP with:

- `b_p` = budget received (root: `b_root = B`),
- `b_c` = budget delegated to each child `c`, net of what `c` returned,
- `x_p` = own actual spend, `R_p` = own open worst-case reservations (section 5).

    HierarchySafety:  ∀p:  x_p + R_p + Σ_{c ∈ children(p)} b_c  ≤  b_p

If it holds at every node, `Σ x_i ≤ B` holds by induction from the root. It also states delegation safety: a sub-agent can never hold more than its parent gave it.

Transfers use monotone counters, as in the Bounded Counter: `given[c]` is written only by the parent, `returned[c]` only by the child. The receiver only ever learns a value ≤ the true one, so lost, duplicated and reordered transfer messages are safe. Each node's view of what it can spend is conservative.

## 5. Unknown cost: worst-case reservation (new)

An LLM call's actual cost is only known after the response:

    cost = input_tokens · p_in + output_tokens · p_out

Before the call, the EP reserves the worst case. After the call, it settles at the actual cost and refunds the difference:

    w = input_tokens · p_in + max_tokens · p_out        (reserve, before the call)
    a ≤ w                                                (settle, after the call)

    CommittedSafety:  Σ_i x_i + Σ_i R_i ≤ B

`max_tokens` is what makes the bound enforceable: without a cap on output, no hard guarantee exists. This keeps four quantities apart: estimated cost (not used for safety), reserved worst case `w`, actual cost `a`, and the provider's bill. The bill equals `Σ a` only if the price list the EP uses matches the provider's. That is an assumption, not something the model proves.

## 6. Reclaiming with epochs (new)

The parent may revoke a child at any time. This covers both a real crash and a false suspicion, which cannot be told apart without timing assumptions. On revocation, the child's EP moves to a new epoch and hands back everything not reserved or spent. Open reservations settle normally.

    NoStaleAdmit:   a request is admitted only if its epoch = the EP's current epoch
    NoDoubleAdmit:  a request id (idempotency key) is admitted at most once

Finding from the model checker: with the share held at a durable EP, **budget safety does not depend on epochs or idempotency keys.** Without them, the budget invariants still hold, but a revoked incarnation can still get calls admitted, and a retried request can be admitted twice (`formal/HierarchicalBudget_nofence_*.cfg`). So epochs and idempotency protect *authority and intent* (who may spend, and whether a call runs once), not the dollar total. Epochs would be needed for budget safety only if a share were held outside the ledger that reclaims it, as in the agent-held rights of the Bounded Counter.

## 7. Measures of usefulness

Safety alone is not enough, because rejecting everything is safe. The simulation measures:

| Measure | Definition |
|---|---|
| Liveness (proxy) | admitted calls, especially on the cut-off side of a partition |
| Utilization | `min(Σ a, B) / B` (demand is set above `B`) |
| False denial | denied although `B − (Σx + ΣR) ≥ w` globally |
| Early false denial | as above, while ≥ 10% of `B` is uncommitted |
| Unavailability | denied because the deciding ledger was unreachable |
| Governance overhead | admission latency / call duration |
| Stranded budget | unspent share left with crashed sub-agents |

Fairness (each agent gets at least `min(demand_i, guaranteed share_i)`) is defined but not yet measured.

For optimistic accounting, overshoot ≤ `N · ρ · Δ` (`ρ` = per-agent spend rate, `Δ` = staleness). Under partition, `Δ` is unbounded.

## 8. Formal checks (v1, exploratory)

These came from an exploratory model whose `.tla` source was removed when the project restarted with spec-driven development; only the `.cfg` files remain for reference. Specs 01, 03 and 04 re-establish them.

| Model | Checks | Result |
|---|---|---|
| `formal/HierarchicalBudget.cfg` | root → a → c, B = 2, worst case ≤ 2, fence and dedup on | HierarchySafety, CommittedSafety, GlobalBudgetSafety, Conservation, NoStaleAdmit, NoDoubleAdmit hold |
| `..._nofence.cfg` | fence and dedup off | all budget invariants still hold |
| `..._nofence_stale.cfg` | fence off | NoStaleAdmit violated |
| `..._nofence_dup.cfg` | dedup off | NoDoubleAdmit violated |

These are bounded checks on small trees, not proofs for every tree size and budget.

## 9. Deferred

- Rate limits (spend per time window `≤ R·W`). They need different algorithms (Raghavan et al.).
- Ongoing cloud cost while resources run (cost until a guaranteed shutdown). Cloud-specific.
- Several linked budgets (tokens, dollars and GPU at once). Escrow does not extend to them simply.
- EP replication, so that an EP crash does not block its subtree.
