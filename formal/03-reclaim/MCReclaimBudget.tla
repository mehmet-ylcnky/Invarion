------------------------- MODULE MCReclaimBudget -------------------------
(* TLC wrapper: binds spec 01's tree r -> a -> c. The .cfg files map Nodes, *)
(* Root and Parent to these definitions and set the numeric constants.     *)
EXTENDS ReclaimBudget

MCNodes  == {"r", "a", "c"}
MCRoot   == "r"
MCParent == [n \in {"a", "c"} |-> IF n = "a" THEN "r" ELSE "a"]
=============================================================================
