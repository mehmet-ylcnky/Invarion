#!/usr/bin/env bash
# Runs every TLC model for spec 01 with a 120 s cap and prints one summary block per model.
# Needs Java 11+ and tla2tools.jar; set TLA2TOOLS to its path (default ~/.local/opt/tla2tools.jar).
set -u
cd "$(dirname "$0")"
JAVA=${JAVA:-java}
JAR=${TLA2TOOLS:-$HOME/.local/opt/tla2tools.jar}
for cfg in baseline estimate; do
    echo "== $cfg.cfg"
    start=$(date +%s)
    timeout 120 "$JAVA" -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -workers auto -deadlock \
        -config "$cfg.cfg" MC_HierarchicalBudget.tla > "/tmp/tlc-01-$cfg.log" 2>&1
    code=$?
    echo "exit=$code seconds=$(( $(date +%s) - start ))"
    grep -E 'No error has been found|is violated|distinct states found|depth of the complete' "/tmp/tlc-01-$cfg.log"
    grep -E '^State [0-9]+: <' "/tmp/tlc-01-$cfg.log" | sed 's/ line.*//'
    [ $code -eq 124 ] && echo "TIMEOUT"
done
rm -rf states ./*_TTrace_*
