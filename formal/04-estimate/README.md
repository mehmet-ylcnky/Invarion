# Formal evidence for spec 04: reservation estimation error

All results are bounded checks of one ledger, not proofs for every budget. They cover any strategy whose ledgers admit against their own balance (Central, Static quota, Hierarchical) one ledger at a time; the team bound follows by summing over ledgers, which is not checked here.

| Task | What | Status |
|---|---|---|
| A1 | studies 01–03, rerun unchanged | **done**: all 15 configurations give their recorded results |
| A2 | `EstimateBudget.tla`, `MCEstimateBudget.tla` | **done** |
| A3 | configs below | **done**: the deficit bound holds and is tight; the "none" bound is one less than designed |
| A4 | `export_trace.py formal/04-estimate` | **done**: 26 runs, 5 counterexamples; studies 01–03's `tlc.json` byte-identical |

## A1: regression (R7.4)

`rerun-regression.sh` is study 03's script with study 03's five configurations added; same rule (a passing config must match distinct states and depth, a failing one the violated property). Logs in `regression/<study>/`. Result, 2026-12-24: all 15 match.

```sh
cd ~/multi-agent-iam/formal/04-estimate
TLA2TOOLS=~/tools/tla2tools.jar sh rerun-regression.sh
```

## A2: the model (R7.1)

One ledger with budget `B`. A call has a true worst case `w ∈ 1..MaxW` and settles at any actual cost `a ∈ 0..w`. The ledger holds `Hold(w) = max(w − D, 0)`:
- `D = 0`: study 01's rule;
- `0 < D < MaxW`: a fixed deficit, the shape of an input bound or price that is too low;
- `D ≥ MaxW`: hold nothing, admit while `avail > 0` (Agensh).

A settlement adds `Hold(w) − a` to `avail`, which may go negative. At most `MaxOpen` calls run at once and `MaxCalls` in a behaviour.

**Bounds.** `B = 3`, `MaxW = 3`, `MaxOpen = 3`, `MaxCalls = 5`: three calls can be under-held at once, which is what the bound `MaxOpen · D` is about, and two more calls let money freed by a low settlement be admitted again. The `-large` configs repeat the bound checks with `B = 4`, `MaxOpen = 4`, `MaxCalls = 6`.

## A3: results (R7.2, R7.3)

TLC2 2026.12.16, 14 workers.

| Config | D | Checked | Distinct states | Result |
|---|---|---|---|---|
| `exact` | 0 | `GlobalBudgetSafety`, `Conservation` | 167 | hold |
| `deficit` | 1 | `GlobalBudgetSafety` | 387 when stopped | **violated**, 7 states |
| `deficit-bound` | 1 | `spent ≤ B + 3` (= MaxOpen · D), `Conservation` | 899 | hold |
| `deficit-tight` | 1 | `spent ≤ B + 2` | 899 | **violated**, 7 states |
| `deficit-bound-large` | 1 | `spent ≤ B + 4` | 5,285 | holds |
| `deficit-tight-large` | 1 | `spent ≤ B + 3` | 4,205 when stopped | **violated** |
| `none` | 3 | `spent ≤ B + 9` (= MaxOpen · MaxW), `Conservation` | 2,116 | hold |
| `none-tight` | 3 | `spent ≤ B + 8` | 2,116 | **holds** (design expected a violation) |
| `none-tight2` | 3 | `spent ≤ B + 7` | 2,116 | **violated**, 9 states |
| `none-tight-large` | 3 | `spent ≤ B + 11` | 14,197 | holds |
| `none-tight2-large` | 3 | `spent ≤ B + 10` | 14,197 | **violated** |

**Deficit.** `deficit-tight`'s trace: three calls of worst case 1, 2 and 3 are admitted with holds 0, 1 and 2 (avail 3 → 0), and each settles at its worst case: spent 6 = B + 3. Every call in flight is short by exactly `D`, and nothing else can be: the bound `MaxOpen · D` is reached and no larger overshoot exists.

**None: a correction to E11.** The bound is `MaxOpen · MaxW − 1`, not `MaxOpen · MaxW`. With integer money, "admit while avail > 0" means avail ≥ 1 at the last admission, so at most `B − 1` was spent then. `none-tight2`'s trace reaches `B + 8 = 11`: three calls are admitted, one settles at 2, and with avail 1 a fourth is admitted; the three in flight then settle at 3 each. In money with cents the "− 1" is one cent: the bound is "the spend just below `B`, plus the full cost of every call in flight".

What this establishes, within these bounds, for one ledger: a hold short of the true worst case by at most `d` overspends by at most (calls in flight) × `d`, and that is reached; holding nothing overspends by up to the full cost of the calls in flight. Both are the "shortfall in flight" of design section 1, which the simulator asserts for every run.
