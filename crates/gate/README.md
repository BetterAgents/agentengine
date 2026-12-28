# agentengine-gate

Run this repository's test programs side by side, with the same tests as `cargo test --workspace`.
Run these commands from the workspace root with [turn](../turns) as in [AGENTS.md](../../AGENTS.md).

```sh
turn -- cargo build -p agentengine-gate
turn --long -- target/debug/agentengine-gate
turn -- target/debug/agentengine-gate -p agentengine-gate -p agentengine-turns
turn --long -- target/debug/agentengine-gate --list
```

- `-p PACKAGE` selects a package and may be repeated. The default is the whole workspace.
- `--list` forwards `--list` as in `cargo test --workspace -- --list`. A custom harness that ignores that
  argument still runs. The list includes ignored tests and doc tests.
- The times on stderr are in order of completion. The programs' full output follows in Cargo's order.
  All programs run even after a failure. The first failure in Cargo's order sets the exit code.
- Before merging, the full run without options can replace the workspace test in [AGENTS.md](../../AGENTS.md).
  Keep all the other checks, including the separate run of a game from every start.

## How it works

1. `cargo test --workspace --no-run` builds the programs. A second Cargo invocation with `--tests` starts
   a runner in place of each program. It tells the gate the command, folder and environment through a pipe.
   The lists of built and recorded programs must agree. The runner setting stays out of nested builds.
2. The gate starts the longest programs first. On a first run the CLI suite and kits lead. Later runs
   use elapsed milliseconds from `target/gate-times.json`. Only names and times go there.
3. At most two programs that can draw run together. New packages count as drawing until checked.
   Each program gets threads from the available [places](../turns) up to `RUST_TEST_THREADS`, if set.
   The first always starts. Extra places come back as test threads finish. On Windows the turn holds
   a fixed share and the programs divide it among themselves.
4. Cargo runs the documentation tests separately with `--doc`. Its metadata tells which packages have
   disabled these tests. An explicit `--doc` would otherwise run them too.

## Tests

`turn -- cargo test -p agentengine-gate` checks scheduling, the program lists, the environment and the
exit codes. It also compares a small temporary workspace with plain Cargo, including a test in an example,
a doc test and two custom test programs that fail in the opposite order to the one Cargo reports.
