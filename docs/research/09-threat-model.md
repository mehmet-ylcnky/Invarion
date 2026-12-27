# Threat model

What the budget must withstand, what it trusts, and which study covers each threat. Written before study 07 so that its requirements and design follow from it. Property IDs are from `08-invariant-catalogue.md`.

## The guarantee

**What the providers bill the team never exceeds B** (P1), for every agent the limit is meant to cover. A study may claim the guarantee only for the trust model it tests, and must say which one.

## Components and trust

| Component | Role | Trusted? |
|---|---|---|
| Ledger (DynamoDB items and their conditional updates) | Holds the budget; admits, settles, releases, revokes | Yes: its writes are atomic and durable. Threat T9 covers a ledger that is wrong |
| Root and its top-up and revocation logic | Delegates budget, detects dead or misbehaving sub-agents | Yes |
| Provider (Bedrock) | Runs and bills calls; produces usage records | Yes for billing, which is the ground truth. No for timeliness: replies and records can be late or lost |
| Gateway (study 07) | Holds the provider credentials and mediates every billable call | Yes, once it exists |
| Budget plugin (Strands hook) | Reserves before and settles after each model call | Only as far as the agent process running it |
| Agent: model, prompts, tools, process | Decides what to do and when to call | Cooperative model: yes, except for faults. Adversarial model: no |
| Network between agents, ledgers and provider | Carries requests, replies, settlements | No: messages can be delayed, lost, duplicated or reordered |

## Two trust models

**Cooperative (studies 01–06).** Every agent runs the plugin and calls the provider only through it, but it can fail: crash, hang, be cut off, retry, or spend fast. The provider credentials are inside the agent's process. The guarantee holds under the five assumptions in `07-research-findings.md`.

**Adversarial (study 07 onwards).** An agent may ignore the plugin, forge or replay ledger requests, or try to reach the provider directly. The guarantee then needs an **enforcement boundary** that the agent cannot cross: a gateway that alone holds the provider credentials and reserves before forwarding each call. The plugin becomes a convenience, not a control.

## Threats

| ID | Threat | Example | Trust model | Control | Status |
|---|---|---|---|---|---|
| T1 | Lost or delayed messages | A settlement never reaches the root | Cooperative | Reservations stay held until settled or released; outbox with tombstones (P10, L1) | Studied: 02 |
| T2 | Partition | Sub-agents cut off from the root | Cooperative | Hard strategies refuse rather than overspend; hierarchical spends only local money | Studied: 02 |
| T3 | Crash, or a live agent falsely suspected | A sub-agent dies holding budget | Cooperative | Heartbeats, revocation, epochs (P12, L2) | Studied: 03 |
| T4 | Wrong cost estimate | Input bound or prices too low | Cooperative | Hold the true worst case, or a high quantile with a measured bound (P8) | Studied: 04 |
| T5 | Unknown outcome | Timeout after the provider billed the call | Cooperative | Hold until the usage record, deadline longer than its delay (P1) | Studied: 05 |
| T6 | Duplicates and retries | The same request sent twice, or retried after a lost reply | Cooperative | Stable request ids; admit and charge once (P13) | Study 06 |
| T7 | Runaway agent | A retry loop, endless spawning, maximum-token calls | Cooperative | Shares limit the damage; top-up rules and spend-rate detection; revocation | Study 07 |
| T8 | Bypass | A hijacked agent calls the provider with its own credentials | Adversarial | Credentials only in the gateway; every billable path through it (P14) | Study 07 |
| T9 | Forged or replayed ledger requests | An agent settles a call at 0, or replays an old admission | Adversarial | Per-agent identity on ledger calls; least-privilege IAM; request ids and epochs | Study 07 (design), not measured |
| T10 | Compromised enforcement | The gateway or the ledger itself is manipulated | Out of scope | Standard infrastructure controls: IAM, audit logs, separate accounts | Not studied |
| T11 | Provider billing differs from usage | Billing adjustments, price changes, late or lost usage records | Cooperative | Reconcile against the provider's records; bound the window (05) | Partly: 05 models record delay and loss |

## What study 07 must show

1. With the gateway, an agent without credentials cannot reach the model (P14), and every call that does is reserved first.
2. The same agent without the gateway is not stopped, as a negative control.
3. A runaway spends at most its share plus the top-ups it is sent, for each strategy, and what the others lose until it is contained.
4. A spend-rate detector's false alarms on normal skewed demand, where the busiest sub-agent already spends about 30 times the quietest.

## Out of scope

- A compromised ledger, gateway or root (T10).
- Attacks on the provider, or a provider that bills wrongly.
- What agents do with their calls: prompt injection is in scope only as a cause of T7 and T8, not as a threat to the content of the answers.
- Denial of service against the ledger itself.

## Open points for spec 07

- **Fail-closed or fail-open.** When the gateway cannot reach the ledger, it must refuse calls (fail closed) to keep P1. The cost of that refusal is a measurement, not a choice.
- **Which paths are billable.** Every endpoint, streaming and non-streaming, and the provider's own retries must pass through the gateway. Study 07 lists them for Bedrock Converse.
- **Agent identity.** The gateway needs to know which agent sends a call, to charge the right ledger. In the emulator this can be a per-agent token; production would use IAM.
