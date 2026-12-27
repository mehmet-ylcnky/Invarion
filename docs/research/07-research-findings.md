# Research findings so far

What studies 01–05 established, in one place. Each line comes from the study's `report.md`, where the numbers, methods and limits are. Unless stated, the numbers are the central counter under skewed demand, mean of 30 seeds, with the budget B ≈ $10.26 set to two thirds of the team's demand. Properties are named as in `08-invariant-catalogue.md`.

## What the budget guarantees, and under which assumptions

The guarantee studied is a **hard limit on what the providers bill the team** (P1), not on what the ledger has counted. Up to study 04 the two are the same, because every call reports its cost. Study 05 separates them: when a call ends without an answer, the ledger can stay within B while the bill goes over.

The three hard strategies (central counter, static quota, hierarchical) keep that limit whenever these hold:

1. **Every hold covers its bill.** The ledger reserves the call's true worst case before it starts (study 01, study 04).
2. **Every bill reaches the ledger before the money is spent again.** A call without an answer keeps its hold until the provider's usage record arrives (study 05).
3. **Every message is applied at most once.** Settlements, releases and late charges carry an id the ledger remembers (studies 02, 05).
4. **A revoked sub-agent cannot spend.** Revocation moves its ledger to a new epoch and refuses the old one (study 03). This protects who may spend; the total is safe without it.
5. **Agents cooperate.** The budget plugin runs inside the agent, which holds its own credentials. An agent that bypasses the plugin is not covered until study 07.

Optimistic accounting has no hard bound: it overspends with no failure at all, by up to its in-flight bound (P8).

## Findings by study

### 01 Central vs local, with nothing failing
- Coordination is cheap for LLM calls: a central round trip is 0.25% of a 16.5 s call at 20 ms, under 1% up to about 80 ms.
- The central counter used 99.8% of B, hierarchical 95.9%, static quotas 77.1%: money is stranded with quiet sub-agents.
- The central counter's weakness is fairness: first come, first served left light sub-agents 13.4% of B short of a fair share.
- Optimistic overspent in 38% of runs, by about one call.
- Reserving an estimate instead of the worst case breaks the bound in a 5-step TLC trace.
- Strands agents with DynamoDB ledgers: every model call was reserved before it was sent, and a denied call was never sent.

### 02 Network partition
- The hard strategies never exceeded B in 3,240 partition runs; everything held by lost messages was cleared within 1 s of heal.
- The central counter stops the cut-off side completely: no call admitted while cut off.
- Hierarchical keeps the cut-off side working on the money it already holds: 22% of its normal work with the busiest cut off, 100% with the quietest.
- Optimistic loses its bound when a partition is open as the budget runs out: 25–50% of B over.
- Exactly-once settlement needs tombstones: without them, TLC shows a late request holding money for good.

### 03 Crash and reclaim
- The hard strategies never exceeded B in 1,980 crash runs; with epochs, no call was admitted for a revoked incarnation.
- Without reclaim, static quotas strand a crashed sub-agent's whole share: 28% of B with three crashed.
- Reclaim gets the money back in 26 s, and hierarchical uses more of B than without the crash (0.98 against 0.96).
- Epochs protect who may spend, not the total: without them a falsely suspected sub-agent keeps spending its replacement's money.
- TLC found two missing rules: stop sending money to a revoked ledger, and pass on anything that still reaches it.

### 04 Reservation estimation error
- At study 01's output cap, holding the worst case costs at most 0.2 points of utilization against any smaller hold.
- Holding nothing, the rule of a deployed harness (Agensh), overspent by about 3% of B in every run, and more in dollars as calls and teams grow.
- The overspend is at most the shortfall of the calls in flight (P8), confirmed by TLC, the simulator and DynamoDB.
- A median hold overspent in 29 of 30 runs, because long calls are the under-held ones and stay in flight longest.
- A generous output cap makes the worst case expensive: at 128k tokens it halves the central counter's utilization. A 95th-percentile hold restores it.
- A local budget can break while the team's holds: static quotas overdrew half their ledgers and never passed B.

### 05 Uncertain outcome
- Freeing the hold of a call that timed out overspent the bill by $0.25 (2.4% of B) in every run, and the ledger never saw it.
- Charging the worst case kept the bound and used only 94.9% of B; at 20% uncertain calls, 81%.
- Waiting for the provider's usage record kept the bound, used 99.8%, and held $0.23 at the peak.
- Waiting is only as safe as the records: a deadline shorter than their delay, or lost records, turn it back into freeing the hold.
- Freeing and charging later is safe only with quick records: with 300 s records it overspent in 28 of 30 runs. Its overspend is bounded by the records still outstanding, not by the calls in flight (TLC).
- Retries paid about $0.26 per run twice under every policy.

## What was refuted

Each study fixed its expectations before running. The ones that turned out wrong, and why, are what most changed the conclusions:

- **01:** Hierarchical cannot be tuned to within 1 point of the central counter; its loss is structural.
- **02:** A partition that ends before the budget runs out adds no overshoot to optimistic; the damage is at exhaustion.
- **03:** Reclaim made hierarchical better than with no crash, because the money moved to busy sub-agents.
- **04:** The median hold overspends in almost every run, not half; smaller holds gain local strategies almost nothing.
- **05:** The worst case's waste falls fast as more timed-out calls had run; a longer timeout makes waiting hold less, not more.

## Open questions

- **Duplicates:** is a request that arrives twice admitted and charged once, across retries, lost replies and concurrent copies? (study 06)
- **Non-cooperative agents:** can a gateway that holds the provider credentials enforce the limit on an agent that bypasses its plugin? (study 07; `09-threat-model.md`)
- **Topology:** what do deeper trees, sibling transfers and agents that start and stop cost? (studies 08, 09)
- **Time:** does a limit that renews per period hold for calls that span a renewal? (study 10)
- **Combined failures:** each study varies one failure. Pairs such as a partition with a duplicate, or a crash with a delayed usage record, are not yet checked.
- **Real providers:** the record delays, billing rules and lost-record rates of real providers were modelled, not measured.
