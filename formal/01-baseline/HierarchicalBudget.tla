------------------------- MODULE HierarchicalBudget -------------------------
(***************************************************************************)
(* Spec 01, R7. A delegation tree of budget ledgers.                       *)
(*                                                                         *)
(* - A node reserves a call's worst case w before the call and settles at  *)
(*   an actual cost a in 0..w afterwards.                                  *)
(* - A parent delegates budget to a child and a child returns budget, over *)
(*   monotone counters: given[c] is written only by the parent, returned[c]*)
(*   only by the child. Each receiver holds a view (seenGiven,             *)
(*   seenReturned) that only jumps forward to some value <= the true       *)
(*   counter. Delayed and reordered messages are views that lag; a         *)
(*   duplicate or stale message is merged with max and changes nothing.    *)
(* - avail is stored, as a real ledger stores it, so Conservation checks   *)
(*   the bookkeeping of every action instead of being true by definition.  *)
(* - ReserveEstimate = TRUE is the negative control: a node reserves w - 1 *)
(*   but the call may still cost up to w.                                  *)
(*                                                                         *)
(* Not modelled (later specs): crashes, revocation, epochs, request ids.   *)
(***************************************************************************)
EXTENDS Integers, FiniteSets

CONSTANTS
    Nodes,            \* all agents
    Root,             \* the orchestrator; owns the budget B
    Parent,           \* function NonRoot -> Nodes
    B,                \* global budget
    MaxW,             \* largest worst case of one call
    MaxRes,           \* reservations per node over a behaviour (state bound)
    MaxCounter,       \* bound on each monotone transfer counter (state bound)
    ReserveEstimate   \* TRUE: reserve w - 1 instead of w (negative control)

NonRoot == Nodes \ {Root}
Children(p) == {c \in NonRoot : Parent[c] = p}

ASSUME /\ Root \in Nodes
       /\ Parent \in [NonRoot -> Nodes]
       /\ B \in Nat
       /\ MaxW \in (Nat \ {0})
       /\ MaxRes \in Nat
       /\ MaxCounter \in Nat
       /\ ReserveEstimate \in BOOLEAN

VARIABLES
    avail,          \* [Nodes -> Int]  money a node may still reserve or delegate
    spent,          \* [Nodes -> Nat]  own actual spend x_n
    res,            \* [Nodes -> SUBSET Reservation]  open reservations
    nres,           \* [Nodes -> Nat]  reservations made so far (also the next id)
    given,          \* [NonRoot -> Nat] total ever delegated to c (parent writes)
    seenGiven,      \* [NonRoot -> Nat] c's view of given[c]
    returned,       \* [NonRoot -> Nat] total ever returned by c (child writes)
    seenReturned    \* [NonRoot -> Nat] parent's view of returned[c]

vars == <<avail, spent, res, nres, given, seenGiven, returned, seenReturned>>

\* Amount actually reserved for a call whose true worst case is w.
Amount(w) == IF ReserveEstimate THEN w - 1 ELSE w

\* r = amount reserved, w = true worst case of the call.
Reservation == [id : 0..MaxRes, w : 1..MaxW, r : 0..MaxW]

RECURSIVE SumFun(_, _)
SumFun(f, S) ==
    IF S = {} THEN 0
    ELSE LET x == CHOOSE y \in S : TRUE IN f[x] + SumFun(f, S \ {x})

RECURSIVE SumRes(_)
SumRes(S) ==
    IF S = {} THEN 0
    ELSE LET x == CHOOSE y \in S : TRUE IN x.r + SumRes(S \ {x})

Reserved(n)  == SumRes(res[n])
Held(c)      == given[c] - returned[c]           \* true net budget of child c
Delegated(p) == SumFun([c \in Children(p) |-> Held(c)], Children(p))
Budget(n)    == IF n = Root THEN B ELSE Held(n)  \* b_n

-----------------------------------------------------------------------------
Init ==
    /\ avail        = [n \in Nodes |-> IF n = Root THEN B ELSE 0]
    /\ spent        = [n \in Nodes |-> 0]
    /\ res          = [n \in Nodes |-> {}]
    /\ nres         = [n \in Nodes |-> 0]
    /\ given        = [c \in NonRoot |-> 0]
    /\ seenGiven    = [c \in NonRoot |-> 0]
    /\ returned     = [c \in NonRoot |-> 0]
    /\ seenReturned = [c \in NonRoot |-> 0]

\* Admit a call with worst case w at node n.
Reserve(n, w) ==
    /\ nres[n] < MaxRes
    /\ avail[n] >= Amount(w)
    /\ avail' = [avail EXCEPT ![n] = @ - Amount(w)]
    /\ res'   = [res EXCEPT ![n] = @ \cup {[id |-> nres[n], w |-> w, r |-> Amount(w)]}]
    /\ nres'  = [nres EXCEPT ![n] = @ + 1]
    /\ UNCHANGED <<spent, given, seenGiven, returned, seenReturned>>

\* The call of reservation x finishes at actual cost a (0 <= a <= x.w).
Settle(n, x, a) ==
    /\ res'   = [res EXCEPT ![n] = @ \ {x}]
    /\ spent' = [spent EXCEPT ![n] = @ + a]
    /\ avail' = [avail EXCEPT ![n] = @ + x.r - a]
    /\ UNCHANGED <<nres, given, seenGiven, returned, seenReturned>>

\* Parent of c delegates k to c.
Delegate(c, k) ==
    /\ avail[Parent[c]] >= k
    /\ given[c] + k <= MaxCounter
    /\ avail' = [avail EXCEPT ![Parent[c]] = @ - k]
    /\ given' = [given EXCEPT ![c] = @ + k]
    /\ UNCHANGED <<spent, res, nres, seenGiven, returned, seenReturned>>

\* Child c returns k to its parent.
Return(c, k) ==
    /\ avail[c] >= k
    /\ returned[c] + k <= MaxCounter
    /\ avail'    = [avail EXCEPT ![c] = @ - k]
    /\ returned' = [returned EXCEPT ![c] = @ + k]
    /\ UNCHANGED <<spent, res, nres, given, seenGiven, seenReturned>>

\* c learns a newer value v of given[c].
SyncDown(c, v) ==
    /\ avail'     = [avail EXCEPT ![c] = @ + (v - seenGiven[c])]
    /\ seenGiven' = [seenGiven EXCEPT ![c] = v]
    /\ UNCHANGED <<spent, res, nres, given, returned, seenReturned>>

\* The parent of c learns a newer value v of returned[c].
SyncUp(c, v) ==
    /\ avail'        = [avail EXCEPT ![Parent[c]] = @ + (v - seenReturned[c])]
    /\ seenReturned' = [seenReturned EXCEPT ![c] = v]
    /\ UNCHANGED <<spent, res, nres, given, seenGiven, returned>>

Next ==
    \/ \E n \in Nodes, w \in 1..MaxW : Reserve(n, w)
    \/ \E n \in Nodes : \E x \in res[n] : \E a \in 0..x.w : Settle(n, x, a)
    \/ \E c \in NonRoot, k \in 1..B : (Delegate(c, k) \/ Return(c, k))
    \/ \E c \in NonRoot : \E v \in (seenGiven[c] + 1)..given[c] : SyncDown(c, v)
    \/ \E c \in NonRoot : \E v \in (seenReturned[c] + 1)..returned[c] : SyncUp(c, v)

Spec == Init /\ [][Next]_vars

-----------------------------------------------------------------------------
TypeOK ==
    /\ avail        \in [Nodes -> Int]
    /\ spent        \in [Nodes -> Nat]
    /\ nres         \in [Nodes -> 0..MaxRes]
    /\ \A n \in Nodes : res[n] \subseteq Reservation
    /\ given        \in [NonRoot -> 0..MaxCounter]
    /\ seenGiven    \in [NonRoot -> 0..MaxCounter]
    /\ returned     \in [NonRoot -> 0..MaxCounter]
    /\ seenReturned \in [NonRoot -> 0..MaxCounter]

\* A view never runs ahead of the counter it observes.
ViewsConservative ==
    \A c \in NonRoot : seenGiven[c] <= given[c] /\ seenReturned[c] <= returned[c]

AvailNonNegative == \A n \in Nodes : avail[n] >= 0

\* x_p + R_p + sum of b_c over children <= b_p, at every node.
HierarchySafety ==
    \A p \in Nodes : spent[p] + Reserved(p) + Delegated(p) <= Budget(p)

CommittedSafety ==
    SumFun(spent, Nodes) + SumFun([n \in Nodes |-> Reserved(n)], Nodes) <= B

GlobalBudgetSafety == SumFun(spent, Nodes) <= B

\* Money is only moved, never created or lost; in-flight transfers included.
Conservation ==
    SumFun(avail, Nodes)
      + SumFun([n \in Nodes |-> Reserved(n)], Nodes)
      + SumFun(spent, Nodes)
      + SumFun([c \in NonRoot |-> given[c] - seenGiven[c]], NonRoot)
      + SumFun([c \in NonRoot |-> returned[c] - seenReturned[c]], NonRoot)
    = B
=============================================================================
