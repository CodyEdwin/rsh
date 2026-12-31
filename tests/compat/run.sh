#!/usr/bin/env bash
# Run the bash/POSIX compatibility matrices against an rsh binary.
# Usage: tests/compat/run.sh [path-to-rsh]
set -u
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
if [ $# -gt 0 ]; then
    RSH=$1
fi
RSH=${RSH:-$root/target/debug/rsh}
case "$RSH" in
    /*) ;;
    *) RSH="$(cd "$(dirname "$RSH")" && pwd)/$(basename "$RSH")" ;;
esac
export RSH
status=0
for t in "$here"/[0-9][0-9]_*.sh; do
    printf '== %s ==\n' "$(basename "$t")"
    if ! bash "$t"; then
        status=1
    fi
done
if [ "$status" = 0 ]; then
    echo "all compatibility matrices passed"
fi
exit "$status"
