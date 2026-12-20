------------------------ MODULE MCOptimisticBudget ------------------------
(* TLC wrapper: binds two sub-agents. The .cfg files set the numeric       *)
(* constants and whether the sync channel may be cut.                      *)
EXTENDS OptimisticBudget

MCSubs == {"s1", "s2"}
=============================================================================
