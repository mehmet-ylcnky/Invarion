-------------------------- MODULE UncertainOutcome --------------------------
(* Spec 05, task A2: one ledger that holds each call's worst case w, and  *)
(* calls whose outcome the worker may never learn. The provider bills a    *)
(* call that ran (b in 1..w) or nothing (b = 0); it sends a usage record   *)
(* for a call that ran, which may be delayed, and, if Missing, lost.        *)
(* At the timeout the ledger applies Policy:                                *)
(*   "Release"        free the hold; never charge                           *)
(*   "Worst"          charge the hold                                       *)
(*   "Reconcile"      keep the hold until the record (settle at b) or the   *)
(*                    deadline (release; a later record is charged then)    *)
(*   "ReleaseCorrect" free the hold; charge b when the record arrives       *)
(* With EarlyDeadline = FALSE the deadline fires only once no record of the *)
(* call is still on its way: the deadline is longer than the record delay.  *)
EXTENDS Naturals, Integers, FiniteSets

CONSTANTS B, MaxW, MaxOpen, MaxCalls, Policy, Missing, EarlyDeadline, Bound

ASSUME /\ B \in Nat /\ MaxW \in (Nat \ {0}) /\ MaxOpen \in (Nat \ {0}) /\ MaxCalls \in Nat
       /\ Policy \in {"Release", "Worst", "Reconcile", "ReleaseCorrect"}
       /\ Missing \in BOOLEAN /\ EarlyDeadline \in BOOLEAN /\ Bound \in Nat

VARIABLES
    avail,    \* the ledger's available balance (may go below zero with late charges)
    spent,    \* the ledger's charged total
    billed,   \* the provider's bill
    calls,    \* every admitted call: [id, w, b, st]; st: "run", "unk", "rel", "done"
    net,      \* usage records on their way to the ledger: [id, b]
    ncalls    \* calls admitted so far; also the next id

vars == <<avail, spent, billed, calls, net, ncalls>>

Ids == 0..(MaxCalls - 1)

RECURSIVE SumW(_)
SumW(S) == IF S = {} THEN 0 ELSE LET x == CHOOSE y \in S : TRUE IN x.w + SumW(S \ {x})

Held == {x \in calls : x.st \in {"run", "unk"}}
Reserved == SumW(Held)
Running == {x \in calls : x.st = "run"}

\* Replace call x by the same call with state st (and its bill b).
Set(x, b, st) == (calls \ {x}) \cup {[x EXCEPT !.b = b, !.st = st]}

Init ==
    /\ avail = B /\ spent = 0 /\ billed = 0
    /\ calls = {} /\ net = {} /\ ncalls = 0

\* Admit a call of worst case w, holding w (study 01's rule).
Admit(w) ==
    /\ ncalls < MaxCalls
    /\ Cardinality(Running) < MaxOpen
    /\ avail >= w
    /\ avail' = avail - w
    /\ calls' = calls \cup {[id |-> ncalls, w |-> w, b |-> 0, st |-> "run"]}
    /\ ncalls' = ncalls + 1
    /\ UNCHANGED <<spent, billed, net>>

\* The call ends and its worker learns the cost a.
Known(x, a) ==
    /\ x.st = "run"
    /\ spent' = spent + a
    /\ billed' = billed + a
    /\ avail' = avail + x.w - a
    /\ calls' = Set(x, a, "done")
    /\ UNCHANGED <<net, ncalls>>

\* The worker sees a timeout. The provider billed b (0: the call never ran) and, for a call
\* that ran, sends a record unless it is lost. The ledger applies the policy.
Unknown(x, b, lost) ==
    /\ x.st = "run"
    /\ lost => (Missing /\ b > 0)
    /\ billed' = billed + b
    /\ net' = IF b > 0 /\ ~lost THEN net \cup {[id |-> x.id, b |-> b]} ELSE net
    /\ CASE Policy = "Release" ->
              avail' = avail + x.w /\ spent' = spent /\ calls' = Set(x, b, "done")
         [] Policy = "Worst" ->
              avail' = avail /\ spent' = spent + x.w /\ calls' = Set(x, b, "done")
         [] Policy = "Reconcile" ->
              avail' = avail /\ spent' = spent /\ calls' = Set(x, b, "unk")
         [] Policy = "ReleaseCorrect" ->
              avail' = avail + x.w /\ spent' = spent /\ calls' = Set(x, b, "rel")
    /\ UNCHANGED ncalls

\* A record reaches the ledger. A held call is settled at its bill; a released one is charged
\* it; any other is left alone, so a call is resolved once.
Deliver(r) ==
    /\ net' = net \ {r}
    /\ LET x == CHOOSE y \in calls : y.id = r.id IN
         CASE x.st = "unk" ->
                spent' = spent + r.b /\ avail' = avail + x.w - r.b /\ calls' = Set(x, x.b, "done")
           [] x.st = "rel" ->
                spent' = spent + r.b /\ avail' = avail - r.b /\ calls' = Set(x, x.b, "done")
           [] OTHER -> UNCHANGED <<spent, avail, calls>>
    /\ UNCHANGED <<billed, ncalls>>

\* Reconcile's deadline: no record came, so the hold is released. A later record is charged.
Deadline(x) ==
    /\ x.st = "unk"
    /\ EarlyDeadline \/ ~\E r \in net : r.id = x.id
    /\ avail' = avail + x.w
    /\ calls' = Set(x, x.b, IF \E r \in net : r.id = x.id THEN "rel" ELSE "done")
    /\ UNCHANGED <<spent, billed, net, ncalls>>

Next ==
    \/ \E w \in 1..MaxW : Admit(w)
    \/ \E x \in calls : \E a \in 0..x.w : Known(x, a)
    \/ \E x \in calls : \E b \in 0..x.w : \E lost \in BOOLEAN : Unknown(x, b, lost)
    \/ \E r \in net : Deliver(r)
    \/ \E x \in calls : Deadline(x)

Spec == Init /\ [][Next]_vars

\* Liveness (task A4): calls end, records are delivered, deadlines fire.
LiveSpec ==
    /\ Spec
    /\ WF_vars(\E x \in calls : \E a \in 0..x.w : Known(x, a) \/ \E b \in 0..x.w : Unknown(x, b, FALSE))
    /\ WF_vars(\E r \in net : Deliver(r))
    /\ WF_vars(\E x \in calls : Deadline(x))

-----------------------------------------------------------------------------
TypeOK ==
    /\ avail \in Int /\ spent \in Nat /\ billed \in Nat /\ ncalls \in 0..MaxCalls
    /\ \A x \in calls : x.id \in Ids /\ x.w \in 1..MaxW /\ x.b \in 0..MaxW /\ x.st \in {"run", "unk", "rel", "done"}

\* Money is neither lost nor created in the ledger.
Conservation == avail + Reserved + spent = B

\* The bound that matters: the provider's bill.
BillSafety == billed <= B

OvershootAtMost == billed <= B + Bound

\* Every admitted call is eventually resolved.
Resolved == \A i \in Ids : (\E x \in calls : x.id = i) ~> (\E x \in calls : x.id = i /\ x.st = "done")
=============================================================================
