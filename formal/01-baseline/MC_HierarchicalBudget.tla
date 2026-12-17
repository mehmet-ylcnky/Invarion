---- MODULE MC_HierarchicalBudget ----
\* TLC wrapper: binds the tree r -> a -> c to model values.
EXTENDS HierarchicalBudget, TLC
CONSTANTS r, a, c
TreeRAC == (a :> r) @@ (c :> a)
====
