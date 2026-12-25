#!/bin/bash
# usage: start-js.sh builtin|sqlite-v2 PORT   (pinned to CPUs 0-2,6-8; run dir task56/run-js-<kind>)
. "$(dirname "$(readlink -f "$0")")/common.sh"
A=$HOME/hobby/.agent-scratch/fhirsmith-next/runs/agenda-measure-js
case $1 in
 builtin) start_fhirsmith js-builtin "$R/js-main" "$A/data-a" "$R/library-js-builtin.yml" '{}' "$2" 0-2,6-8 ;;
 sqlite-v2) NODE_PATH_EXTRA=$HOME/hobby/.agent-scratch/demo-1115/wt/node_modules
   start_fhirsmith js-sqlite-v2 "$HOME/hobby/.agent-scratch/engine-pr-fixes/eng" "$A/data-b" "$R/library-js-sqlite-v2.yml" '{"implementations":{"sqlite-v2":{}}}' "$2" 0-2,6-8 ;;
esac
