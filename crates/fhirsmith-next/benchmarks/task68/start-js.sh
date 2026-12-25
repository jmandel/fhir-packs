#!/bin/bash
# usage: start-js.sh builtin|sqlite-v2|sqlite-v2-t1 PORT RUNDIR   (same configuration as task 56, own run dir; pinned to CPUs 0-2,6-8)
. "$HOME/hobby/.agent-scratch/fhirsmith-next/runs/task56/scripts/common.sh"
A=$HOME/hobby/.agent-scratch/fhirsmith-next/runs/agenda-measure-js
case $1 in
 builtin) start_fhirsmith js-builtin "$R/js-main" "$A/data-a" "$R/library-js-builtin.yml" '{}' "$2" 0-2,6-8 "$3" ;;
 sqlite-v2) NODE_PATH_EXTRA=$HOME/hobby/.agent-scratch/demo-1115/wt/node_modules
   start_fhirsmith js-sqlite-v2 "$HOME/hobby/.agent-scratch/engine-pr-fixes/eng" "$A/data-b" "$R/library-js-sqlite-v2.yml" '{"implementations":{"sqlite-v2":{}}}' "$2" 0-2,6-8 "$3" ;;
 sqlite-v2-t1) # redesign/405 engine (cut-spike) on tx-terminology/1 files; JS_T1_WORK from benchmarks/format1/setup.sh
   start_fhirsmith js-sqlite-v2-t1 "${JS_T1_CHECKOUT:-$HOME/hobby/.agent-scratch/engine-pr-fixes/cut-spike}" "$JS_T1_WORK/js-t1" "$JS_T1_WORK/js-t1/library.yml" '{}' "$2" 0-2,6-8 "$3" ;;
 *) echo "usage: $0 builtin|sqlite-v2|sqlite-v2-t1 PORT RUNDIR" >&2; exit 2 ;;
esac
