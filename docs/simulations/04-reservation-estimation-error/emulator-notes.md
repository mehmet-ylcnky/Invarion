# Spec 04 Phase D: emulator notes

Working notes for the Emulator validation section of the report (R8). Emulator: aws-emulator 1.0.1302, AWS SDK for Rust 1.x, strands 0.1.0, the harness of studies 01–03 (`crates/emulator-validation`). Every test starts its own emulator, or uses `EMULATOR_ENDPOINT`, and its own table.

## What the tests run

| Task | Test | What it shows |
|---|---|---|
| D1 | `tests/estimate.rs`, D1 checks | Two new ledger operations (`src/ledger.rs`). `reserve_hold(pk, h)` reserves a hold that may be below the worst case; a hold of 0 is admitted only while `avail > 0`. `settle_over(pk, h, a)` settles at a bill above the hold in one conditional update (`reserved ≥ h`), so `avail` can go below zero. Study 01's `settle` still refuses `a > w`. |
| D2 | `tests/estimate.rs`, D2 checks | Central and Hierarchical with concurrent workers and real Converse calls, at 3 sub-agents × 3 workers (B = 30,000 µ$) and the simulation's 10 × 5 (B = 166,000 µ$). Every worker holds the worst case, or nothing. Rounds run until no ledger admits a call and the root grants no top-up. All calls of a round run at once and settle before the next round. Hierarchical: the root keeps 50%, and a sub-agent below two worst cases gets a top-up of B/(4K). |
| D3 | `tests/strands_estimate.rs` | Study 03 D4's Strands orchestrator with 3 sub-agents as tools, each with its own ledger topped up from the orchestrator's. The budget plugin (`src/strands_plugin.rs`) gets a hold policy: the run is made once with `Hold::Worst` and once with `Hold::Nothing`, each until the orchestrator is denied. |

The tests of studies 01–03 that use the changed ledger and plugin (`ledger`, `strands`, `strands_partition`, `strands_reclaim`, `reclaim`) pass unchanged. The plugin's default is still the worst case.

## Results (one run each, 2026-12-24)

| Run | Calls | Spent of B | Overshoot | Overdrawn ledgers: overdraft (bound) |
|---|---|---|---|---|
| Central 3 × 3, worst case | 47 | 29,187 of 30,000 | 0 | none |
| Central 3 × 3, nothing | 54 | 33,534 | 3,534 (11.8%) | root: 3,534 (5,589) |
| Hierarchical 3 × 3, worst case | 45 | 27,945 | 0 | none |
| Hierarchical 3 × 3, nothing | 54 | 33,534 | 3,534 (11.8%) | 3 sub-agents: 1,178 each (1,863) |
| Central 10 × 5, worst case | 266 | 165,186 of 166,000 | 0 | none |
| Central 10 × 5, nothing | 300 | 186,300 | 20,300 (12.2%) | root: 20,300 (31,050) |
| Hierarchical 10 × 5, worst case | 250 | 155,250 | 0 | none |
| Hierarchical 10 × 5, nothing | 300 | 186,300 | 20,300 (12.2%) | 10 sub-agents: 2,030 each (3,105) |

The bound is the shortfall of the ledger's last round: Σ of the bills of the calls admitted in it, since nothing was held.

In every run:
- conservation held, nothing was left reserved, and Σ spent equals what the calls cost;
- Converse calls sent equal successful reservations;
- holding the worst case, no ledger was overdrawn and the team stayed within B;
- holding nothing, every overdrawn ledger was short by less than the shortfall of its last round, and the team overshoot equalled Σ of the overdrafts.

**D3 Strands:**
- Worst case: 11 rounds until the orchestrator was denied; spent $0.0459 of $0.072; no ledger overdrawn; model calls sent = reservations for every agent (21, 11, 11, 11).
- Nothing: 15 rounds; spent $0.0603. The orchestrator's ledger ended 1,440 µ$ below zero, less than its most expensive call (1,500 µ$), because each agent has one call in flight at a time. **The team stayed within B**: the sub-agents' ledgers still held money. Model calls sent = reservations (28, 14, 14, 14).

## Findings

- **Correctness, not scale.** The checks are the bound of design section 1 and conservation, which one ledger is enough to break. The emulator's overshoot shares (12%) are much larger than the simulation's 3%. That is a property of these tests, not a disagreement: every worker of a round starts at once, a round admits up to 50 calls, and the budget is only 45 to 60 calls. The sizes come from the simulation.
- **Overspending is visible in the ledger.** With `settle_over`, a ledger that spent more than it held ends with a negative balance, and the sum of negative balances is the team overshoot (minus what other ledgers still hold). An audit of the ledger alone finds it.
- **Local overdraft, team bound kept.** In the Strands run, as with Static quota in the simulation, a per-agent ledger was overdrawn while the team total stayed within B.
- **Transaction conflicts:** none in any run, so the retry path is still untested.
- **Round-based.** Admissions within a round race each other, so the counts vary between runs; what the checks assert does not.

## Limit (R8)

The emulator's Converse returns replies of almost the same length for every prompt (identical sub-agents had identical overdrafts), so the bills are close to each other and far below the worst case. The tests therefore check the two extreme policies, not quantile holds or estimate errors, whose effect depends on the distribution of real output lengths. Those come from the simulation.
