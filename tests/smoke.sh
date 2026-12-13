#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
PYTHONPATH=. ./bin/rsh -c 'print("smoke ok")'
PYTHONPATH=. ./bin/rsh -c 'ls("/etc") | where { |f| "os-release" in f } | each { |f| print(f) }' | grep -q os-release
echo "rsh smoke: ok"
