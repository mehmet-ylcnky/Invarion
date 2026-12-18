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

## Zhan et al. 2026, Agensh (arXiv:2609.26781) and Agensh 1.5 — read

Sources: the paper (`agensh.pdf` in the repo), the 1.5 blog post (agens-harness.github.io/project/v1-5), and the code at github.com/microsoft/Agensh, commit `b1b4a11`, all text files read.

What it is: a harness for teams of coding agents with no central orchestrator. Every worker gets the same prompt and loops: read the shared state, post a `CLAIM` on an append-only board, build, check, merge into a shared Gitea repository, post `FACT` / `FAIL` / `PATCH_SUMMARY`. Mattermost carries messages. 1.5 adds self-retiring agents (a fresh agent takes the slot) and suggestions across claim boundaries. Results: ProgramBench and DeepSWE, 1 to 1,024 agents; at equal agent-hours, 16 agents beat one agent on pass rate per token spent.

The team budget, as implemented:

- **One central counter.** Every model call goes through one proxy, which alone holds the provider credential and counts tokens per agent label (`core/proxy/usage_meter.py`).
- **Admission on consumed tokens only.** Before forwarding, the proxy refuses with `429 budget_exhausted` when the tokens of finished calls reach `UPSTREAM_MAX_MODEL_TOKENS` (`core/proxy/model_proxy.py:925`). Nothing is reserved; usage is recorded when the response ends. The server is a `ThreadingHTTPServer` with no cap on in-flight calls, so every call admitted before the limit still runs and is charged. Overshoot is bounded only by in-flight calls × per-call size, and not at all with the default output cap (0) or on `/chat/completions`, which has none.
- **A slower second check.** The optional `token_budget` skill polls the counter every 30 s, warns at 90%, and asks the runner to pause or finalize at 100%. If the poll fails, it skips the check.
- **Off in the published runs.** The limit defaults to 0 in the ProgramBench and DeepSWE setups; those runs are bounded by wall-clock time and agent-hours, and dollar cost is computed afterwards from logs with a fixed LiteLLM price list (an unpriced call makes the total unknown, not 0).
- **Unit is tokens, not dollars.** Cached input counts at full weight.
- **Gaps** that map to our planned specs:
  - the counter resets on a proxy restart because the usage log is off by default (specs 03, 05);
  - calls with unreadable usage, failed calls and cut-off streams count 0 (spec 05);
  - harnesses retry up to 5 times (spec 04);
  - agent labels are not authenticated, so an agent can charge a peer's label; the team total is unaffected (trust boundary);
  - helper agents (testers, judge, duplicate checker) spend from the same pool, and workers keep calling the model for up to about 10 minutes after the deadline while the run shuts down (spec 07).

Relevance: Agensh's rule is our Central strategy without the deposit. Spec 01's negative control (reserve less than `w`) shows it can break the bound; simulation 08 measures by how much (`06-candidate-scenarios.md`). The proxy is the gateway that holds credentials, which spec 01 notes it does not build, and it is a natural place for reserve-then-settle: hold `w` at the admission check, using the output cap the proxy already forces, and settle where it records usage. Its team is flat, so it corresponds to our tree with one level.

Not read: DeLM (Mao and Mirhoseini 2026, arXiv:2606.10662), the shared-context design Agensh adapts.

## Not cited in the brief but relevant (to read)

- O'Neil 1986, *The Escrow Transactional Method* — origin of escrow.
- Shapiro et al. 2011, CRDTs.
- Gotsman et al. 2016, *'Cause I'm Strong Enough* — proof rules for which invariants need coordination.
- Bailis et al. 2014, *Coordination Avoidance in Database Systems* (I-confluence): formal test for which invariants can be maintained without coordination. A `sum <= B` invariant under decrement-only is **not** I-confluent, which is exactly why escrow (pre-partitioned rights) is needed.
