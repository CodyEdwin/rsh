#!/bin/sh
# Build (if needed) and install rsh into $PREFIX (default /usr/local).
# Honors DESTDIR for packaging and REBUILD=1 to force a cargo build.
set -eu
prefix=${PREFIX:-/usr/local}
destdir=${DESTDIR:-}
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
cd "$here"

if [ "${REBUILD:-0}" = "1" ] || [ ! -x target/release/rsh ]; then
    cargo build --release --locked
fi

bin=${RSH_BINARY:-target/release/rsh}
if [ ! -x "$bin" ]; then
    echo "rsh: release binary not found at $bin" >&2
    exit 1
fi

install -d "${destdir}${prefix}/bin"
install -Dm755 "$bin" "${destdir}${prefix}/bin/rsh"
ln -sf rsh "${destdir}${prefix}/bin/reichsh"
install -Dm644 LICENSE "${destdir}${prefix}/share/licenses/rsh/LICENSE"
install -Dm644 README.md "${destdir}${prefix}/share/doc/rsh/README.md"

echo "installed rsh -> ${destdir}${prefix}/bin/rsh"
echo "installed reichsh -> ${destdir}${prefix}/bin/reichsh (symlink)"
