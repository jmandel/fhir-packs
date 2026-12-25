#!/bin/bash
# wrap.sh NAME CONF [BIN] -- bin/NAME: runs BIN (default bin/server-main) with _RJEM_MALLOC_CONF=CONF
K=~/hobby/.agent-scratch/fhirsmith-next/task180
printf '#!/bin/sh\nexec env _RJEM_MALLOC_CONF=%s %s "$@"\n' "$2" "${3:-$K/bin/server-main}" > $K/bin/$1; chmod +x $K/bin/$1
