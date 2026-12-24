# Is a central budget counter good enough for LLM agents?

**Spec 01: central vs local enforcement, failure-free baseline.** Technical white paper, Invarion project, December 2026.

## Summary

An orchestrator and its sub-agents share one dollar budget `B`. We compared four ways to enforce it, with no failures: a **central counter** at the orchestrator, **static quotas** per sub-agent, **hierarchical delegation** with top-ups, and **optimistic accounting** with periodic sync. The comparison used a TLA+ model, a deterministic simulation over 30 seeds and 31 scenarios, and real ledger and agent code against a local AWS Emulator.

Findings:

1. **Coordination is cheap for LLM calls.** A call takes about 16.5 s, so a central round trip costs 0.25% of call time at 20 ms one-way latency and stays under 1% up to about 80 ms (measured 1.21% at 100 ms).
2. **The central counter wins on utilization.** It used 99.8% of the budget under skewed demand. Hierarchical delegation reached 95.9%, static quotas 77.1%. No hierarchical setting we tried came within 1 point of central.
3. **Its weakness is fairness, not waste.** First come, first served lets heavy sub-agents drain the budget: under skewed demand the light ones end 13.4% of `B` short of a fair share. Static quotas are fair by construction but strand money.
4. **Optimistic accounting overshoots even without failures.** It did so in 38% of runs, by about one call (largest $0.21), far below its $4.9 bound. It also sends 52 messages per admitted call.
5. **Worst-case reservation is necessary and costs about half again the spend in held money.** Reserving an estimate breaks the bound in a 5-step trace. Reserving the worst case holds 0.49 × actual spend in slack, but at any moment that is only 1.5–2.1% of `B`.
6. **The protocol works from real agent code.** With Strands agents and DynamoDB ledgers, every model call was reserved before it was sent, a denied call was never sent, and every ledger stayed within its budget.

So with no failures, the central counter is the right choice. A decentralized design has to earn its place on availability under partition (spec 02) and on reclaiming crashed agents' budget (spec 03), not on speed.

## 1. Theory

Each node `p` of the agent tree keeps actual spend `x_p`, open worst-case reservations `R_p` and budget delegated to its children `b_c`:

- **HierarchySafety:** `x_p + R_p + Σ_c b_c ≤ b_p` at every node, with `b_root = B`.
- **CommittedSafety:** `Σ x + Σ R ≤ B`, which follows from HierarchySafety by induction.
- **GlobalBudgetSafety:** `Σ x ≤ B`, which follows because every call settles at an actual cost `a ≤ w`.

An LLM call's cost is known only after the response. Reserving the worst case `w = input · p_in + max_tokens · p_out` before the call makes the bound hard; reserving an estimate makes it soft.

`Σ x ≤ B` cannot be kept by every agent spending from the remaining global budget without coordination (it is not I-confluent; Bailis et al. 2014, cited as background). A central counter coordinates on every call. Static quotas and escrow-style delegation (Balegas et al. 2015, the Bounded Counter; O'Neil 1986) coordinate never or rarely, and pay in false denials. Optimistic accounting does not coordinate on the call path and pays in overshoot. The usual weakness of a central counter is latency, but an LLM call takes seconds and a ledger round trip milliseconds, so that weakness should be small. This study measures how small.

## 2. Purpose

For failure-free workloads, establish:

1. what a central counter costs in overhead and messages, at realistic call times and higher latencies;
2. how much utilization and fairness static quotas and hierarchical delegation lose;
3. how much optimistic accounting overshoots.

The answer sets the bar for specs 02–07: what a decentralized design must show to be worth it.

## 3. Methodology

**Three kinds of evidence**, kept apart throughout:

| Evidence | Covers | Does not cover |
|---|---|---|
| TLA+ model, checked with TLC | Hierarchical delegation protocol, bounded tree root → child → grandchild | The other three strategies; trees and budgets beyond the bounds |
| Deterministic simulation (Rust, std only) | All four strategies, synthetic LLM workload, 30 seeds | Real traces, real model behaviour |
| AWS Emulator + Strands | DynamoDB ledger operations, Bedrock API path, real agent code | Performance, cost realism (token counts are synthetic) |

**Workload.** One orchestrator, K = 10 sub-agents, M = 5 workers each, all present from time 0 at no spawn cost (spawn, planning and aggregation tokens are spec 09; results understate total cost but not the relative cost of enforcement). A worker thinks for an exponential time with mean `10 s · rank^s` (`s = 0` uniform, `s = 1.5` skewed; rank 1 is the busiest sub-agent). Each call has 1,000–8,000 input tokens and 100–2,048 output tokens, lasts `400 ms + 15 ms · output tokens` (mean ≈ 16.5 s) and costs at illustrative prices of 3 $/M input and 15 $/M output tokens. A denied request is retried after 5 s with the same tokens. Each worker has its own random stream, so the n-th request of a worker is identical under every strategy (common random numbers). The budget is `B = floor(D · 2/3)`, where `D` is the spend of an unconstrained reference run of the same seed over 900 s; demand is therefore 1.5 × `B`.

**Strategies.**

| Strategy | Admits a call when | Coordination |
|---|---|---|
| Central | the root ledger holds `w` | 1 ms + 2L per admission, plus a settlement message |
| StaticQuota | the sub-agent's ledger holds `w` (it starts with `B/K`) | none |
| Hierarchical | the sub-agent's ledger holds `w`; the root keeps 50% and tops up `B/(4K)` when a sub-agent falls below two maximum worst cases | top-up request and grant |
| Optimistic | `known_others + own_committed + w ≤ B`, where `known_others` comes from a 1 s sync through the root | 2 messages per sub-agent per second |

L is the one-way latency between a sub-agent and the root, 20 ms by default.

**Safety checks.** For Central, StaticQuota and Hierarchical the simulator asserts `committed ≤ B` and `avail ≥ 0` after every event and conservation at the end, so a violation fails the run. For Optimistic it records overshoot.

**Protocol.** Each strategy runs on 30 seeds in each of 31 scenarios: uniform and skewed demand, a latency sweep (1, 20, 100, 300 ms), and one-at-a-time sensitivity sweeps on the skewed scenario: Hierarchical reserve {25, 50, 75}% × top-up {B/(8K), B/(4K), B/(2K)}, budget tightness `D/B` {1.25, 1.5, 2, 3}, skew {0, 0.75, 1.5, 2.25}, K {3, 10, 30}, M {1, 5, 20} and Optimistic sync {250, 1000, 4000} ms. Results are mean ± two-sided 95% Student's t intervals (29 degrees of freedom).

**Metrics.** Utilization `min(Σa, B)/B`; false denial (denied although `B − committed ≥ w` globally) and early false denial (while ≥ 10% of `B` is uncommitted), per attempt and per request; governance overhead (admission latency / call duration); messages per admitted call; reservation slack; fairness as shortfall against the entitlement `min(D_i, B/K)` and Jain's index; and false starvation (time a sub-agent is denied while budget exists elsewhere). The last refinements were added after a 3-seed dry run showed that some original metrics mostly measured the period after the budget ran out.

## 4. Expected results (fixed before running)

Analytic where possible. Mean call duration ≈ 400 + 15 · 1,074 ≈ 16.5 s. "Negligible overhead" means governance overhead < 1%.

E1–E10 were fixed before any run and are not changed. The refined metrics R5.12–R5.16 and the sensitivity sweeps were added after the 3-seed dry run; they have no expectations and are reported descriptively.

| ID | Expectation |
|---|---|
| E1 | Central overhead ≈ `(1 ms + 2L) / 16.5 s`: 0.02% at 1 ms, 0.25% at 20 ms, 1.2% at 100 ms, 3.6% at 300 ms. Central utilization ≈ 1. Central has 0 false denials by definition (its `avail` equals `B − committed`); this is a sanity check, not a finding. |
| E2 | Central, StaticQuota and Hierarchical never exceed `B` (asserted). |
| E3 | Under uniform demand, StaticQuota and Hierarchical reach utilization ≥ 0.99 with early false-denial rate near 0. |
| E4 | Under skewed demand, StaticQuota has a high early false-denial rate (heavy sub-agents run out while light ones hold unused budget) and lower utilization than Central. |
| E5 | Under skewed demand, Hierarchical's early false-denial rate is far below StaticQuota's and its utilization is within 1% of Central, at well under 1 message per call. |
| E6 | Optimistic overshoots in some seeds even without failures. Hard bound: a sub-agent's view of the others is at most `Δ = 2 s + 2L` old, and a worker can start at most `n = 1 + floor(Δ / 1.9 s)` calls in that window (shortest call 1.9 s), so overshoot ≤ `(N − M) · n · w_max` = 45 · 2 · $0.0547 ≈ $4.9 at defaults (valid while L < 0.9 s). Expected overshoot is far lower: a worker cycle is ≈ 26.5 s at rank 1, so ≈ 0.08 admissions per worker per window, ≈ 45 · 0.08 · $0.044 ≈ $0.16, < $1. |
| E7 | Conclusion expected (tests H4 in `docs/research/03-approach-analysis.md`): with no failures the central counter is the best choice on safety, utilization and overhead while its overhead is negligible (< 1%), which by E1 holds up to ≈ 80 ms one-way: in the sweep at 1 and 20 ms, not at 100 or 300 ms. E10 may qualify this on fairness. Decentralized designs must justify themselves by availability (02) and reclaim (03). |
| E8 | Slack ratio ≈ 0.49 for every strategy (it depends only on the workload): mean `w` ≈ 4,500 · 3 + 2,048 · 15 ≈ 44,200 µ$ against mean `a` ≈ 4,500 · 3 + 1,074 · 15 ≈ 29,600 µ$. Peak slack is a few dollars, a noticeable share of `B` when many calls are open at once. |
| E9 | With Strands agents, every model call is reserved before it is sent and settled after it; a denied reservation sends no model call; all ledger invariants hold. |
| E10 | Under skewed demand, Central is first come, first served: demand is ≈ 1.5 · B, so the budget runs out at ≈ 2/3 of the run, and light sub-agents then get nothing for the last third. Rough estimate from demand weights `1/(think_ms · rank^1.5 + 16.5 s)`: ranks 4–10 fall short, total shortfall ≈ 10–15% of `B`. StaticQuota has a shortfall near 0 by construction. Hierarchical lies in between: sub-agents whose demand fits in their initial `B/(2K)` are covered, the rest compete for top-ups. Under uniform demand all three are near 0. |

## 5. Actual results

### 5.1 Formal model

TLC checked all seven invariants (TypeOK, ViewsConservative, AvailNonNegative, HierarchySafety, CommittedSafety, GlobalBudgetSafety, Conservation) on the tree root → child → grandchild, with transfer views that may lag, reorder or repeat.

| Bounds (B, max w, reservations per node, transfer counter) | Distinct states | Depth | Time | Result |
|---|---|---|---|---|
| 2, 2, 2, 3 | 14,056 | 31 | 1 s | all hold |
| 3, 3, 3, 4 | 337,673 | 41 | 5 s | all hold |
| 4, 4, 4, 5 | 6,069,144 | 51 | 63 s | all hold |
| 2, 2, 2, 3, reserve `w − 1` (negative control) | 739 | 6 | < 1 s | GlobalBudgetSafety violated |

The counterexample needs one node and two calls: reserve 1 for a call that may cost 2, reserve 0 for a call that may cost 1, then both cost their worst case, so spend is 3 against `B = 2`. Each call stayed within its own worst case; the bound broke only because the reservations held less.

### 5.2 Simulation: headline numbers (skewed demand, L = 20 ms, B ≈ $10.26)

| Metric | Central | StaticQuota | Hierarchical | Optimistic |
|---|---|---|---|---|
| Utilization | 0.998 | 0.771 | 0.959 | 0.999 |
| Overshoot ($) | 0 | 0 | 0 | 0.007 |
| Early false denials per request | 0 | 0.082 | 0.044 | 0 |
| Messages per admitted call (admission) | 3 | 0 | 0.76 | 52 |
| Governance overhead | 0.25% | 0.01% | 0.01% | 0.01% |
| Fairness shortfall (share of B) | 13.4% | 1.1% | 7.8% | 13.3% |
| Jain's fairness index | 0.953 | 0.9998 | 0.979 | 0.954 |
| Longest false starvation (s) | 0 | 716 | 414 | 3.5 |

All intervals are narrow (utilization ± 0.0003 to ± 0.0073). Under uniform demand (B ≈ $33.78) every strategy uses at least 99.3% of the budget and fairness is near perfect; StaticQuota and Hierarchical are identical there except for messages, because each sub-agent ends with exactly `B/K`.

**Latency.** Central's overhead is 0.02%, 0.25%, 1.21% and 3.62% at 1, 20, 100 and 300 ms one-way, matching `(1 ms + 2L) / 16.5 s`. Its utilization stays at 0.998 at every latency.

**Fairness.** Central's budget runs out at 587 ± 5 s of the 900 s run. After that, the lowest-demand sub-agent is starved for 253 s, and 6.3 of 10 sub-agents end more than 10% below their entitlement. StaticQuota is fair but strands money: under skew its busiest sub-agent is denied for 716 s while budget sits unused in other ledgers.

**Slack.** Worst-case reservations hold 0.49 × the actual spend over the run (0.489–0.493 for every strategy). At their peak the open reservations hold $0.50 uniform and $0.21 skewed, 1.5–2.1% of `B`.

**Optimistic.** It overshot in 350 of 930 runs (38%): $0.055 ± 0.022 on average uniform and $0.007 ± 0.006 skewed; the largest was $0.21, about 3.8 maximum-cost calls.

### 5.3 Sensitivity

| Sweep (skewed) | Effect |
|---|---|
| Hierarchical reserve × top-up | Utilization rises with the reserve: 0.884 at 25%, 0.972 at 75% with top-up B/(8K). Smaller top-ups help utilization and cost messages (0.63 → 1.05 per call). |
| Skew 0 → 2.25 | StaticQuota falls 0.993 → 0.537, Hierarchical 0.993 → 0.833; Central stays ≥ 0.997. |
| Sub-agents K 3 → 30 | Hierarchical falls 0.990 → 0.834 and its messages rise 0.37 → 2.07 per call. |
| Workers M 1 → 20 | Hierarchical rises 0.776 → 0.980 and its messages fall 7.08 → 0.16 per call. |
| Budget tightness D/B 1.25 → 3 | Central stays ≥ 0.996 but grows less fair (Jain 0.983 → 0.832). |
| Optimistic sync 250 → 4,000 ms | Overshoot rises $0.001 → $0.030, messages fall 209 → 13 per call. |

The Hierarchical trends share one cause. Its top-up trigger is a fixed amount (two maximum worst cases, ≈ $0.11), while its shares and top-ups shrink with `B/K`. When a share or top-up is barely above one call, sub-agents ask after nearly every admission and still fall short. A trigger and top-up proportional to each sub-agent's spend rate should remove this; that is a design change for a later spec.

### 5.4 Expected vs actual

| ID | Verdict | Evidence |
|---|---|---|
| E1 | Confirmed | Overhead 0.02 / 0.25 / 1.21 / 3.62%; utilization 0.998; zero false denials (by definition) |
| E2 | Confirmed | Zero overshoot in all 31 × 30 runs; no assertion fired |
| E3 | Confirmed | Uniform utilization 0.993, early false denials ≈ 0 |
| E4 | Confirmed | StaticQuota early false denials 0.877 per attempt; utilization 0.771 |
| E5 | **Refuted** | Early false denials and messages as expected, but utilization 0.959 vs 0.998; best grid point 0.972 |
| E6 | Confirmed | Overshoot in 38% of runs, at most $0.21, far below $4.9 |
| E7 | Confirmed, qualified | Central best on utilization and safety; overhead < 1% up to ≈ 80 ms; not the fairest |
| E8 | Partly refuted | Slack ratio 0.49 confirmed; peak slack $0.2–0.5, not "a few dollars" |
| E9 | Confirmed | See section 6 |
| E10 | Confirmed | Exhaustion at 0.65 of the run; shortfall 13.4% of B (expected 10–15%) |

## 6. Emulator validation

All runs used AWS Emulator 1.0.1302 on loopback, with authentication and telemetry off, and a fresh emulator per run (optionally a persistent `emupersist` service). Ledgers are DynamoDB items. Reserve and settle are conditional updates, and a top-up is a `TransactWriteItems` with a client request token.

**Compatibility check.** Before writing code, the emulator's published trace results were checked for every operation used. All six DynamoDB operations passed their direct traces. For Bedrock `Converse` and `ConverseStream`, the trace that checks `outputTokens ≤ maxTokens` passed, but traces that assert on generated text failed, because the emulator runs no language model and returns stub text. Token usage and `maxTokens` behaved as this study needs.

| Test | Result |
|---|---|
| Ledger operations (12 checks) | Reserve, denial, settle at `a ≤ w`, release, invalid input refused with no write; a top-up sent twice with the same token applied once; conservation |
| Converse under a reservation (8 checks) | Input tokens within the UTF-8 byte bound; `max_tokens = 5` gives 5 output tokens; a denial sends nothing; a failed call settles at `w`; calls sent = reservations |
| Central, 3 × 3 concurrent workers, B = 30,000 µ$ | 47 calls, utilization 0.973, 813 µ$ left (less than one call) |
| Hierarchical, same workers | 44 calls, utilization 0.911; 6 top-ups, each sent twice and applied once |
| Central and Hierarchical, the simulation's team of 10 × 5 workers | the same checks hold: 266 calls at 0.995, and 250 calls at 0.935 with 20 top-ups each applied once |
| Strands budget plugin (6 checks) | Settles at the response usage, at the partial usage of a call cut at `max_tokens`, or at `w` after a failure or a bound violation; a denial sends no request |
| Strands orchestrator + 3 sub-agents as tools | 30 rounds; model calls sent = reservations for every agent (59, 14, 14, 14); no call after a first denial; each ledger within its budget |

The budget plugin is a pair of Strands hooks. The hook before a model call reserves the worst case and fails the call on denial. The hook after the call settles. It runs inside the agent process, so it is a client of the ledger, not the authority: the DynamoDB ledger is. An agent that skips the plugin and holds provider credentials can still call the model. Enforcing that requires a gateway that holds the credentials, which this study does not build. In the Strands test the sub-agents used the Strands Bedrock provider against the emulator. The orchestrator used Strands' scripted mock model, because the emulator's stub text cannot decide to call a tool; its calls still went through its own plugin and ledger.

The emulator checks the API path and the atomicity of the ledger operations. It says nothing about performance or real token counts. Its tests check protocol properties, which a few agents are enough to break, so the 3 × 3 team covers them; the 10 × 5 runs confirm them at the simulation's team size. Utilization and fairness come from the simulation, and each emulator test is one run.

A deployed harness shows why the reservation matters. Agensh (Microsoft, commit `b1b4a11`) has such a gateway: one proxy holds the provider credential and enforces an optional team token budget. It refuses a call only when the tokens of finished calls have reached the limit, and charges each call when it ends, without a reservation. That is Central with a deposit of 0, the rule this study's negative control shows can break the bound: every call in flight when the limit is reached still runs and is charged. Simulation 08 measures the size of that overshoot (`docs/research/01-literature-notes.md`).

## 7. Threats to validity

- **Synthetic workload.** Uniform token and think-time distributions with illustrative prices; no real agent traces were available. Real orchestrators also launch sub-agents in correlated bursts (spec 07).
- **No failures and no spawn cost,** by design; partitions and crashes are specs 02 and 03.
- **Ledger latency only.** The simulator models network latency but no ledger service time or contention. A single DynamoDB item accepts about 1,000 writes per second, roughly 8,000 concurrently active workers at two writes per call (`docs/research/06-candidate-scenarios.md`).
- **Fixed strategy parameters.** Hierarchical's top-up rule is the spec's; a rate-aware rule may close the gap to Central.
- **Bounded formal model.** One three-node tree, small budgets, hierarchical protocol only.
- **Post-hoc metrics.** The refined fairness, starvation and message metrics were added after the dry run; they have no pre-registered expectations.
- **Cost equals bill only if the price list matches the provider's.** The ledger computes cost from reported usage; this is an assumption, not a result.
- **Emulator token usage is synthetic,** and the Strands orchestrator was scripted.
- **Emulator teams are small and each test ran once.** The emulator tests show correctness, not scale. A write that loses to a concurrent DynamoDB transaction on the same item is retried by the ledger, but the emulator produced no such conflict, so that path is untested.

## 8. Reproduce

Toolchain: Rust 1.99.1, OpenJDK 21.0.13 with TLC2 2026.12.16, AWS Emulator 1.0.1302, `strands` 0.1.0 (pinned).

```sh
# Simulation: results.csv, summary.md, viz-data.json in this folder (30 seeds, < 1 s)
cargo run --release -p budget-sim

# Formal model (see formal/01-baseline/README.md for all configs)
cd formal/01-baseline
timeout 120 java -cp "$TLA2TOOLS" tlc2.TLC -config baseline.cfg -deadlock -workers auto MCHierarchicalBudget.tla
timeout 120 java -cp "$TLA2TOOLS" tlc2.TLC -config estimate.cfg -deadlock -workers auto MCHierarchicalBudget.tla

# Emulator and Strands validation (starts its own emulator; needs aws-emulator and curl)
cargo test -p emulator-validation
```

Details: `summary.md` (all metrics), `expected-vs-actual.md` (verdicts), `emulator-notes.md` (emulator runs), `formal/01-baseline/README.md` (bounds and traces).
