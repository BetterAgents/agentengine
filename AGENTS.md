# Instructions for coding agents

Agent Engine is a game engine in Rust for desktop games. Its users are coding agents like you.
[docs/Design.md](docs/Design.md) has the principles and the layers. Read the README of a crate before you change
it: it holds the interface, the invariants and how to test. To make a game with the engine, do not work here:
use `agentengine new` and follow the AGENTS.md of that game.

## This repository is public

Everything here can be read by anybody, and stays in the history. Write nothing about the games that
use the engine: no names, story, assets, file paths, plans, saves or keys. If a test needs an asset,
make a small one in the test.

## Work

1. Keep the engine general. A rule that only one game has belongs in that game. Give the engine the
   hook, and let the game pass a value, a shader or a closure.
2. No crate here may depend on a crate outside this repository, other than those on crates.io.
3. The state layer (`core`, `sim`, `reflect`, `world`, `scene`, `physics`, `nav`, `land`, `animation`) never
   reaches the GPU, the window or a clock. The same commands give the same state on every computer. Use
   `math::real`, never `f64::sin`.
4. Report a problem as a `Fault` with a cause and a fix that the reader can act on, and with the closest
   name that exists. Do not panic on the content of a file.
5. After `finish_loading` nothing compiles a shader. Prepare a new pipeline while loading.
6. Test behaviour with small tests, next to those that exist. A test that draws must also work
   without a window.
7. A finished thing for games, such as a character, a camera or a system, is a piece in [kits](kits) and no
   crate. The README there has the rules.

## While you work

Run only the tests of the module or crate you changed. For example, use
`turn -- cargo test -p agentengine-game --lib sky::` to skip the bots and pictures in other modules.

Define `turn() { cargo run -q -p agentengine-cli -- turn "$@"; }` or use an installed `agentengine turn`.
A [turn](crates/turns) shares the processors with others. Use `--long` for what takes minutes. Short turns
wait only for a quiet measurement. `agentengine worktree NAME` reuses what is already built here.

Run what takes more than a minute in the background, all steps in one command. Then do other work or end your turn:
your tool wakes you when it ends. Do not sleep, poll its log or write a loop that waits. Claude Code refuses such a
command with [a hook](tools/no-long-sleep.py).

Do not set `CARGO_INCREMENTAL=0` or other profile variables for a build on this computer. After an edit the tests of
`game` are then built in 40 seconds in place of 6, to save 2.5 GB, and everything is built once more beside the first.
To save disk, clean finished worktrees with `agentengine worktree --clean NAME`.
A new worktree can be without the models, pictures and sounds of `kits`, see [the hook](tools/worktrees/post-checkout).
Before you change or build anything in `kits`, run `git sparse-checkout disable`: Git else leaves them out of a commit.
Use only two sets of features, the default and `--features mods,voice,p2p`. Each other one is a build of its own.

Before a push run `cargo run -q -p agentengine-gate -- quick`. It checks the format, clippy for the crates you changed
and the few tests that most often fail on GitHub, in this folder as it is. A round on GitHub takes longer.

## Leave nothing behind

- Clones, trial games, logs and pictures go into `target/scratch` of your worktree. Never put them at the top of a
  drive, in `/tmp` or in the home folder: no tool finds them there, and your client may refuse to delete them.
  `cargo clean` deletes this folder too, and asks nobody.
- Delete there what you no longer need as soon as your pull request is open.
- When all is merged, clean your build, or remove the worktree if you made it:
  `git fetch origin main && cargo run -q -p agentengine-cli -- worktree --clean .`
  If your pull request only waits for its checks, say in your last message that this is left.
- `agentengine worktree` lists all worktrees, what they hold and the command for each finished one. Whoever starts
  helpers sees to theirs.
- Delete only what you made yourself, and look into it first. Never delete what is not committed or not pushed.
- If a check refuses, do not go around it. Your last message names what is left, with its path, size and reason.

## Benchmarks

A pull request needs no benchmark or report. Benchmark only when the user asks or the change is meant
to improve speed. Measure only what changed. One run is enough unless the result decides what to ship.
Build first and time the programs together in `turn --quiet -- COMMAND`. See [docs/Faster.md](docs/Faster.md).
For a timing comparison, use `--write FILE` before the change and
`cargo run --release -p agentengine-game --example pace -- --against FILE` after it.

When asked for a benchmark, commit the final report in [docs/benchmarks](docs/benchmarks) with a dated,
descriptive filename. Keep earlier reports for comparison.

## Before a merge

Push the branch, open the pull request and run `gh pr merge` at once. It then merges by itself when its checks pass, so
nobody waits for them. Open it as a draft if you still want to push something, because it may merge in between.
GitHub checks it on its own computers and at no cost, so run no full check here. You need no rebase unless there is a
conflict. To hear of a failure, let your tool watch the pull request, or run `gh pr checks --watch --fail-fast` in the
background. Then read `gh run view --log-failed`, run that one test here, push the repair and run `gh pr merge` again.
Add no further checks, and write no script around it. `python3 tools/measure-merges.py` tells how long the last
changes took from the prompt to `main`.

[The checks](.github/workflows/ci.yml) run what your files reach, as [the gate](crates/gate) works it out: a report only
the format, a document its examples, a crate the tests of those that use it and clippy for Linux and Windows. The tests
run on Linux with pictures from lavapipe. Those of `cli` run for any code, because they read the sources. The tests of
`kits` and the recipes run when a pull request changes them. A changed `Cargo.toml` or `Cargo.lock` runs everything but
these. The queue compiles everything, and runs the tests of the crates that were changed themselves. It leaves out what
has passed in the pull request with the same files. If `main` has not moved since, it takes seconds.
After the merge, `main` runs all that was reached since it last passed. Two pull requests that only fail together can so
break it. The issue "The tests on main fail" is open as long as that lasts. Look for it before you search a failure
that you did not cause, and repair it before other work.
[Every night](.github/workflows/nightly.yml) come the slow ones, such as the critic and bots that play whole games, all
kits and recipes, a game from every start, and what needs no card on a Mac and on Windows. No pull request runs a test
on these two, only clippy for Windows. So a mistake can reach `main` and show later. Then repair it in a new pull
request, before other work. No Mac there draws, so look at pictures on a real one when you change `gpu` or `render`.

[The gate](crates/gate) checks the same on this computer, for when GitHub cannot. Use it only then:

```sh
turn -- cargo build -p agentengine-gate
target/debug/agentengine-gate check
```

To type check another system alone, use `turn --long -- sh tools/check-windows.sh` or
`turn --long -- sh tools/check-linux.sh`.
[docs/Windows.md](docs/Windows.md) and [docs/Linux.md](docs/Linux.md) have the commands for each system.
Pictures use Metal, Direct3D 12 or Vulkan. `AGENTENGINE_GPU=software` uses WARP on Windows and lavapipe on Linux.

The version of Rust is pinned in `rust-toolchain.toml`. Keep a crate README below 100 lines.

## Pull requests

- Every pull request is squashed: one pull request is one commit on `main`. The repository allows no other way.
- The title becomes the subject of that commit, so write it as a conventional commit: `feat: add water`,
  `fix(audio): stop the click at the end of a loop`. Types: `feat`, `fix`, `docs`, `refactor`, `perf`, `test`,
  `build`, `chore`. Lower case after the colon, no full stop. The description becomes the body.
- Merge with `gh pr merge` and no other option. The queue squashes, with the noreply address if the account keeps its
  address private in its settings. Do not go around the queue.

## Change something for a game

A game can hold this repository as a submodule. Change the engine there, test it with the game, then:

1. Commit on a branch in the submodule, push it and open a pull request here.
2. After the merge, move the submodule of the game to the squashed commit on `main` in a pull request there.

Never let a game point to a commit that only exists on one computer.
