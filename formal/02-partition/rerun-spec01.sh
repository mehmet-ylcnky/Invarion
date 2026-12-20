#!/bin/sh
# Spec 02, task A1 (R7.1): reruns spec 01's TLC configurations unchanged and checks that each
# gives the same result as recorded in formal/01-baseline/*.out. New logs go to spec01-rerun/;
# spec 01's logs are not touched.
#   passing config: same distinct states and depth (TLC explored the whole state graph);
#   failing config: same violated invariant and same counterexample length. TLC stops at the
#     first violation, so with several workers the number of states explored before it stops,
#     and which shortest counterexample it reports, depend on thread scheduling.
# Requires Java and TLA2TOOLS (path to tla2tools.jar). Every run has a timeout (R7.5).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
spec01="$here/../01-baseline"
out="$here/spec01-rerun"
: "${TLA2TOOLS:?set TLA2TOOLS to the path of tla2tools.jar}"
mkdir -p "$out"

# summary LOG: "<distinct> <depth> -" for a complete run, "violated <invariant> trace <n states>" otherwise
summary() {
  violated=$(sed -n 's/^Error: Invariant \([A-Za-z]*\) is violated.*/\1/p' "$1" | head -1)
  if [ -n "$violated" ]; then
    echo "violated $violated trace $(grep -c '^State [0-9]*:' "$1")"
    return
  fi
  distinct=$(sed -n 's/.* states generated, \([0-9]*\) distinct states found, 0 states left on queue.*/\1/p' "$1" | tail -1)
  depth=$(sed -n 's/.*depth of the complete state graph search is \([0-9]*\).*/\1/p' "$1" | tail -1)
  echo "${distinct:-?} ${depth:-?} -"
}

failed=0
for name in baseline baseline-large baseline-xl estimate; do
  # baseline-xl needs a larger heap and more time, as in spec 01 (it finished in about 1 min).
  case "$name" in baseline-xl) limit=900 heap=-Xmx8g ;; *) limit=120 heap=-Xmx2g ;; esac
  echo "== $name.cfg (timeout ${limit}s)"
  # TLC exits non-zero when it finds a violation; the comparison below decides pass or fail.
  (cd "$spec01" && timeout "$limit" java "$heap" -XX:+UseParallelGC -cp "$TLA2TOOLS" tlc2.TLC \
    -config "$name.cfg" -deadlock -workers auto -cleanup -metadir "/tmp/tlc-spec02-a1/$name" \
    MCHierarchicalBudget.tla) > "$out/$name.out" 2>&1 || true
  expected=$(summary "$spec01/$name.out")
  actual=$(summary "$out/$name.out")
  if [ "$expected" = "$actual" ]; then
    echo "   same as spec 01: $actual"
  else
    echo "   DIFFERENT: spec 01 = $expected, rerun = $actual (see $out/$name.out)"
    failed=1
  fi
done
[ "$failed" = 0 ] && echo "all four configurations give spec 01's results" || { echo "mismatch, see above" >&2; exit 1; }
