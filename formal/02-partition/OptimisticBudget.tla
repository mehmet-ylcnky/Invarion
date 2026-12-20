-------------------------- MODULE OptimisticBudget --------------------------
(***************************************************************************)
(* Spec 02, R7.2-R7.3. Optimistic accounting with a sync channel that can  *)
(* be cut.                                                                 *)
(*                                                                         *)
(* - Each sub-agent i has its own ledger: spent[i] and open worst-case     *)
(*   reservations res[i]; Committed(i) = spent + reserved.                 *)
(* - known[i] is i's view of the others' committed total. It is exact at   *)
(*   i's last Sync and stale afterwards: the others' later admissions are  *)
(*   unseen until i syncs again.                                           *)
(* - Admit(i, w) needs Committed(i) + known[i] + w <= B, as in spec 01     *)
(*   R3.4.                                                                 *)
(* - Time is not modelled. sinceSync[i] < S stands in for the sync period: *)
(*   while the channel is up, i admits at most S calls between two syncs.  *)
(* - Cut (once, if CutAllowed) disables Sync for the rest of the behaviour.*)
(*   Time goes on but no sync happens, so the S limit no longer applies    *)
(*   and sinceSync is frozen at 0 (it would no longer mean anything).      *)
(*   k0 records the sum of the views at the cut, for CutBound (task A3).   *)
(*                                                                         *)
(* Not modelled: the root as a separate node (Sync reads the others'       *)
(* committed directly, the freshest a real root could report), message     *)
(* delay within a sync, crashes.                                           *)
(***************************************************************************)
EXTENDS Integers, FiniteSets

CONSTANTS
    Subs,         \* sub-agents, each with its own ledger
    B,            \* global budget
    MaxW,         \* largest worst case of one call
    MaxRes,       \* reservations per sub-agent over a behaviour (state bound)
    S,            \* admissions per sync interval while the channel is up
    CutAllowed,   \* TRUE: the sync channel may be cut once
    Bound         \* overshoot of the committed total checked by OvershootAtMost

ASSUME /\ IsFiniteSet(Subs) /\ Subs # {}
       /\ B \in Nat /\ MaxW \in (Nat \ {0}) /\ MaxRes \in Nat
       /\ S \in (Nat \ {0}) /\ CutAllowed \in BOOLEAN /\ Bound \in Nat

VARIABLES
    spent,       \* [Subs -> Nat]  actual spend
    res,         \* [Subs -> SUBSET Reservation]  open reservations
    nres,        \* [Subs -> Nat]  reservations made so far (also the next id)
    known,       \* [Subs -> Nat]  view of the others' committed total
    sinceSync,   \* [Subs -> Nat]  admissions since the last sync
    cut,         \* BOOLEAN        the sync channel is cut
    k0           \* Nat            sum of the views (known) when the cut happened

vars == <<spent, res, nres, known, sinceSync, cut, k0>>

Reservation == [id : 0..MaxRes, w : 1..MaxW]

RECURSIVE SumFun(_, _)
SumFun(f, X) ==
    IF X = {} THEN 0
    ELSE LET x == CHOOSE y \in X : TRUE IN f[x] + SumFun(f, X \ {x})

RECURSIVE SumRes(_)
SumRes(X) ==
    IF X = {} THEN 0
    ELSE LET x == CHOOSE y \in X : TRUE IN x.w + SumRes(X \ {x})

Committed(i) == spent[i] + SumRes(res[i])
CommittedFun == [i \in Subs |-> Committed(i)]
Total        == SumFun(CommittedFun, Subs)
Others(i)    == Total - Committed(i)

-----------------------------------------------------------------------------
Init ==
    /\ spent     = [i \in Subs |-> 0]
    /\ res       = [i \in Subs |-> {}]
    /\ nres      = [i \in Subs |-> 0]
    /\ known     = [i \in Subs |-> 0]
    /\ sinceSync = [i \in Subs |-> 0]
    /\ cut = FALSE
    /\ k0  = 0

Admit(i, w) ==
    /\ nres[i] < MaxRes
    /\ cut \/ sinceSync[i] < S
    /\ Committed(i) + known[i] + w <= B
    /\ res'       = [res EXCEPT ![i] = @ \cup {[id |-> nres[i], w |-> w]}]
    /\ nres'      = [nres EXCEPT ![i] = @ + 1]
    /\ sinceSync' = IF cut THEN sinceSync ELSE [sinceSync EXCEPT ![i] = @ + 1]
    /\ UNCHANGED <<spent, known, cut, k0>>

\* The call of reservation x finishes at actual cost a (0 <= a <= x.w).
Settle(i, x, a) ==
    /\ res'   = [res EXCEPT ![i] = @ \ {x}]
    /\ spent' = [spent EXCEPT ![i] = @ + a]
    /\ UNCHANGED <<nres, known, sinceSync, cut, k0>>

\* i learns the others' current committed total (spec 01 R3.4: report, root sums, reply).
Sync(i) ==
    /\ ~cut
    /\ known'     = [known EXCEPT ![i] = Others(i)]
    /\ sinceSync' = [sinceSync EXCEPT ![i] = 0]
    /\ UNCHANGED <<spent, res, nres, cut, k0>>

Cut ==
    /\ CutAllowed /\ ~cut
    /\ cut' = TRUE
    /\ k0'  = SumFun(known, Subs)
    /\ sinceSync' = [i \in Subs |-> 0]
    /\ UNCHANGED <<spent, res, nres, known>>

Next ==
    \/ \E i \in Subs, w \in 1..MaxW : Admit(i, w)
    \/ \E i \in Subs : \E x \in res[i] : \E a \in 0..x.w : Settle(i, x, a)
    \/ \E i \in Subs : Sync(i)
    \/ Cut

Spec == Init /\ [][Next]_vars

-----------------------------------------------------------------------------
TypeOK ==
    /\ spent     \in [Subs -> 0..(MaxRes * MaxW)]
    /\ nres      \in [Subs -> 0..MaxRes]
    /\ \A i \in Subs : res[i] \subseteq Reservation
    /\ known     \in [Subs -> Nat]
    /\ sinceSync \in [Subs -> 0..MaxRes]
    /\ cut \in BOOLEAN
    /\ k0 \in Nat

\* The hard bound, which Optimistic does not promise (expected to fail, even without a cut).
GlobalBudgetSafety == SumFun(spent, Subs) <= B

\* The committed total (spend plus open worst cases) exceeds B by at most Bound.
\* Committed bounds spend: every open reservation settles at a <= w.
OvershootAtMost == Total <= B + Bound

\* Design section 1, corrected in task A3. After a cut each side admits on its frozen view, so
\* what bounds the extra overshoot is the budget the sides believe is free at the cut, B - k0,
\* where k0 is the sum of their views; not B minus the true committed total (the first version
\* of this invariant used that and TLC rejected it). Bound covers an overshoot already present
\* at the cut. Before a cut, CutBound is OvershootAtMost.
FreeSeen == IF B > k0 THEN B - k0 ELSE 0
CutBound == Total <= B + Bound + (IF cut THEN FreeSeen ELSE 0)
=============================================================================
