-------------------------- MODULE HierarchicalBudget --------------------------
(***************************************************************************)
(* Spec 01: a dollar budget delegated down a tree of agents, with          *)
(* worst-case reservation of each LLM call.  No failures, no revocation,   *)
(* no request ids (specs 03 and 04 add those).                             *)
(*                                                                         *)
(* Each node's share lives at its ledger.  Transfers use monotone          *)
(* counters, as in the Bounded Counter (Balegas et al. 2015):              *)
(*   given[c]    total the parent has delegated to c   (written by parent) *)
(*   returned[c] total c has handed back to its parent (written by c)      *)
(* The receiver learns these through sync messages that may be delayed,    *)
(* reordered or duplicated.  Because the counters only grow, every such    *)
(* delivery amounts to "the receiver's copy moves up to some value no      *)
(* larger than the true one", which SyncDown and SyncUp model directly.    *)
(*                                                                         *)
(* A call with worst-case cost w holds Hold(w) while it runs and settles   *)
(* at an actual cost a in 0..w.  Hold(w) = w is the protocol; the negative *)
(* control ReserveEstimate = TRUE holds w - 1 instead.                     *)
(***************************************************************************)
EXTENDS Integers

CONSTANTS
    Nodes, Root,
    Parent,           \* [Nodes \ {Root} -> Nodes], a tree
    Budget,           \* B, integer cost units (micro-dollars in the simulation)
    MaxW,             \* largest worst-case cost of one call
    MaxFlow,          \* state-space bound on given/returned counters
    ReserveEstimate   \* negative control: hold w - 1 instead of w

VARIABLES given, seenGiven, returned, seenReturned, open, spent

vars == <<given, seenGiven, returned, seenReturned, open, spent>>

NonRoot == Nodes \ {Root}
Children(n) == {c \in NonRoot : Parent[c] = n}
W == 1..MaxW

RECURSIVE SumF(_, _)
SumF(f, S) == IF S = {} THEN 0
              ELSE LET x == CHOOSE y \in S : TRUE IN f[x] + SumF(f, S \ {x})

Hold(w) == IF ReserveEstimate THEN w - 1 ELSE w

\* open[n][w] = number of running calls at n whose worst case is w
Held(n)    == SumF([w \in W |-> Hold(w) * open[n][w]], W)
Inflow(n)  == (IF n = Root THEN Budget ELSE seenGiven[n]) + SumF(seenReturned, Children(n))
Outflow(n) == (IF n = Root THEN 0 ELSE returned[n]) + SumF(given, Children(n))
\* What n's ledger can still reserve or delegate, from its own view.
Avail(n)   == Inflow(n) - Outflow(n) - Held(n) - spent[n]

Init ==
    /\ given = [c \in NonRoot |-> 0]
    /\ seenGiven = [c \in NonRoot |-> 0]
    /\ returned = [c \in NonRoot |-> 0]
    /\ seenReturned = [c \in NonRoot |-> 0]
    /\ open = [n \in Nodes |-> [w \in W |-> 0]]
    /\ spent = [n \in Nodes |-> 0]

Delegate(p, c, k) ==
    /\ c \in Children(p) /\ Avail(p) >= k
    /\ given' = [given EXCEPT ![c] = @ + k]
    /\ UNCHANGED <<seenGiven, returned, seenReturned, open, spent>>

Return(c, k) ==
    /\ Avail(c) >= k
    /\ returned' = [returned EXCEPT ![c] = @ + k]
    /\ UNCHANGED <<given, seenGiven, seenReturned, open, spent>>

SyncDown(c) ==
    /\ \E v \in (seenGiven[c] + 1)..given[c] : seenGiven' = [seenGiven EXCEPT ![c] = v]
    /\ UNCHANGED <<given, returned, seenReturned, open, spent>>

SyncUp(c) ==
    /\ \E v \in (seenReturned[c] + 1)..returned[c] : seenReturned' = [seenReturned EXCEPT ![c] = v]
    /\ UNCHANGED <<given, seenGiven, returned, open, spent>>

\* Admit a call: hold its worst case before it starts.
Reserve(n, w) ==
    /\ Avail(n) >= Hold(w)
    /\ open' = [open EXCEPT ![n][w] = @ + 1]
    /\ UNCHANGED <<given, seenGiven, returned, seenReturned, spent>>

\* The call returns with actual cost a <= w; the hold is released.
Settle(n, w, a) ==
    /\ open[n][w] > 0 /\ a \in 0..w
    /\ open' = [open EXCEPT ![n][w] = @ - 1]
    /\ spent' = [spent EXCEPT ![n] = @ + a]
    /\ UNCHANGED <<given, seenGiven, returned, seenReturned>>

Next ==
    \/ \E p \in Nodes, c \in NonRoot, k \in 1..MaxW : Delegate(p, c, k)
    \/ \E c \in NonRoot, k \in 1..MaxW : Return(c, k)
    \/ \E c \in NonRoot : SyncDown(c) \/ SyncUp(c)
    \/ \E n \in Nodes, w \in W : Reserve(n, w)
    \/ \E n \in Nodes, w \in W, a \in 0..MaxW : Settle(n, w, a)

Spec == Init /\ [][Next]_vars

\* Keeps the state space finite.  The spend and open-call bounds only bite in
\* the negative control, where a hold of 0 lets both grow without limit.
StateBound ==
    /\ \A c \in NonRoot : given[c] <= MaxFlow /\ returned[c] <= MaxFlow
    /\ SumF(spent, Nodes) <= Budget + MaxW
    /\ SumF([n \in Nodes |-> SumF(open[n], W)], Nodes) <= Budget + 1

-----------------------------------------------------------------------------
InFlight == SumF([c \in NonRoot |-> (given[c] - seenGiven[c]) + (returned[c] - seenReturned[c])], NonRoot)
WorstOpen(n) == SumF([w \in W |-> w * open[n][w]], W)

TypeOK ==
    /\ \A c \in NonRoot : seenGiven[c] <= given[c] /\ seenReturned[c] <= returned[c]
    /\ \A n \in Nodes : spent[n] >= 0 /\ \A w \in W : open[n][w] >= 0

\* x_p + R_p + sum of b_c <= b_p, seen from each node's own ledger
HierarchySafety == \A n \in Nodes : Avail(n) >= 0

\* sum of actual spend + sum of open worst cases <= B
CommittedSafety == SumF(spent, Nodes) + SumF([n \in Nodes |-> WorstOpen(n)], Nodes) <= Budget

\* sum of actual spend <= B
GlobalBudgetSafety == SumF(spent, Nodes) <= Budget

\* nothing is created or lost: available + in flight + held + spent = B
Conservation ==
    SumF([n \in Nodes |-> Avail(n)], Nodes) + InFlight
      + SumF([n \in Nodes |-> Held(n)], Nodes) + SumF(spent, Nodes) = Budget
=============================================================================
