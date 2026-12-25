# What does a hard budget cost, and what if its estimate is wrong?

**Spec 04: reservation estimation error.** Technical white paper, Invarion project, December 2026.

## Summary

Every hard bound in studies 01–03 rests on one assumption: before a call starts, the ledger holds the call's true worst case `w = input · p_in + max_tokens · p_out`. This study tests that assumption. It asks what holding `w` costs, what happens with a smaller hold or none at all (the rule of a deployed harness, Agensh), what a wrong estimate does, and what a generous output cap does. It uses study 01's four strategies, workload and seeds; every run is compared with the same run under study 01's rule. The evidence is a TLA+ model checked with TLC, a deterministic simulation (34 cases, 30 seeds), and ledger and agent code against a local AWS Emulator.

Findings:

1. **At study 01's output cap, holding the worst case costs almost nothing.** Every smaller hold gains at most 0.2 points of utilization for the central counter, which already uses 99.8% of `B`.
2. **Holding nothing overspends by about 3% of the budget, in every run.** Central with Agensh's rule overshoots `B` in 30 of 30 runs, by $0.33 (11 mean calls). The share stays near 3% when calls are 13 times larger or there are 5 times more workers; in dollars it grows with both.
3. **The overspend is bounded, and the bound is checked.** A ledger overspends by at most the shortfall of the calls in flight, `Σ max(0, a − h)`. TLC confirms that bound and that it is tight; the simulator asserted it in every run of every case; DynamoDB shows the overspend as a negative balance.
4. **A median hold breaks the bound almost always.** Holding the median output overshoots in 29 of 30 runs, not half, because long calls are the under-held ones and stay in flight longer. A 90th-percentile hold or higher almost never overshoots.
5. **Most estimate errors are absorbed.** A 20% input underestimate under-holds 9% of calls but never overshoots for the hard strategies; ledger prices 10% too low overshoot in 7 of 30 runs, by less than a cent.
6. **A generous output cap makes the worst case very expensive.** At a 128k-token cap, holding the worst case halves Central's utilization and stops static quotas completely. A 95th-percentile hold restores both.
7. **A local budget can break while the team budget holds.** Holding nothing, static quotas overdraw half their ledgers and never overshoot `B`; the Strands orchestrator overdrew its own ledger while the team stayed within budget.

So the worst-case hold is safe and cheap when the output cap is close to typical outputs. Its cost is the ratio of cap to typical output; a high quantile of the real output length keeps the bound in practice at almost no cost, while "none" gives up about 3% of the budget every run.

## 1. Theory

**Why holding `w` is enough, and what it costs.** A ledger admits a call only if its available balance covers the hold `h`, and settles it at the actual cost `a`. If `a ≤ h` for every call, no ledger goes below zero and the team stays within `B` (study 01). The cost is the money held but not spent, `Σ (h − a)` over the calls in flight: about a third of every open call (mean `a` $0.0296, mean `w` $0.044).

**The overshoot bound.** At its last admission a ledger's balance covers the hold. Afterwards each settlement of a call then in flight changes the balance by `h − a`. So a ledger ends at most the shortfall of the calls in flight at that moment below zero: `overshoot ≤ peak of Σ_open max(0, a − h)`. With a fixed deficit `h = w − d` that is at most (calls in flight) × `d`; holding nothing, it is the full cost of the calls in flight.

**Local versus global.** Static quota and Hierarchical have one ledger per sub-agent. A ledger can be overdrawn while the team total stays within `B`, because another ledger still holds unspent money. The team overshoot is at most the sum of the overdrafts.

**Generous caps.** `w` grows with the cap; the actual cost does not. At 128k output tokens and $15/M, `w` ≈ $1.93 against a mean actual cost of $0.03, more than any sub-agent's share of study 01's budget (B ≈ $10.26).

## 2. Purpose

1. Measure what worst-case reservation costs, and what smaller holds gain and overshoot.
2. Measure the overshoot of the deployed "none" rule, and what it grows with.
3. Show which estimate errors break the bound in practice, and by how much.
4. Measure what generous output caps do to worst-case reservation, and whether a learned hold fixes it.
5. Check the overshoot bound formally and on DynamoDB.

## 3. Methodology

**Three kinds of evidence**, kept apart throughout:

| Evidence | Covers | Does not cover |
|---|---|---|
| TLA+ model, checked with TLC | One ledger with a hold `w − d` or nothing, up to 3–4 calls in flight | Several ledgers; real output distributions; time |
| Deterministic simulation (Rust, std only) | All four strategies, study 01's workload, 34 cases × 30 seeds, each paired with the same run under study 01's rule | Real traces and output-length distributions; spawn overhead |
| AWS Emulator + Strands | DynamoDB ledger with holds below the worst case and overdrawn balances; concurrent workers with Converse calls; Strands agents with a hold policy in the budget plugin | Quantile holds and estimate errors (the emulator's replies are all about the same length); scale |

**Reservation policies.** The deciding ledger holds:
- **worst case:** `h = ŵ`, its estimate of `w` (study 01);
- **quantile q** (0.5, 0.9, 0.95, 0.99): the q-quantile of the output distribution instead of the cap;
- **adaptive q95:** the running 95th percentile of the outputs settled so far (a 64-bin histogram), the cap for the first 20 calls;
- **none:** `h = 0`, admitted while the ledger's available balance is above zero (Optimistic: while its view of the committed total is below `B`).

Every policy settles at the actual cost; a bill above the hold takes the balance below zero.

**Estimate errors** (worst-case policy): input bound `ceil(input · f)`, f ∈ {0.8, 0.9, 1.1, 1.5}; ledger prices at 90% and 110% of the provider's; the provider's prices rising by 10% at 450 s without the ledger knowing.

**Workload, budget and strategies** are study 01's: K = 10 sub-agents × M = 5 workers, skewed or uniform demand, outputs uniform in 100–2,048 tokens, 900 s, `B = floor(D · 2/3)`. Extra sweeps: an output cap of 32k or 128k tokens with the same output distribution; mean inputs of 32k and 128k tokens; M = 2 and 10. Every run is paired with the same scenario and seed under the worst-case policy and exact estimates. 34 cases; results are mean ± two-sided 95% Student's t intervals over 30 seeds.

**Metrics** (study 01's, plus): overshoot in $, as a share of `B` and in mean calls; the share of runs that overshoot and the largest; the peak shortfall in flight; under-held calls; overdrawn ledgers and their sum; slack ratio `Σ (h − a) / Σ a`.

**Safety checks.** Study 01's assertions after every event where every hold covers its bill; conservation after every event otherwise. At the end of every run, every hard-strategy ledger is asserted to be at most its own peak shortfall in flight below zero, and the team overshoot at most the sum of those peaks. Studies 01, 02 and 03 are checked unchanged against committed fingerprints.

## 4. Expected results (fixed before running)

Study 01's numbers (skewed, B ≈ $10.26): Central utilization 0.998, Static quota 0.771, Hierarchical 0.959; mean call $0.0296, mean `w` $0.044; peak open slack $0.21 skewed, $0.50 uniform, which puts about 14 calls in flight skewed and 34 uniform.

| ID | Expectation |
|---|---|
| E1 | Safe estimates (worst case with f ≥ 1, k ≥ 1, no price rise) never overshoot and never overdraw a ledger (asserted). Every run of every case has overshoot ≤ its peak shortfall in flight (asserted). |
| E2 | **None** overshoots in almost every Central run: skewed ≈ $0.4 (≈ 4% of B, about 14 mean calls), uniform ≈ $1.0 (≈ 3%). The overshoot is close to the peak shortfall in flight, because every call is under-held. |
| E3 | **Quantile, Central:** q50 overshoots in about half of the runs by a few cents (the shortfalls and slacks of the calls in flight cancel on average); q ≥ 0.9 almost never overshoots, because the mean hold is above the mean cost. Utilization gains at most 0.2 points: Central is at 0.998 already. |
| E4 | **Static quota and Hierarchical** gain more from smaller holds than Central, because money left below `w` in a sub-agent ledger is unusable: up to +2 points at q95, more with none. With none they overdraw most busy sub-agent ledgers, but the team overshoot of `B` is smaller than Central's, because quiet sub-agents keep unspent money. |
| E5 | **Adaptive q95** matches q95 within its interval once warmed up (20 calls take under a minute). |
| E6 | **Input bound 0.8 and 0.9, ledger prices at 90%:** under-held calls ≈ 5–15%, but overshoot in fewer than 10% of runs and below $0.05: the output slack of the other calls in flight absorbs it. Bound 1.1 and 1.5, prices at 110%: no overshoot; utilization falls, at most 1 point for Central and 1–3 points for Static quota and Hierarchical. |
| E7 | **Provider +10% at 450 s:** under-held only when the call's actual cost is above 91% of `w` (about 5% of calls after 450 s); overshoot rare and below $0.05. |
| E8 | **Output cap 32k, worst case** (`w` ≈ $0.49): Central utilization ≈ 0.95 (the last half `w` is never admitted, and concurrency is limited to about 20 calls); Static quota and Hierarchical lose much more (shares of $1.03 and $0.51 admit one or two calls). **Cap 128k** (`w` ≈ $1.93): Central at most 5 calls in flight, utilization ≈ 0.6–0.8; Static quota and Hierarchical admit nothing (utilization 0). q95 and adaptive q95 restore study 01's utilization at both caps; none overshoots as in E2. |
| E9 | **Input size 32k and 128k:** input is known exactly, so the output slack is a smaller share of each call; worst case's slack ratio falls from 0.49 to ≈ 0.15 and ≈ 0.04. None's overshoot in $ grows with the call size, and stays near 4% of B. |
| E10 | **Concurrency M = 2 and 10, none:** overshoot in $ grows about linearly with M (about $0.16 and $0.8); as a share of B it stays near 4%, because B grows with M too. |
| E11 | TLC: exact holds keep `GlobalBudgetSafety`; a deficit `d` breaks it, and `spent ≤ B + MaxOpen · d` holds and is tight; for none, `MaxOpen · MaxW` holds and is tight. Studies 01–03's configurations give their recorded results. |
| E12 | Emulator: with worst case no ledger is overdrawn; with none every ledger's overspend is at most the shortfall in flight at its last admission, and conservation holds, at both sizes; with Strands, the overshoot appears only without holds. |

## 5. Actual results

Simulation only. The formal results are in section 6 and the emulator results in section 7.

### 5.1 Policies (skewed, B ≈ $10.26)

| Policy | Central: utilization / overshoot (runs) | Static quota: utilization / overdrawn ledgers | Hierarchical: utilization / overshoot (runs) | Calls under-held |
|---|---|---|---|---|
| worst case | 0.998 / 0 | 0.771 / 0 | 0.959 / 0 | 0% |
| q50 | 1.000 / $0.041 (29 of 30) | 0.780 / 1.7 | 0.974 / 0 | 50% |
| q90 | 0.998 / 0 | 0.773 / 0.1 | 0.962 / 0 | 9.9% |
| q95 | 0.998 / < $0.001 (1 of 30) | 0.772 / 0 | 0.960 / 0 | 4.7% |
| q99 | 0.998 / 0 | 0.771 / 0 | 0.959 / 0 | 0.9% |
| adaptive q95 | 0.998 / 0 | 0.771 / 0 | 0.960 / 0 | 2.1% |
| none | 1.000 / **$0.327 (30 of 30)** | 0.810 / 4.8 | 0.997 / $0.154 (23 of 30) | 100% |

"None" overshoots by 3.2% of `B` (11 mean calls, at most $0.54). Its peak shortfall in flight is $0.59, so the overshoot is a little over half the bound. Under uniform demand (B ≈ $33.78) "none" overshoots by $1.04 (3.1%) for Central and $0.98 for Static quota and Hierarchical, in every run. Smaller holds raise the slack-limited strategies little: q95 adds 0.09 points for Static quota and 0.13 for Hierarchical; "none" adds 3.9 and 3.8 points. With "none", Static quota overdraws 4.8 of its 10 ledgers but never overshoots `B`.

### 5.2 Estimate errors (worst case, skewed)

| Error | Calls under-held | Central overshoot (runs) | Utilization change, Central / Static quota / Hierarchical |
|---|---|---|---|
| input bound 80% | 9.3% | 0 | 0 / +0.1 / +0.2 points |
| input bound 90% | 4.1% | 0 | 0 / +0.1 / +0.1 |
| input bound 110% | 0 | 0 | −0.03 / −0.03 / −0.15 |
| input bound 150% | 0 | 0 | −0.04 / −0.3 / −0.4 |
| ledger prices 90% | 15.4% | $0.0006 (7 of 30), at most $0.004 | +0.1 / +0.3 / +0.4 |
| ledger prices 110% | 0 | 0 | −0.05 / −0.2 / −0.4 |
| provider +10% at 450 s | 3.7% | $0.0001 (2 of 30) | +0.03 / +1.5 / +0.6 |

No hard strategy other than Central overshot with any error. The price rise raises Static quota's and Hierarchical's utilization only because the same calls cost more after it.

### 5.3 Output cap, input size, concurrency

| Case | Central | Static quota | Hierarchical |
|---|---|---|---|
| cap 32k, worst case | 0.920 | 0.506 | 0.493 |
| cap 32k, q95 / adaptive q95 | 0.998 / 0.998 | 0.772 / 0.771 | 0.825 / 0.859 |
| cap 128k, worst case | **0.507** | **0** | **0.173** |
| cap 128k, q95 / adaptive q95 | 0.998 / 0.998 | 0.772 / **0** | 0.807 / 0.769 |
| cap 32k or 128k, none: overshoot | $0.327 | 0 | $0 / $0.023 |

At 128k, Static quota's shares ($1.03) are below `w` ($1.93): it admits nothing. Hierarchical's top-up rule asks the root for money below two maximum worst cases, so the root keeps sending top-ups until a sub-agent holds one `w`; it reaches 0.173. Adaptive q95 holds the cap until 20 calls have settled, so with Static quota no call is ever admitted and nothing is learned.

| Case | Slack ratio, worst case | "None" overshoot, Central | Share of B |
|---|---|---|---|
| mean input 4.5k (default) | 0.49 | $0.327 | 3.2% |
| mean input 32k | 0.130 | $1.06 | 2.7% |
| mean input 128k | 0.037 | $3.69 | 2.7% |
| M = 2 workers | | $0.137 | 3.3% |
| M = 10 workers | | $0.634 | 3.1% |

### 5.4 Expected vs actual

| ID | Verdict | Evidence |
|---|---|---|
| E1 | Confirmed | Safe estimates: 0 overshoot and 0 overdrawn ledgers; the shortfall bound held in every run |
| E2 | Confirmed, smaller | "None": $0.327, 3.2% of `B`, 11 calls, every run (≈ $0.4, 4%, 14 calls expected); uniform $1.04 as expected; the overshoot is about 55% of the peak shortfall, not close to it |
| E3 | **Partly refuted** | q ≥ 0.9 as expected; q50 overshoots in 29 of 30 runs, not about half: long calls are under-held and stay in flight longer |
| E4 | **Partly refuted** | q95 gains ≈ 0.1 points, not up to 2; "none" gains 3.8–3.9 points; Static quota never overshoots `B` while overdrawing half its ledgers |
| E5 | Confirmed | Adaptive q95 equals q95 within the intervals |
| E6 | **Partly refuted** | Input-bound errors absorbed as expected; prices at 90% overshoot in 7 of 30 runs (< 10% expected), by under a cent; overestimates cost 5–10 × less than expected |
| E7 | Confirmed | 3.7% under-held; 2 of 30 runs overshoot by $0.0001 |
| E8 | **Partly refuted** | Cap 128k: Central 0.507 (0.6–0.8 expected), Hierarchical 0.173 (0 expected); q95 does not restore Hierarchical; adaptive q95 leaves Static quota at 0 |
| E9 | Confirmed | Slack ratio 0.130 and 0.037; overshoot share 2.7% |
| E10 | Confirmed | $0.137 / $0.327 / $0.634 for M = 2 / 5 / 10, about 3% of `B` each |
| E11 | Confirmed, with a correction | Section 6 |
| E12 | Confirmed, with a nuance | Section 7 |

Details and reasons are in `expected-vs-actual.md`. Two corrections matter for the conclusions. First, a hold at the median of all calls is below the median of the calls in flight, because cost and duration both grow with the output; any hold must be set against the calls running when the money runs out, not against the average call. Second, worst-case reservation's cost depends on the cap: negligible at the cap study 01 used, and enough to stop a team at a generous one.

## 6. Formal model

All results are bounded checks of one ledger (`formal/04-estimate/EstimateBudget.tla`): budget `B = 3` (4 in the `-large` configs), calls of true worst case 1–3 settling at any cost up to it, at most 3 (4) calls in flight and 5 (6) in a behaviour. They cover any strategy whose ledgers admit against their own balance, one ledger at a time.

| Config | Hold | Checked | Distinct states | Result |
|---|---|---|---|---|
| `exact` | `w` | `GlobalBudgetSafety`, `Conservation` | 167 | hold |
| `deficit` | `w − 1` | `GlobalBudgetSafety` | 387 when stopped | **violated** |
| `deficit-bound` | `w − 1` | `spent ≤ B + MaxOpen · d` | 899 | holds |
| `deficit-tight` | `w − 1` | `spent ≤ B + MaxOpen · d − 1` | 899 | **violated** |
| `none` | 0 | `spent ≤ B + MaxOpen · MaxW` | 2,116 | holds |
| `none-tight` | 0 | `spent ≤ B + MaxOpen · MaxW − 1` | 2,116 | **holds** |
| `none-tight2` | 0 | `spent ≤ B + MaxOpen · MaxW − 2` | 2,116 | **violated** |

The larger configs give the same results (5,285 and 14,197 states). `deficit-tight`'s trace: three calls of worst case 1, 2 and 3 are admitted with holds 0, 1 and 2, emptying the ledger, and each costs its worst case: spent = B + 3.

**Correction.** The design expected the "none" bound to be `MaxOpen · MaxW` and tight; the tight bound is one less. Admitting while the balance is above zero means at least one unit was left at the last admission. In money with cents that unit is a cent: the bound is "spend just below `B`, plus the full cost of every call in flight".

**Regression.** The 15 configurations of studies 01–03 were rerun unchanged and each gave its recorded result.

## 7. Emulator validation

All ledgers live in one local AWS Emulator (1.0.1302). Two ledger operations are new: `reserve_hold` admits a hold below the worst case (a hold of 0 while `avail > 0`), and `settle_over` settles at a bill above the hold in one conditional update, so the balance can go below zero.

| Test | Result |
|---|---|
| Ledger operations (2 checks) | A hold of 0 is admitted at avail 100 and refused at −50; a bill of 150 on a hold of 0 leaves avail −50 with conservation; study 01's `settle` still refuses a bill above its hold |
| Central and Hierarchical, 3 × 3 and 10 × 5 workers, holding the worst case | 45–266 calls; within `B`, no ledger overdrawn, conservation; Converse calls = reservations |
| The same, holding nothing | Central 10 × 5: 300 calls, overshoot 20,300 µ$ (12.2% of `B`), the root's overdraft below the 31,050 µ$ shortfall of its last round; Hierarchical: each of 10 sub-agents overdrawn by 2,030 against 3,105; team overshoot = Σ overdrafts; conservation in every run |
| Strands orchestrator + 3 sub-agents, plugin holding the worst case | 11 rounds; no ledger overdrawn; model calls = reservations for every agent |
| The same, plugin holding nothing | 15 rounds; the orchestrator's ledger 1,440 µ$ below zero, less than its largest call (1,500 µ$); **the team stayed within `B`** |

The tests of studies 01–03 that use the changed ledger and plugin pass unchanged. The emulator's overshoot share (12%) is larger than the simulation's because every worker of a round starts at once and the budget is only 45–60 calls; the sizes come from the simulation. The emulator's replies are all about the same length, so quantile holds and estimate errors are tested only in the simulation. No transaction conflict occurred.

## 8. Threats to validity

- **Synthetic output lengths.** Outputs are uniform in 100–2,048 tokens. Real outputs are skewed and depend on the task; quantile holds and the length bias of section 5.4 depend on that distribution.
- **Duration tied to output.** A call takes 400 ms + 15 ms per output token. That ties cost to duration and causes the q50 result; a provider with a different speed profile would change it.
- **Fixed policies.** No policy adapts per agent or per task, and the adaptive one learns a single team-wide quantile.
- **Hierarchical's top-up rule scales with the cap**, which drives its results at 32k and 128k; another rule would give other numbers.
- **One ledger in the formal model**, with up to 4 calls in flight.
- **Emulator tests ran once each,** round-based, with nearly identical replies; no real network faults, and no measurement under load.
- **Study 01's synthetic workload,** illustrative prices and no spawn cost.

## 9. Reproduce

Toolchain: Rust 1.99.1, OpenJDK 21.0.13 with TLC2 2026.12.16, AWS Emulator 1.0.1302, `strands` 0.1.0 (pinned).

```sh
# Simulation: results.csv, summary.md, viz-data.json and trace.json in this folder (30 seeds, < 1 s)
cargo run --release -p budget-sim -- --study 04

# Studies 01-03's results are unchanged (compare with committed fingerprints)
cargo test --release -p budget-sim -- --ignored

# Formal model (commands, bounds and traces in formal/04-estimate/README.md)
cd formal/04-estimate
TLA2TOOLS=~/tools/tla2tools.jar sh rerun-regression.sh
for c in exact deficit deficit-bound deficit-tight none none-tight none-tight2; do
  timeout 300 java -cp "$TLA2TOOLS" tlc2.TLC -config $c.cfg -deadlock -workers auto MCEstimateBudget.tla
done

# Emulator and Strands validation (starts its own emulator; needs aws-emulator and curl)
cargo test -p emulator-validation --test estimate
cargo test -p emulator-validation --test strands_estimate
```

Details: `summary.md` (all metrics), `expected-vs-actual.md` (verdicts), `emulator-notes.md` (emulator runs), `formal/04-estimate/README.md` (model, bounds and traces).
