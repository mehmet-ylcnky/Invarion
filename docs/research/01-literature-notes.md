# Literature notes (initial)

Status key: **read** = primary source read and summarized here; **unverified** = cited in the project brief, not yet read.

## Balegas et al. 2015, Bounded Counter (arXiv:1503.09052) — read

Mechanism (Fig. 2 of the paper), for invariant `value >= K`:

- State per replica: rights matrix `R[n][n]`, consumption vector `U[n]`.
  - `R[i][i]` = rights created at i (increments), `R[i][j]` = rights i transferred to j, `U[i]` = decrements executed at i.
- `localRights(i) = R[i][i] + Σ_{j≠i} R[j][i] − Σ_{j≠i} R[i][j] − U[i]`.
- `decrement(n)` and `transfer(n, to)` require `localRights() >= n`; they only write row i / `U[i]`.
- `merge` = elementwise max. All entries are monotone, so the state is a join semi-lattice (state-based CRDT): duplicated, reordered and lost sync messages are harmless.

Safety argument in the paper: only replica i writes row i and `U[i]`, so i always knows everything it has spent; it may not yet know rights transferred *to* it, so its local view is conservative. The authors report a TLA specification checked with the TLA tools (not published in the paper).

The `<= K` variant (our budget case) is the mirror: rights mean "permission to consume".

Assumptions the argument silently needs, which matter for us:

1. **Durable local state.** If replica i crashes and restarts from an older copy of its row (amnesia), it can re-spend rights. Shown as a counterexample in an exploratory TLA+ model (since removed; to be re-established in a spec).
2. **Rights of a dead replica are stranded.** Nobody else may write row i, so a permanently failed agent's unspent rights cannot be reclaimed without an extra protocol (e.g. a coordinator-held lease plus fencing). This is the reservation-recovery problem the brief lists in §7.2.
3. **Transfers need a reachable donor.** Local operations never block, but an agent with no rights is unavailable until a transfer arrives. Under partition, unused capacity on the other side is inaccessible.
4. **All consumption goes through the counter.** Anything that spends outside it (an agent with its own cloud credentials) is invisible.

## Raghavan et al. 2007, Distributed Rate Limiting — unverified

Per the brief: global rate limits across sites by gossiping demand and adjusting local limits. Approximate; trades accuracy for communication. Closest relative of our "optimistic" baseline (allows transient overshoot).

## Doostmohammadian et al. 2025, distributed resource allocation survey — unverified

Per the brief: primal/dual and consensus-based allocation with convergence guarantees. Important distinction for us: most of these guarantee feasibility *at convergence* or *asymptotically*, not at every step. A hard per-step bound needs an "all-time feasible" algorithm. To check when read.

## Other cited works — unverified

Dantas et al. 2026 (arXiv:2608.14590), Zwerdling et al. 2025, Catta et al. 2025/26, Walther et al. 2024, Hance et al. 2021. Not needed for the RQ3 starting point; to be read before RQ2/RQ5 work. The 2026 dates are past my training data and have not been fetched.

## Not cited in the brief but relevant (to read)

- O'Neil 1986, *The Escrow Transactional Method* — origin of escrow.
- Shapiro et al. 2011, CRDTs.
- Gotsman et al. 2016, *'Cause I'm Strong Enough* — proof rules for which invariants need coordination.
- Bailis et al. 2014, *Coordination Avoidance in Database Systems* (I-confluence): formal test for which invariants can be maintained without coordination. A `sum <= B` invariant under decrement-only is **not** I-confluent, which is exactly why escrow (pre-partitioned rights) is needed.
