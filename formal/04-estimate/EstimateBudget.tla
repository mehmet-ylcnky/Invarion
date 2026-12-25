--------------------------- MODULE EstimateBudget ---------------------------
(* Spec 04, task A2: one ledger that holds less than a call's true worst  *)
(* case. A call of true worst case w (1..MaxW) is admitted with a hold    *)
(* Hold(w) = max(w - D, 0) and settles at any actual cost a in 0..w, so   *)
(* a settlement may exceed the hold and take avail below zero.            *)
(*   D = 0      : study 01's rule (hold w)                                *)
(*   0 < D      : a fixed deficit (an underestimated input bound or price)*)
(*   D >= MaxW  : "none" (Agensh): hold 0, admit while avail > 0          *)
(* A call held 0 is admitted only while avail > 0 (requirement R2.4).     *)
EXTENDS Naturals, Integers, FiniteSets

CONSTANTS
    B,          \* the budget
    MaxW,       \* largest true worst case of one call
    D,          \* deficit of the hold against the true worst case
    MaxOpen,    \* calls in flight at once (workers)
    MaxCalls,   \* calls in a behaviour (bounds the state space)
    Bound       \* overshoot checked by OvershootAtMost

ASSUME /\ B \in Nat /\ MaxW \in (Nat \ {0}) /\ D \in Nat
       /\ MaxOpen \in (Nat \ {0}) /\ MaxCalls \in Nat /\ Bound \in Nat

VARIABLES
    avail,   \* the ledger's available balance; may be negative
    spent,   \* total charged
    open,    \* calls in flight: [id, w]
    ncalls   \* calls admitted so far; also the next id

vars == <<avail, spent, open, ncalls>>

Hold(w) == IF w > D THEN w - D ELSE 0

RECURSIVE SumHold(_)
SumHold(S) == IF S = {} THEN 0 ELSE LET x == CHOOSE y \in S : TRUE IN Hold(x.w) + SumHold(S \ {x})

Init ==
    /\ avail = B
    /\ spent = 0
    /\ open = {}
    /\ ncalls = 0

\* Admit a call of true worst case w.
Admit(w) ==
    /\ ncalls < MaxCalls
    /\ Cardinality(open) < MaxOpen
    /\ IF Hold(w) > 0 THEN avail >= Hold(w) ELSE avail > 0
    /\ avail' = avail - Hold(w)
    /\ open' = open \cup {[id |-> ncalls, w |-> w]}
    /\ ncalls' = ncalls + 1
    /\ UNCHANGED spent

\* The call x ends at actual cost a.
Settle(x, a) ==
    /\ open' = open \ {x}
    /\ spent' = spent + a
    /\ avail' = avail + Hold(x.w) - a
    /\ UNCHANGED ncalls

Next ==
    \/ \E w \in 1..MaxW : Admit(w)
    \/ \E x \in open : \E a \in 0..x.w : Settle(x, a)

Spec == Init /\ [][Next]_vars

-----------------------------------------------------------------------------
TypeOK ==
    /\ avail \in Int
    /\ spent \in 0..(MaxCalls * MaxW)
    /\ ncalls \in 0..MaxCalls
    /\ Cardinality(open) <= MaxOpen

\* Money is neither lost nor created, whatever the holds.
Conservation == avail + SumHold(open) + spent = B

GlobalBudgetSafety == spent <= B

\* Design section 1: the overspend is at most the shortfall in flight, at most MaxOpen * D
\* for a fixed deficit.
OvershootAtMost == spent <= B + Bound
=============================================================================
