------------------------ MODULE MCOptimisticBudget ------------------------
(* TLC wrapper: binds two sub-agents. The .cfg files set the numeric       *)
(* constants and whether the sync channel may be cut.                      *)
EXTENDS OptimisticBudget, TLC

MCSubs == {"s1", "s2"}
\* The sub-agents are interchangeable. TLC accepts symmetry only over model values, so the
\* configs with a cut set Subs to model values (Subs = {s1, s2}) instead of MCSubs.
MCSymmetry == Permutations(Subs)
=============================================================================
