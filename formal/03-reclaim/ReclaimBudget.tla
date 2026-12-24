--------------------------- MODULE ReclaimBudget ---------------------------
(***************************************************************************)
(* Spec 03, R7. Spec 01's delegation tree of budget ledgers, plus crash,   *)
(* revocation and epochs.                                                  *)
(*                                                                         *)
(* Spec 01's model, unchanged in what it already had:                      *)
(* - A node reserves a call's worst case w and settles at a in 0..w.       *)
(* - Delegation and return over monotone counters given / returned, seen   *)
(*   through views that lag (delayed, reordered or lost messages).         *)
(*                                                                         *)
(* New in spec 03:                                                         *)
(* - Every non-root ledger has an epoch. The agent at a node runs in       *)
(*   incarnations; live[n] holds the epochs of the incarnations that still *)
(*   run there. A request carries the epoch of the incarnation that sends  *)
(*   it, and with Epochs = TRUE the ledger admits it only if that epoch is *)
(*   its current one (NoStaleAdmit).                                       *)
(* - Crash(n, e): incarnation e stops for good. Its open reservations stay *)
(*   and are settled later, by the root at the worst case or by a late     *)
(*   settlement; Settle already allows any a in 0..w, which covers both.   *)
(* - Revoke(c): the parent's revocation, applied at c's ledger, possible   *)
(*   at any time, so it covers a real crash and a false suspicion (c still *)
(*   live). In one step it bumps c's epoch and returns c's whole available *)
(*   balance to the parent through returned[c]; the parent learns it      *)
(*   through SyncUp, so until then it is in flight. Open reservations stay.*)
(* - Restart(c): a new incarnation with c's current epoch starts. The      *)
(*   parent may then delegate to c again.                                  *)
(*                                                                         *)
(* Two protocol rules make reclaim complete (found in task A2: without     *)
(* them, money that reaches a revoked ledger after the revocation stays    *)
(* there):                                                                 *)
(* - Orphaned(c): c is revoked and no replacement has started. Money that  *)
(*   reaches an orphaned ledger (a delegation in flight at the revocation, *)
(*   a refund of a late settlement, a grandchild's return) is sent on to   *)
(*   the parent at once, through returned[c].                              *)
(* - The parent delegates to c only while c's current incarnation exists.  *)
(* Replace = FALSE disables Restart (the liveness check, task A4).         *)
(* Forward = FALSE drops both rules: the negative control for liveness.    *)
(*                                                                         *)
(* Only admissions carry epochs: NoStaleAdmit is about who may start a     *)
(* call. Delegate and Return by a stale incarnation are not modelled       *)
(* separately; they only move money between ledgers, which the budget      *)
(* invariants cover either way.                                            *)
(***************************************************************************)
EXTENDS Integers, FiniteSets

CONSTANTS
    Nodes, Root, Parent,  \* the tree, as in spec 01
    B, MaxW, MaxRes,      \* budget, largest worst case, reservations per node
    MaxCounter,           \* bound on each monotone transfer counter (state bound)
    MaxEpoch,             \* revocations per node over a behaviour (state bound)
    Epochs,               \* TRUE: a ledger admits only requests of its current epoch
    Replace,              \* TRUE: a revoked node may get a replacement (Restart)
    Forward               \* TRUE: the two reclaim rules above are on

NonRoot == Nodes \ {Root}
Children(p) == {c \in NonRoot : Parent[c] = p}

ASSUME /\ Root \in Nodes
       /\ Parent \in [NonRoot -> Nodes]
       /\ B \in Nat /\ MaxW \in (Nat \ {0}) /\ MaxRes \in Nat
       /\ MaxCounter \in Nat /\ MaxEpoch \in Nat
       /\ Epochs \in BOOLEAN /\ Replace \in BOOLEAN /\ Forward \in BOOLEAN

VARIABLES
    avail, spent, res, nres,             \* as in spec 01
    given, seenGiven, returned, seenReturned,
    epoch,    \* [Nodes -> 0..MaxEpoch]  ledger epoch (the root's stays 0)
    live,     \* [Nodes -> SUBSET 0..MaxEpoch]  epochs of incarnations still running
    started,  \* [Nodes -> 0..MaxEpoch]  newest epoch whose incarnation was started
    stale     \* ghost: TRUE once a call was admitted for a stale epoch

vars == <<avail, spent, res, nres, given, seenGiven, returned, seenReturned, epoch, live, started, stale>>

\* r = amount reserved (= w), ep = epoch of the incarnation that made it.
Reservation == [id : 0..MaxRes, w : 1..MaxW, r : 0..MaxW, ep : 0..MaxEpoch]

RECURSIVE SumFun(_, _)
SumFun(f, S) ==
    IF S = {} THEN 0
    ELSE LET x == CHOOSE y \in S : TRUE IN f[x] + SumFun(f, S \ {x})

RECURSIVE SumRes(_)
SumRes(S) ==
    IF S = {} THEN 0
    ELSE LET x == CHOOSE y \in S : TRUE IN x.r + SumRes(S \ {x})

Reserved(n)  == SumRes(res[n])
Held(c)      == given[c] - returned[c]
Delegated(p) == SumFun([c \in Children(p) |-> Held(c)], Children(p))
Budget(n)    == IF n = Root THEN B ELSE Held(n)

\* c is revoked and its replacement has not started.
Orphaned(n) == Forward /\ n # Root /\ started[n] < epoch[n]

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
    /\ epoch        = [n \in Nodes |-> 0]
    /\ live         = [n \in Nodes |-> {0}]
    /\ started      = [n \in Nodes |-> 0]
    /\ stale        = FALSE

\* Incarnation e of node n asks to admit a call with worst case w.
Reserve(n, w, e) ==
    /\ e \in live[n]
    /\ Epochs => e = epoch[n]
    /\ nres[n] < MaxRes
    /\ avail[n] >= w
    /\ avail' = [avail EXCEPT ![n] = @ - w]
    /\ res'   = [res EXCEPT ![n] = @ \cup {[id |-> nres[n], w |-> w, r |-> w, ep |-> e]}]
    /\ nres'  = [nres EXCEPT ![n] = @ + 1]
    /\ stale' = (stale \/ e # epoch[n])
    /\ UNCHANGED <<spent, given, seenGiven, returned, seenReturned, epoch, live, started>>

\* Reservation x settles at a in 0..x.w: a late settlement of a call that ran, or the root
\* charging a revoked reservation at its worst case (a = x.w). Allowed for any epoch.
Settle(n, x, a) ==
    /\ res'   = [res EXCEPT ![n] = @ \ {x}]
    /\ spent' = [spent EXCEPT ![n] = @ + a]
    /\ IF Orphaned(n)
         THEN /\ returned' = [returned EXCEPT ![n] = @ + x.r - a]   \* refund sent on to the parent
              /\ UNCHANGED avail
         ELSE /\ avail' = [avail EXCEPT ![n] = @ + x.r - a]
              /\ UNCHANGED returned
    /\ UNCHANGED <<nres, given, seenGiven, seenReturned, epoch, live, started, stale>>

Delegate(c, k) ==
    /\ ~Orphaned(c)
    /\ avail[Parent[c]] >= k
    /\ given[c] + k <= MaxCounter
    /\ avail' = [avail EXCEPT ![Parent[c]] = @ - k]
    /\ given' = [given EXCEPT ![c] = @ + k]
    /\ UNCHANGED <<spent, res, nres, seenGiven, returned, seenReturned, epoch, live, started, stale>>

Return(c, k) ==
    /\ avail[c] >= k
    /\ returned[c] + k <= MaxCounter
    /\ avail'    = [avail EXCEPT ![c] = @ - k]
    /\ returned' = [returned EXCEPT ![c] = @ + k]
    /\ UNCHANGED <<spent, res, nres, given, seenGiven, seenReturned, epoch, live, started, stale>>

SyncDown(c, v) ==
    /\ seenGiven' = [seenGiven EXCEPT ![c] = v]
    /\ IF Orphaned(c)
         THEN /\ returned' = [returned EXCEPT ![c] = @ + (v - seenGiven[c])]   \* sent on
              /\ UNCHANGED avail
         ELSE /\ avail' = [avail EXCEPT ![c] = @ + (v - seenGiven[c])]
              /\ UNCHANGED returned
    /\ UNCHANGED <<spent, res, nres, given, seenReturned, epoch, live, started, stale>>

SyncUp(c, v) ==
    /\ seenReturned' = [seenReturned EXCEPT ![c] = v]
    /\ IF Orphaned(Parent[c])
         THEN /\ returned' = [returned EXCEPT ![Parent[c]] = @ + (v - seenReturned[c])]   \* sent on
              /\ UNCHANGED avail
         ELSE /\ avail' = [avail EXCEPT ![Parent[c]] = @ + (v - seenReturned[c])]
              /\ UNCHANGED returned
    /\ UNCHANGED <<spent, res, nres, given, seenGiven, epoch, live, started, stale>>

\* Incarnation e of c stops for good.
Crash(c, e) ==
    /\ e \in live[c]
    /\ live' = [live EXCEPT ![c] = @ \ {e}]
    /\ UNCHANGED <<avail, spent, res, nres, given, seenGiven, returned, seenReturned, epoch, started, stale>>

\* The parent revokes c, whether c crashed or not: new epoch, and c's whole available
\* balance goes back to the parent (in flight until SyncUp). Open reservations stay.
Revoke(c) ==
    /\ epoch[c] < MaxEpoch
    /\ returned[c] + avail[c] <= MaxCounter
    /\ epoch'    = [epoch EXCEPT ![c] = @ + 1]
    /\ returned' = [returned EXCEPT ![c] = @ + avail[c]]
    /\ avail'    = [avail EXCEPT ![c] = 0]
    /\ UNCHANGED <<spent, res, nres, given, seenGiven, seenReturned, live, started, stale>>

\* A replacement: a new incarnation with c's current epoch starts.
Restart(c) ==
    /\ Replace
    /\ started[c] < epoch[c]
    /\ live'    = [live EXCEPT ![c] = @ \cup {epoch[c]}]
    /\ started' = [started EXCEPT ![c] = epoch[c]]
    /\ UNCHANGED <<avail, spent, res, nres, given, seenGiven, returned, seenReturned, epoch, stale>>

Next ==
    \/ \E n \in Nodes, w \in 1..MaxW, e \in 0..MaxEpoch : Reserve(n, w, e)
    \/ \E n \in Nodes : \E x \in res[n] : \E a \in 0..x.w : Settle(n, x, a)
    \/ \E c \in NonRoot, k \in 1..B : (Delegate(c, k) \/ Return(c, k))
    \/ \E c \in NonRoot : \E v \in (seenGiven[c] + 1)..given[c] : SyncDown(c, v)
    \/ \E c \in NonRoot : \E v \in (seenReturned[c] + 1)..returned[c] : SyncUp(c, v)
    \/ \E c \in NonRoot, e \in 0..MaxEpoch : Crash(c, e)
    \/ \E c \in NonRoot : (Revoke(c) \/ Restart(c))

Spec == Init /\ [][Next]_vars

\* Task A4. A child is dead when none of its incarnations runs.
Dead(c) == live[c] = {}

\* Fairness for reclaim: a dead child is eventually revoked (the failure detector), messages
\* are eventually delivered, and the root eventually charges each stale reservation at w.
ChargeStale(c) == \E x \in res[c] : x.ep < epoch[c] /\ Settle(c, x, x.w)
LiveSpec ==
    /\ Spec
    /\ \A c \in NonRoot :
         /\ WF_vars(Dead(c) /\ Revoke(c))
         /\ WF_vars(\E v \in (seenGiven[c] + 1)..given[c] : SyncDown(c, v))
         /\ WF_vars(\E v \in (seenReturned[c] + 1)..returned[c] : SyncUp(c, v))
         /\ WF_vars(ChargeStale(c))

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
    /\ epoch        \in [Nodes -> 0..MaxEpoch]
    /\ \A n \in Nodes : live[n] \subseteq 0..MaxEpoch
    /\ started      \in [Nodes -> 0..MaxEpoch]
    /\ stale        \in BOOLEAN
    /\ epoch[Root] = 0

ViewsConservative ==
    \A c \in NonRoot : seenGiven[c] <= given[c] /\ seenReturned[c] <= returned[c]

AvailNonNegative == \A n \in Nodes : avail[n] >= 0

HierarchySafety ==
    \A p \in Nodes : spent[p] + Reserved(p) + Delegated(p) <= Budget(p)

CommittedSafety ==
    SumFun(spent, Nodes) + SumFun([n \in Nodes |-> Reserved(n)], Nodes) <= B

GlobalBudgetSafety == SumFun(spent, Nodes) <= B

Conservation ==
    SumFun(avail, Nodes)
      + SumFun([n \in Nodes |-> Reserved(n)], Nodes)
      + SumFun(spent, Nodes)
      + SumFun([c \in NonRoot |-> given[c] - seenGiven[c]], NonRoot)
      + SumFun([c \in NonRoot |-> returned[c] - seenReturned[c]], NonRoot)
    = B

\* No call was ever admitted for an incarnation whose epoch was no longer current.
NoStaleAdmit == ~stale

\* A dead child's money all gets back to the root's side: nothing left available, reserved
\* or in flight at it.
Reclaimed(c) ==
    /\ avail[c] = 0 /\ res[c] = {}
    /\ seenGiven[c] = given[c] /\ seenReturned[c] = returned[c]
ReclaimLiveness == \A c \in NonRoot : Dead(c) ~> Reclaimed(c)
=============================================================================
