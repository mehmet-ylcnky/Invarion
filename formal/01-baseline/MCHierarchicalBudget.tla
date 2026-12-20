----------------------- MODULE MCHierarchicalBudget -----------------------
(* TLC wrapper: binds the tree r -> a -> c. The .cfg files map Nodes, Root  *)
(* and Parent to these definitions and set the numeric constants.          *)
EXTENDS HierarchicalBudget

MCNodes  == {"r", "a", "c"}
MCRoot   == "r"
MCParent == [n \in {"a", "c"} |-> IF n = "a" THEN "r" ELSE "a"]
=============================================================================
