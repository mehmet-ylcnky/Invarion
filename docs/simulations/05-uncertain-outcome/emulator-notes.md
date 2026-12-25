# Spec 05 Phase D: emulator notes

Working notes for the Emulator validation section of the report (R8). Emulator: aws-emulator 1.0.1302, AWS SDK for Rust 1.x, strands 0.1.0, the harness of studies 01–04 (`crates/emulator-validation`). Every test starts its own emulator, or uses `EMULATOR_ENDPOINT`, and its own table.

## What the tests run

| Task | Test | What it shows |
|---|---|---|
| D1 | `tests/outcome.rs`, D1 checks | A new ledger operation (`src/ledger.rs`). `charge_late(pk, id, a)` is one transaction that writes `late#<id>` on the condition that it does not exist, and moves `a` from avail to spent. A record delivered twice is charged once. Reconcile uses study 02's `settle_keyed` for the record and `release_keyed` for the deadline. |
| D2 | `tests/outcome.rs`, D2 checks | Central and Hierarchical, 3 sub-agents × 3 workers (B = 30,000 µ$) and 10 × 5 (B = 166,000 µ$), once per policy. Every 5th admitted call is made with a real Converse call whose reply the test drops (it ran; the worker sees a timeout); every 10th is dropped before it is sent (it did not run). A provider-side log keeps the real cost of every call that ran. The reconciler delivers last round's records, each twice; Reconcile's deadline comes one round after that. |
| D3 | `tests/strands_outcome.rs` | Study 04 D3's Strands team: an orchestrator with 3 sub-agents as tools. A model wrapper bills some calls for real and then returns a network error (the reply is lost), and drops others unsent. The budget plugin (`src/strands_plugin.rs`) gets an unknown-outcome policy (`Unknown::Worst`, `Release`, `Reconcile`, `ReleaseCorrect`); after each round a reconciler applies the provider's log. The team runs once per policy until the orchestrator is denied. |

The tests of studies 01–04 that use the changed ledger and plugin (`ledger`, `strands`, `strands_partition`, `strands_reclaim`, `reclaim`, `estimate`, `strands_estimate`) pass unchanged. The plugin's default is still the worst case.

## Results (one run each, 2026-12-26)

"Billed" is what the provider log says the calls that ran cost; "charged" is the ledger's spent.

| Run | Uncertain (ran) | Billed of B | Charged | Bill over B |
|---|---|---|---|---|
| Central 3 × 3, Release | 21 (14) | 37,881 of 30,000 | 29,187 | **+26.3%** |
| Central 3 × 3, Worst case | 11 (7) | 19,251 | 29,193 | no |
| Central 3 × 3, Reconcile | 16 (11) | 29,187 | 29,187 | no |
| Central 3 × 3, Release then correct | 16 (11) | 29,187 | 29,187 | no |
| Hierarchical 3 × 3, Release | 16 (11) | 34,155 | 27,324 | **+13.8%** |
| Hierarchical 3 × 3, Worst case | 9 (5) | 18,009 | 26,595 | no |
| Hierarchical 3 × 3, Reconcile | 16 (8) | 27,945 | 27,945 | no |
| Hierarchical 3 × 3, Release then correct | 15 (10) | 27,945 | 27,945 | no |
| Central 10 × 5, Release | 114 (76) | 212,382 of 166,000 | 165,186 | **+27.9%** |
| Central 10 × 5, Worst case | 60 (40) | 111,780 | 164,880 | no |
| Central 10 × 5, Reconcile | 90 (60) | 165,186 | 165,186 | no |
| Central 10 × 5, Release then correct | 90 (60) | 165,186 | 165,186 | no |
| Hierarchical 10 × 5, Release | 112 (75) | 201,825 | 155,250 | **+21.6%** |
| Hierarchical 10 × 5, Worst case | 59 (39) | 106,191 | 158,613 | no |
| Hierarchical 10 × 5, Reconcile | 84 (56) | 155,250 | 155,250 | no |
| Hierarchical 10 × 5, Release then correct | 85 (56) | 155,250 | 155,250 | no |

In every run:
- conservation held, every uncertain call was resolved and nothing was left reserved;
- Converse calls sent equal the calls that ran;
- every record was applied once although it was delivered twice (Reconcile and Release then correct);
- Reconcile and Release then correct ended with charged = billed.

**D3 Strands** (B = 72,000 µ$):

| Policy | Rounds | Failed calls (ran) | Billed | Charged |
|---|---|---|---|---|
| Release | 11 | 24 (12) | 53,235 | 45,855 |
| Worst case | 8 | 12 (6) | 34,785 | 51,975 |
| Reconcile | 10 | 18 (9) | 43,395 | 43,395 |
| Release then correct | 10 | 24 (12) | 48,930 | 48,930 |

For every agent, model calls sent through Bedrock plus failed calls equal reservations.

## Findings

- **Release hides spending from the ledger.** At every size its ledger ended at or below B while the provider billed 14–28% more. Nothing in the ledger shows it: the overspend is visible only by comparing it with the provider's log. In the Strands run the bill stayed within B (53,235 of 72,000) because the orchestrator ran out first, but the ledger still undercounted by 7,380 µ$, 14%.
- **Worst case is safe and wasteful.** The ledger reached B while the provider billed only 64–68% of it at 10 × 5. The waste is larger than in the simulation (5%) because a third of the uncertain calls never ran and are charged their whole worst case, and the emulator's bills are far below the worst case.
- **Reconcile matches the bill exactly.** Same spend as the known-outcome runs of study 04 (165,186 and 155,250 at 10 × 5), and the double deliveries changed nothing.
- **Release then correct kept the bound here.** Records arrive one round later, and the next round's admissions see the late charges before the budget runs out, as the simulation found with `R` 60 s (overshoot under a cent in 9 of 30 runs). The tests do not reproduce a slow record source.
- **Transaction conflicts:** none in any run.
- **Correctness, not scale.** The overshoot shares (14–28%) are much larger than the simulation's 2.4%: every 5th call is uncertain-and-ran here against 2.5% there, and all calls of a round start at once.

## Limit (R8)

The reconciler is driven by the test, one round after the calls, rather than by a real usage log with its own delay and gaps, so missing records and a deadline shorter than the record delay are checked only in the simulation and TLC. The emulator's Converse bills are close to each other and far below the worst case, which makes Worst case's waste larger than with real output lengths.
