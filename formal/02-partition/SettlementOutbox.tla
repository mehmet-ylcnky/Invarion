-------------------------- MODULE SettlementOutbox --------------------------
(***************************************************************************)
(* Spec 02, R7.4. The settlement path of a strategy that admits and        *)
(* settles at the root (Central), across a link that goes down once and    *)
(* heals once.                                                             *)
(*                                                                         *)
(* One root ledger and one sender (a cut-off sub-agent's worker side).     *)
(* For each reservation id the sender:                                     *)
(*   - sends an admission request with the call's worst case w;            *)
(*   - waits for the reply; on its timeout it gives up for good, ignores   *)
(*     a late reply and queues release(id) in its outbox;                  *)
(*   - otherwise runs the call and queues settle(id, a), 0 <= a <= w.      *)
(* Outbox messages are re-sent until acknowledged. The root applies a      *)
(* settle or release only if the id is open, and acknowledges it either    *)
(* way, so re-sent and duplicated messages change nothing.                 *)
(*                                                                         *)
(* Messages are lost only while the link is down (requirements R2.1);      *)
(* otherwise they are delivered in any order, possibly long after they     *)
(* were sent. A release for an id the root has not reserved leaves a       *)
(* tombstone, so a request that arrives after it is denied (Tombstone =    *)
(* TRUE). Tombstone = FALSE is the negative control for liveness: a        *)
(* request delivered after its release then holds w at the root forever.  *)
(***************************************************************************)
EXTENDS Integers, FiniteSets

CONSTANTS
    Ids,         \* reservation ids the sender uses (one request each)
    B,           \* budget of the root ledger
    MaxW,        \* largest worst case of one call
    Tombstone    \* TRUE: a release for an unknown id is remembered

ASSUME /\ IsFiniteSet(Ids) /\ B \in Nat /\ MaxW \in (Nat \ {0}) /\ Tombstone \in BOOLEAN

SenderStates == {"idle", "waiting", "running", "finished", "gaveup", "denied"}
Msg   == [kind : {"settle", "release"}, id : Ids, a : 0..MaxW]
Req   == [id : Ids, w : 1..MaxW]
Reply == [id : Ids, ok : BOOLEAN]

VARIABLES
    link,      \* "up" -> "down" -> "healed", each step at most once
    sender,    \* [Ids -> SenderStates]
    wOf,       \* [Ids -> 0..MaxW]  worst case of the id's call (0 before the request)
    reqNet,    \* SUBSET Req    requests on their way to the root
    repNet,    \* SUBSET Reply  replies on their way to the sender
    outbox,    \* SUBSET Msg    settles and releases not yet acknowledged
    net,       \* SUBSET Msg    outbox messages on their way to the root
    ackNet,    \* SUBSET Ids    acknowledgements on their way to the sender
    avail,     \* Int  the root's available balance
    spent,     \* Nat  the root's actual spend
    open,      \* SUBSET Req  reservations the root holds
    tombs,     \* SUBSET Ids  ids released before the root reserved them
    applied,   \* [Ids -> Nat]  settles and releases that changed the root's state
    outcome    \* [Ids -> {"none", "settled", "released"}]

vars == <<link, sender, wOf, reqNet, repNet, outbox, net, ackNet, avail, spent, open, tombs, applied, outcome>>

Up == link # "down"

RECURSIVE SumW(_)
SumW(X) == IF X = {} THEN 0 ELSE LET x == CHOOSE y \in X : TRUE IN x.w + SumW(X \ {x})

OpenIds == {r.id : r \in open}
WOpen(id) == (CHOOSE r \in open : r.id = id).w

-----------------------------------------------------------------------------
Init ==
    /\ link = "up"
    /\ sender = [i \in Ids |-> "idle"]
    /\ wOf = [i \in Ids |-> 0]
    /\ reqNet = {} /\ repNet = {} /\ outbox = {} /\ net = {} /\ ackNet = {}
    /\ avail = B /\ spent = 0 /\ open = {} /\ tombs = {}
    /\ applied = [i \in Ids |-> 0]
    /\ outcome = [i \in Ids |-> "none"]

\* ---- sender
Request(id, w) ==
    /\ sender[id] = "idle"
    /\ sender' = [sender EXCEPT ![id] = "waiting"]
    /\ wOf' = [wOf EXCEPT ![id] = w]
    /\ reqNet' = reqNet \cup {[id |-> id, w |-> w]}
    /\ UNCHANGED <<link, repNet, outbox, net, ackNet, avail, spent, open, tombs, applied, outcome>>

\* The timer may fire while the reply is still on its way; the sender gives up for good.
Timeout(id) ==
    /\ sender[id] = "waiting"
    /\ sender' = [sender EXCEPT ![id] = "gaveup"]
    /\ outbox' = outbox \cup {[kind |-> "release", id |-> id, a |-> 0]}
    /\ UNCHANGED <<link, wOf, reqNet, repNet, net, ackNet, avail, spent, open, tombs, applied, outcome>>

DeliverReply(r) ==
    /\ Up /\ r \in repNet
    /\ repNet' = repNet \ {r}
    /\ sender' = IF sender[r.id] = "waiting"
                   THEN [sender EXCEPT ![r.id] = IF r.ok THEN "running" ELSE "denied"]
                   ELSE sender     \* a late reply after the timeout is ignored
    /\ UNCHANGED <<link, wOf, reqNet, outbox, net, ackNet, avail, spent, open, tombs, applied, outcome>>

CallEnd(id, a) ==
    /\ sender[id] = "running"
    /\ a <= wOf[id]
    /\ sender' = [sender EXCEPT ![id] = "finished"]
    /\ outbox' = outbox \cup {[kind |-> "settle", id |-> id, a |-> a]}
    /\ UNCHANGED <<link, wOf, reqNet, repNet, net, ackNet, avail, spent, open, tombs, applied, outcome>>

\* Re-send an unacknowledged outbox message (a copy; the outbox keeps it until the ack).
Send(m) ==
    /\ Up /\ m \in outbox
    /\ net' = net \cup {m}
    /\ UNCHANGED <<link, sender, wOf, reqNet, repNet, outbox, ackNet, avail, spent, open, tombs, applied, outcome>>

DeliverAck(id) ==
    /\ Up /\ id \in ackNet
    /\ ackNet' = ackNet \ {id}
    /\ outbox' = {m \in outbox : m.id # id}
    /\ UNCHANGED <<link, sender, wOf, reqNet, repNet, net, avail, spent, open, tombs, applied, outcome>>

\* ---- root
DeliverRequest(q) ==
    /\ Up /\ q \in reqNet
    /\ reqNet' = reqNet \ {q}
    /\ IF avail >= q.w /\ q.id \notin tombs
         THEN /\ avail' = avail - q.w
              /\ open' = open \cup {q}
              /\ repNet' = repNet \cup {[id |-> q.id, ok |-> TRUE]}
         ELSE /\ repNet' = repNet \cup {[id |-> q.id, ok |-> FALSE]}
              /\ UNCHANGED <<avail, open>>
    /\ UNCHANGED <<link, sender, wOf, outbox, net, ackNet, spent, tombs, applied, outcome>>

DeliverMsg(m) ==
    /\ Up /\ m \in net
    /\ net' = net \ {m}
    /\ ackNet' = ackNet \cup {m.id}
    /\ IF m.id \in OpenIds
         THEN LET w == WOpen(m.id) IN
              /\ open' = {r \in open : r.id # m.id}
              /\ applied' = [applied EXCEPT ![m.id] = @ + 1]
              /\ IF m.kind = "settle"
                   THEN /\ spent' = spent + m.a
                        /\ avail' = avail + w - m.a
                        /\ outcome' = [outcome EXCEPT ![m.id] = "settled"]
                   ELSE /\ avail' = avail + w
                        /\ outcome' = [outcome EXCEPT ![m.id] = "released"]
                        /\ UNCHANGED spent
              /\ UNCHANGED tombs
         ELSE \* already applied, or never reserved: no change, except a tombstone for a release
              /\ tombs' = IF Tombstone /\ m.kind = "release" /\ outcome[m.id] = "none"
                            THEN tombs \cup {m.id} ELSE tombs
              /\ UNCHANGED <<open, applied, spent, avail, outcome>>
    /\ UNCHANGED <<link, sender, wOf, reqNet, repNet, outbox>>

\* ---- the link
Cut  == link = "up"   /\ link' = "down"   /\ UNCHANGED <<sender, wOf, reqNet, repNet, outbox, net, ackNet, avail, spent, open, tombs, applied, outcome>>
Heal == link = "down" /\ link' = "healed" /\ UNCHANGED <<sender, wOf, reqNet, repNet, outbox, net, ackNet, avail, spent, open, tombs, applied, outcome>>

\* While the link is down, any message on it may be lost.
Lose ==
    /\ link = "down"
    /\ \/ \E q \in reqNet : reqNet' = reqNet \ {q} /\ UNCHANGED <<repNet, net, ackNet>>
       \/ \E r \in repNet : repNet' = repNet \ {r} /\ UNCHANGED <<reqNet, net, ackNet>>
       \/ \E m \in net    : net'    = net \ {m}    /\ UNCHANGED <<reqNet, repNet, ackNet>>
       \/ \E i \in ackNet : ackNet' = ackNet \ {i} /\ UNCHANGED <<reqNet, repNet, net>>
    /\ UNCHANGED <<link, sender, wOf, outbox, avail, spent, open, tombs, applied, outcome>>

Next ==
    \/ \E id \in Ids, w \in 1..MaxW : Request(id, w)
    \/ \E id \in Ids : Timeout(id)
    \/ \E r \in repNet : DeliverReply(r)
    \/ \E id \in Ids, a \in 0..MaxW : CallEnd(id, a)
    \/ \E m \in outbox : Send(m)
    \/ \E id \in ackNet : DeliverAck(id)
    \/ \E q \in reqNet : DeliverRequest(q)
    \/ \E m \in net : DeliverMsg(m)
    \/ Cut \/ Heal \/ Lose

\* Every parameterized action checks that its message is in flight, because the fairness
\* conditions below name every possible message, not only those in flight.
\* Weak fairness on every step that makes progress, and on the heal. Request, Cut and Lose are
\* not fair: a behaviour may stop requesting, may never be cut, and need not lose messages.
Fairness ==
    /\ WF_vars(Heal)
    /\ \A id \in Ids : WF_vars(Timeout(id)) /\ WF_vars(\E a \in 0..MaxW : CallEnd(id, a))
    /\ \A id \in Ids : WF_vars(DeliverAck(id))
    /\ \A m \in Msg : WF_vars(Send(m)) /\ WF_vars(DeliverMsg(m))
    /\ \A q \in Req : WF_vars(DeliverRequest(q))
    /\ \A r \in Reply : WF_vars(DeliverReply(r))

Spec == Init /\ [][Next]_vars /\ Fairness

-----------------------------------------------------------------------------
TypeOK ==
    /\ link \in {"up", "down", "healed"}
    /\ sender \in [Ids -> SenderStates]
    /\ wOf \in [Ids -> 0..MaxW]
    /\ reqNet \subseteq Req /\ repNet \subseteq Reply
    /\ outbox \subseteq Msg /\ net \subseteq Msg /\ ackNet \subseteq Ids
    /\ avail \in Int /\ spent \in Nat /\ open \subseteq Req /\ tombs \subseteq Ids
    /\ applied \in [Ids -> Nat]
    /\ outcome \in [Ids -> {"none", "settled", "released"}]

AppliedAtMostOnce == \A id \in Ids : applied[id] <= 1

CommittedSafety == spent + SumW(open) <= B
GlobalBudgetSafety == spent <= B
\* No money in flight: the root keeps w reserved until a settle or release is applied.
Conservation == avail + SumW(open) + spent = B

\* A running call's reservation is never released, and only a call that ran is charged.
NeverReleaseARunningCall == \A id \in Ids : outcome[id] = "released" => sender[id] \notin {"running", "finished"}
ChargedOnlyIfItRan == \A id \in Ids : outcome[id] = "settled" => sender[id] = "finished"

\* Liveness: eventually nothing is held or pending, for good.
Drained ==
    /\ open = {} /\ outbox = {} /\ net = {} /\ reqNet = {}
    /\ \A id \in Ids : sender[id] \notin {"waiting", "running"}
Liveness == <>[]Drained
=============================================================================
