#!/bin/sh
# Install rsh into $PREFIX (default /usr/local).
set -eu
prefix=${PREFIX:-/usr/local}
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

install -d "$prefix/lib" "$prefix/bin"
rm -rf "$prefix/lib/rsh"
cp -R "$here/rsh" "$prefix/lib/rsh"
install -Dm755 "$here/bin/rsh" "$prefix/bin/rsh"
ln -sf rsh "$prefix/bin/reichsh"

echo "installed rsh -> $prefix/bin/rsh"
echo "installed reichsh -> $prefix/bin/reichsh (needs python-prompt_toolkit)"
