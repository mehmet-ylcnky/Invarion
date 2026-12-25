#!/bin/sh
# Spec 05, task A1 (R7.5): reruns the TLC configurations of specs 01 to 04 unchanged and checks
# that each gives the result recorded in its folder's *.out. New logs go to regression/<study>/;
# the recorded logs are not touched.
#   passing config: same distinct states (TLC explored the whole state graph). The depth is
#     printed but not compared: for reclaim-live (a liveness check) TLC reports 21, 22 or 23
#     across runs of the same graph, depending on how its workers are scheduled (spec 05 A1);
#   failing config: same violated property. The counterexample itself is not compared: TLC picks
#     a random fingerprint seed and runs several workers, so which trace it finds first, and how
#     long it is, change from run to run (seen in this task: 5 → 6, 6 → 7, 18 → 17 states). Its
#     length is printed for the record.
# Requires Java and TLA2TOOLS (path to tla2tools.jar). Every run has a timeout.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
formal="$here/.."
: "${TLA2TOOLS:?set TLA2TOOLS to the path of tla2tools.jar}"

# summary LOG: "<distinct> <depth> -" for a complete run, "violated <property> trace <n states>" otherwise
summary() {
  violated=$(sed -n -e 's/^Error: Invariant \([A-Za-z]*\) is violated.*/\1/p' -e 's/^Error: Temporal property \([A-Za-z]*\) was violated.*/\1/p' "$1" | head -1)
  if [ -n "$violated" ]; then
    echo "violated $violated"
    return
  fi
  # Final line ("N states generated, M distinct states found, 0 states left on queue.") or, for
  # liveness runs, the last progress line, which writes the numbers with commas.
  distinct=$(sed -n 's/.* states generated, \([0-9,]*\) distinct states found, 0 states left on queue.*/\1/p' "$1" | tail -1 | tr -d ,)
  depth=$(sed -n 's/.*depth of the complete state graph search is \([0-9]*\).*/\1/p' "$1" | tail -1)
  echo "${distinct:-?} states"
}

failed=0
# study folder, model, config, timeout s, heap
while read -r study model name limit heap; do
  dir="$formal/$study"
  out="$here/regression/$study"
  mkdir -p "$out"
  echo "== $study/$name.cfg (timeout ${limit}s)"
  # TLC exits non-zero when it finds a violation; the comparison below decides pass or fail.
  (cd "$dir" && timeout "$limit" java "$heap" -XX:+UseParallelGC -cp "$TLA2TOOLS" tlc2.TLC \
    -config "$name.cfg" -deadlock -workers auto -cleanup -metadir "/tmp/tlc-spec05-a1/$study-$name" \
    "$model.tla") > "$out/$name.out" 2>&1 || true
  expected=$(summary "$dir/$name.out")
  actual=$(summary "$out/$name.out")
  trace=$(grep -c '^State [0-9]*:' "$out/$name.out" || true)
  case "$actual" in violated*) note=" (counterexample of $trace states; recorded: $(grep -c '^State [0-9]*:' "$dir/$name.out"))" ;; *) note= ;; esac
  if [ "$expected" = "$actual" ]; then
    echo "   same result: $actual$note"
  else
    echo "   DIFFERENT: recorded '$expected', now '$actual'"
    failed=1
  fi
done <<'LIST'
01-baseline MCHierarchicalBudget baseline 120 -Xmx2g
01-baseline MCHierarchicalBudget baseline-large 120 -Xmx2g
01-baseline MCHierarchicalBudget baseline-xl 900 -Xmx8g
01-baseline MCHierarchicalBudget estimate 120 -Xmx2g
02-partition MCOptimisticBudget nocut 120 -Xmx4g
02-partition MCOptimisticBudget nocut-global 120 -Xmx2g
02-partition MCOptimisticBudget cut 120 -Xmx2g
02-partition MCOptimisticBudget cut-bound 900 -Xmx8g
02-partition SettlementOutbox outbox 900 -Xmx8g
02-partition SettlementOutbox outbox-notomb 900 -Xmx8g
03-reclaim MCReclaimBudget reclaim 900 -Xmx8g
03-reclaim MCReclaimBudget reclaim-noepoch 120 -Xmx2g
03-reclaim MCReclaimBudget reclaim-noepoch-budget 900 -Xmx8g
03-reclaim MCReclaimBudget reclaim-live 900 -Xmx8g
03-reclaim MCReclaimBudget reclaim-live-noforward 900 -Xmx8g
04-estimate MCEstimateBudget exact 120 -Xmx2g
04-estimate MCEstimateBudget deficit 120 -Xmx2g
04-estimate MCEstimateBudget deficit-bound 120 -Xmx2g
04-estimate MCEstimateBudget deficit-tight 120 -Xmx2g
04-estimate MCEstimateBudget none 120 -Xmx2g
04-estimate MCEstimateBudget none-tight 120 -Xmx2g
04-estimate MCEstimateBudget none-tight2 120 -Xmx2g
04-estimate MCEstimateBudget deficit-bound-large 300 -Xmx4g
04-estimate MCEstimateBudget deficit-tight-large 300 -Xmx4g
04-estimate MCEstimateBudget none-tight-large 300 -Xmx4g
04-estimate MCEstimateBudget none-tight2-large 300 -Xmx4g
LIST
[ "$failed" = 0 ] && echo "all configurations give their recorded results" || { echo "some results differ"; exit 1; }
