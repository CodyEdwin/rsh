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

Each script prints `PASS=N FAIL=N` and exits non-zero on failure. The Rust
suites (`cargo test`) remain the primary regression tests; these matrices are
the broad audit corpus that complements them.
