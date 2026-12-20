# Spec 01: expected vs actual results (tasks C2, C3)

Source: `summary.md` and `results.csv` in this folder, 30 seeds, git commit 9f66bcb. Values are mean ± 95% Student's t half-width. Prices are illustrative; agents exist from time 0 at no spawn cost.

## Expectations E1–E10

| ID | Verdict | Evidence |
|---|---|---|
| E1 | **Confirmed** | Central governance overhead 0.02%, 0.25%, 1.21%, 3.62% at L = 1, 20, 100, 300 ms (expected 0.02, 0.25, 1.2, 3.6%). Utilization 0.998–0.999. Zero false denials, a sanity check by definition. |
| E2 | **Confirmed** | Central, StaticQuota and Hierarchical have overshoot 0 in all 31 cases × 30 seeds; the run-time assertions (R4.1 after every event, R4.2 at the end) never fired. |
| E3 | **Confirmed** | Uniform: StaticQuota and Hierarchical utilization 0.9929 ± 0.0003 (≥ 0.99); early false-denial rate per request 0.0001. |
| E4 | **Confirmed** | Skewed: StaticQuota early false-denial rate 0.877 per attempt, 0.082 per request (Central 0); utilization 0.771 vs Central 0.998. |
| E5 | **Refuted** | Skewed: Hierarchical early false-denial rate per attempt 0.125 vs StaticQuota 0.877 (far below, as expected), but per request only halved (0.044 vs 0.082). Messages per call 0.76 (< 1). Utilization 0.959 vs Central 0.998: 3.9 points below, not within 1%. No point of the reserve × top-up grid comes within 1%; the best (reserve 75%, top-up B/(8K)) reaches 0.972. |
| E6 | **Confirmed** | Optimistic overshoot is positive on average in every case (CI excludes 0 in most), e.g. $0.055 ± 0.022 uniform, $0.007 ± 0.006 skewed; about one worst-case call, < $1, far below the $4.9 bound. Over all 930 Optimistic runs (31 cases × 30 seeds), 350 overshoot (38%); the largest is $0.206 (uniform, seed 29), about 3.8 maximum worst-case calls. |
| E7 | **Confirmed, qualified by E10** | Among the hard strategies Central has the highest utilization at every latency and in every sweep point (≥ 0.989). Its overhead is < 1% at 1 and 20 ms and above 1% at 100 and 300 ms, as expected. It is not the fairest (E10). |
| E8 | **Partly refuted** | Slack ratio 0.489–0.493 for every strategy (confirmed). Peak slack is $0.50 (1.5% of B) uniform and $0.21 (2.1% of B) skewed, not "a few dollars" (refuted): with 50 workers at most about 50 calls are open at once. |
| E9 | **Confirmed** | Strands orchestrator + 3 sub-agents (D7): calls sent = successful reservations for every agent (59, 14, 14, 14); no sub-agent sent a call after its first denial; every ledger within its budget, conserved, nothing left reserved. The plugin's settle rules were checked one by one in D6. See `emulator-notes.md`. |
| E10 | **Confirmed** | Skewed: Central's budget runs out at 587 ± 5 s (0.65 of the run, expected ≈ 2/3); fairness shortfall 13.4% of B (expected 10–15%); 6.3 sub-agents short by more than 10% of entitlement (expected ranks 4–10, i.e. 7); the lowest-demand sub-agent is starved for 253 s. StaticQuota shortfall 1.1%, Hierarchical 7.8% (in between). Uniform: shortfall 1.6% (Central), 0.7% (StaticQuota, Hierarchical); no sub-agent short by more than 10%. |

## Refined metrics (R5.12–R5.16, no expectations)

- **Admission messages per admitted call:** Central exactly 3; Hierarchical 0.76 skewed, 0.24 uniform; Optimistic 52 skewed, 16 uniform (syncs are paid whether or not calls happen). The plain R5.6 count for Central, 8–14, is dominated by denied retries after exhaustion.
- **Exhaustion time:** Central and Optimistic run out at 586–594 s; StaticQuota and Hierarchical never reach global exhaustion (900 s) because money stays stranded in other ledgers.
- **False starvation:** Central 0 everywhere. StaticQuota 716 s for the highest-demand sub-agent under skew, and 337 s even under uniform demand once quotas are fragmented. Hierarchical 414 s skewed. Optimistic 1–4 s, the time for a stale view to catch up.
- **Fairness:** Jain's index skewed: StaticQuota 0.9998, Hierarchical 0.979, Optimistic 0.954, Central 0.953.

## Sensitivity sweeps (C3)

Skewed, L = 20 ms, one parameter at a time; every other parameter at its default.

| Sweep | What changes |
|---|---|
| Hierarchical reserve × top-up | Utilization rises with the reserve and with smaller top-ups (0.884 at reserve 25% → 0.972 at reserve 75%, B/(8K)); messages per call rise as top-ups shrink (0.63 → 1.05). A 25% reserve leaves too little to move to the busy sub-agents. |
| Budget tightness D/B 1.25 → 3 | Central stays ≥ 0.996 utilization but grows less fair (Jain 0.983 → 0.832, shortfall 7.5% → 31% of B). Hierarchical messages per call rise 0.44 → 2.84. StaticQuota utilization rises 0.72 → 0.92, because light sub-agents can now use their whole quota. |
| Skew s 0 → 2.25 | StaticQuota utilization falls 0.993 → 0.537, Hierarchical 0.993 → 0.833, Central stays ≥ 0.997. Hierarchical's gain over StaticQuota grows with skew. |
| Sub-agents K 3 → 30 | Hierarchical utilization falls 0.990 → 0.834 and messages rise 0.37 → 2.07; StaticQuota 0.953 → 0.573. At K = 3 Hierarchical is within 0.7 points of Central. |
| Workers per sub-agent M 1 → 20 | Hierarchical utilization rises 0.776 → 0.980 and messages fall 7.08 → 0.16. At M = 1 it degenerates. |
| Optimistic sync 250 → 4,000 ms | Overshoot grows $0.001 → $0.030, messages per call fall 209 → 13; utilization ≈ 0.998–0.9996. |

**Hierarchical's threshold does not scale.** The top-up trigger is a fixed 2 × max worst case (≈ $0.11), while shares and top-ups scale with B/K. When B/K is small (M = 1, K = 30, tight budgets) a share or a top-up is barely above one call, so sub-agents ask for top-ups after nearly every admission and still fall short. This explains the K, M and D/B trends. A threshold and top-up proportional to a sub-agent's recent spend rate would likely fix it; that is a design change for a later spec, not a result of this one.

**Consistency checks.** Parameters a strategy does not use leave its results unchanged (reserve × top-up for Central, StaticQuota, Optimistic; sync interval for Central, StaticQuota, Hierarchical). The default point of every sweep reproduces the protocol's skewed L = 20 ms row.

## Conclusion for spec 01

With no failures, a central counter is the best enforcement choice for these LLM workloads on safety and utilization at every tested latency, and on overhead up to about 80 ms one-way. Its weaknesses are first-come-first-served unfairness under skewed demand (E10) and latency, not lost budget. No Hierarchical configuration matched it within 1% utilization. StaticQuota is the fairest by construction and wastes up to 46% of the budget under high skew. Optimistic matches Central's utilization and overshoots by about one call. Decentralized designs must justify themselves by availability (spec 02) and reclaim (spec 03), and Hierarchical needs a spend-rate-aware top-up rule to be competitive.
