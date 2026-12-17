---- MODULE MCHierarchicalBudget_TTrace_1797538416 ----
EXTENDS Sequences, TLCExt, MCHierarchicalBudget, Toolbox, Naturals, TLC

_expression ==
    LET MCHierarchicalBudget_TEExpression == INSTANCE MCHierarchicalBudget_TEExpression
    IN MCHierarchicalBudget_TEExpression!expression
----

_trace ==
    LET MCHierarchicalBudget_TETrace == INSTANCE MCHierarchicalBudget_TETrace
    IN MCHierarchicalBudget_TETrace!trace
----

_inv ==
    ~(
        TLCGet("level") = Len(_TETrace)
        /\
        given = ([c |-> 0, a |-> 0])
        /\
        res = ([c |-> {}, r |-> {}, a |-> {}])
        /\
        nres = ([c |-> 0, r |-> 2, a |-> 0])
        /\
        avail = ([c |-> 0, r |-> -1, a |-> 0])
        /\
        spent = ([c |-> 0, r |-> 3, a |-> 0])
        /\
        seenGiven = ([c |-> 0, a |-> 0])
        /\
        returned = ([c |-> 0, a |-> 0])
        /\
        seenReturned = ([c |-> 0, a |-> 0])
    )
----

_init ==
    /\ returned = _TETrace[1].returned
    /\ seenGiven = _TETrace[1].seenGiven
    /\ given = _TETrace[1].given
    /\ spent = _TETrace[1].spent
    /\ res = _TETrace[1].res
    /\ nres = _TETrace[1].nres
    /\ seenReturned = _TETrace[1].seenReturned
    /\ avail = _TETrace[1].avail
----

_next ==
    /\ \E i,j \in DOMAIN _TETrace:
        /\ \/ /\ j = i + 1
              /\ i = TLCGet("level")
        /\ returned  = _TETrace[i].returned
        /\ returned' = _TETrace[j].returned
        /\ seenGiven  = _TETrace[i].seenGiven
        /\ seenGiven' = _TETrace[j].seenGiven
        /\ given  = _TETrace[i].given
        /\ given' = _TETrace[j].given
        /\ spent  = _TETrace[i].spent
        /\ spent' = _TETrace[j].spent
        /\ res  = _TETrace[i].res
        /\ res' = _TETrace[j].res
        /\ nres  = _TETrace[i].nres
        /\ nres' = _TETrace[j].nres
        /\ seenReturned  = _TETrace[i].seenReturned
        /\ seenReturned' = _TETrace[j].seenReturned
        /\ avail  = _TETrace[i].avail
        /\ avail' = _TETrace[j].avail

\* Uncomment the ASSUME below to write the states of the error trace
\* to the given file in Json format. Note that you can pass any tuple
\* to `JsonSerialize`. For example, a sub-sequence of _TETrace.
    \* ASSUME
    \*     LET J == INSTANCE Json
    \*         IN J!JsonSerialize("MCHierarchicalBudget_TTrace_1797538416.json", _TETrace)

=============================================================================

 Note that you can extract this module `MCHierarchicalBudget_TEExpression`
  to a dedicated file to reuse `expression` (the module in the 
  dedicated `MCHierarchicalBudget_TEExpression.tla` file takes precedence 
  over the module `MCHierarchicalBudget_TEExpression` below).

---- MODULE MCHierarchicalBudget_TEExpression ----
EXTENDS Sequences, TLCExt, MCHierarchicalBudget, Toolbox, Naturals, TLC

expression == 
    [
        \* To hide variables of the `MCHierarchicalBudget` spec from the error trace,
        \* remove the variables below.  The trace will be written in the order
        \* of the fields of this record.
        returned |-> returned
        ,seenGiven |-> seenGiven
        ,given |-> given
        ,spent |-> spent
        ,res |-> res
        ,nres |-> nres
        ,seenReturned |-> seenReturned
        ,avail |-> avail
        
        \* Put additional constant-, state-, and action-level expressions here:
        \* ,_stateNumber |-> _TEPosition
        \* ,_returnedUnchanged |-> returned = returned'
        
        \* Format the `returned` variable as Json value.
        \* ,_returnedJson |->
        \*     LET J == INSTANCE Json
        \*     IN J!ToJson(returned)
        
        \* Lastly, you may build expressions over arbitrary sets of states by
        \* leveraging the _TETrace operator.  For example, this is how to
        \* count the number of times a spec variable changed up to the current
        \* state in the trace.
        \* ,_returnedModCount |->
        \*     LET F[s \in DOMAIN _TETrace] ==
        \*         IF s = 1 THEN 0
        \*         ELSE IF _TETrace[s].returned # _TETrace[s-1].returned
        \*             THEN 1 + F[s-1] ELSE F[s-1]
        \*     IN F[_TEPosition - 1]
    ]

=============================================================================



Parsing and semantic processing can take forever if the trace below is long.
 In this case, it is advised to uncomment the module below to deserialize the
 trace from a generated binary file.

\*
\*---- MODULE MCHierarchicalBudget_TETrace ----
\*EXTENDS IOUtils, MCHierarchicalBudget, TLC
\*
\*trace == IODeserialize("MCHierarchicalBudget_TTrace_1797538416.bin", TRUE)
\*
\*=============================================================================
\*

---- MODULE MCHierarchicalBudget_TETrace ----
EXTENDS MCHierarchicalBudget, TLC

trace == 
    <<
    ([given |-> [c |-> 0, a |-> 0],res |-> [c |-> {}, r |-> {}, a |-> {}],nres |-> [c |-> 0, r |-> 0, a |-> 0],avail |-> [c |-> 0, r |-> 2, a |-> 0],spent |-> [c |-> 0, r |-> 0, a |-> 0],seenGiven |-> [c |-> 0, a |-> 0],returned |-> [c |-> 0, a |-> 0],seenReturned |-> [c |-> 0, a |-> 0]]),
    ([given |-> [c |-> 0, a |-> 0],res |-> [c |-> {}, r |-> {[w |-> 2, id |-> 0, r |-> 1]}, a |-> {}],nres |-> [c |-> 0, r |-> 1, a |-> 0],avail |-> [c |-> 0, r |-> 1, a |-> 0],spent |-> [c |-> 0, r |-> 0, a |-> 0],seenGiven |-> [c |-> 0, a |-> 0],returned |-> [c |-> 0, a |-> 0],seenReturned |-> [c |-> 0, a |-> 0]]),
    ([given |-> [c |-> 0, a |-> 0],res |-> [c |-> {}, r |-> {[w |-> 1, id |-> 1, r |-> 0], [w |-> 2, id |-> 0, r |-> 1]}, a |-> {}],nres |-> [c |-> 0, r |-> 2, a |-> 0],avail |-> [c |-> 0, r |-> 1, a |-> 0],spent |-> [c |-> 0, r |-> 0, a |-> 0],seenGiven |-> [c |-> 0, a |-> 0],returned |-> [c |-> 0, a |-> 0],seenReturned |-> [c |-> 0, a |-> 0]]),
    ([given |-> [c |-> 0, a |-> 0],res |-> [c |-> {}, r |-> {[w |-> 2, id |-> 0, r |-> 1]}, a |-> {}],nres |-> [c |-> 0, r |-> 2, a |-> 0],avail |-> [c |-> 0, r |-> 0, a |-> 0],spent |-> [c |-> 0, r |-> 1, a |-> 0],seenGiven |-> [c |-> 0, a |-> 0],returned |-> [c |-> 0, a |-> 0],seenReturned |-> [c |-> 0, a |-> 0]]),
    ([given |-> [c |-> 0, a |-> 0],res |-> [c |-> {}, r |-> {}, a |-> {}],nres |-> [c |-> 0, r |-> 2, a |-> 0],avail |-> [c |-> 0, r |-> -1, a |-> 0],spent |-> [c |-> 0, r |-> 3, a |-> 0],seenGiven |-> [c |-> 0, a |-> 0],returned |-> [c |-> 0, a |-> 0],seenReturned |-> [c |-> 0, a |-> 0]])
    >>
----


=============================================================================

---- CONFIG MCHierarchicalBudget_TTrace_1797538416 ----
CONSTANTS
    Nodes <- MCNodes
    Root <- MCRoot
    Parent <- MCParent
    B = 2
    MaxW = 2
    MaxRes = 2
    MaxCounter = 3
    ReserveEstimate = TRUE

INVARIANT
    _inv

CHECK_DEADLOCK
    \* CHECK_DEADLOCK off because of PROPERTY or INVARIANT above.
    FALSE

INIT
    _init

NEXT
    _next

CONSTANT
    _TETrace <- _trace

ALIAS
    _expression
=============================================================================
\* Generated on Thu Dec 17 21:13:37 CET 2026