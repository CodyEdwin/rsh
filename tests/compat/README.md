# Compatibility matrices

Black-box bash/POSIX compatibility tests for `rsh` (quotes, expansions,
arithmetic, globs, redirections, fds, pipelines, heredocs, builtins, options,
compound commands, scoping, scripts/positional args, background jobs,
malformed input, real-world tool idioms).

These are **developer/CI test harnesses** written in bash and invoked
explicitly with `bash`; they are not part of the rsh runtime path and rsh
never invokes bash to execute user commands.

Run them against a built binary:

```sh
cargo build
tests/compat/run.sh                 # uses target/debug/rsh
tests/compat/run.sh target/release/rsh
RSH=/usr/local/bin/rsh tests/compat/run.sh
```

Each script prints `PASS=N FAIL=N` and exits non-zero on failure. There are 17
matrices (1223 cases in 1.6.0): 01–09 are the cumulative audit corpora; 10–14
cover subshells, process substitution, brace groups/compound pipelines/chains,
shell functions (`local`/`return`), and `[[ =~ ]]` regex with `BASH_REMATCH`;
15–17 cover indexed/associative arrays, `PIPESTATUS` plus bash introspection
(`LINENO`, `FUNCNAME`, `BASH_SOURCE`, `BASH_LINENO`, `$-`), and shell options
(`set -x`/PS4, `set -f`, `set -C`/`>|`, `set -o`, `rsh --init-config`).

Additional harnesses in this directory:

```sh
bash tests/compat/diffcheck.sh   # rsh vs bash supported-subset corpus + malformed inputs
bash tests/compat/fuzzcheck.sh   # malformed constructs and prefix truncations (timeout-guarded)
```

CI (`.github/workflows/ci.yml`) runs `run.sh`, `diffcheck.sh` and
`fuzzcheck.sh` on every push and pull request.

The Rust suites (`cargo test`) remain the primary regression tests; these
matrices are the broad audit corpus that complements them.
