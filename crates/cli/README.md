# agentengine-cli

`agentengine` makes, builds, runs, inspects and tests a game. A coding agent can play a whole round in one call.

```sh
cargo install agentengine-cli        # from a checkout: --path crates/cli
agentengine new comet --flat && cd comet
agentengine run "until world/player/character2/on_ground; state world/player/transform2/position; shot"
agentengine restart "step 20; shot"                 # compare the last 5 s and go on from the present state
agentengine sweep player/player/jump=2..4/0.25 "send jump --for 15" --measure world/player/transform2/position/y
agentengine film "send jump; step 60"               # what moves, large, as one strip of pictures
agentengine film --last 10s --clip                  # what has just happened, whoever played, and a video of it
agentengine trace "press space; step 30"            # why a key does nothing: menu, binding, command or rule
agentengine test && agentengine playtest            # its tests; bots play it, and `watch` tells how one has fared
```
Name checks in `tests/promises.toml` to hear of a break in the next answer after a build. See `agentengine help promises`.
For the smallest jump that clears a height, see `agentengine help sweep` and `--find "world/player/transform2/position/y > 5"`.

## As tools of an agent

`agentengine mcp` offers `play` with `sweep`, `measure`, `find` and `within`. Use `test` with a [net script](../../docs/Multiplayer.md) or `net_replay`.
For a repeated view, MCP can send just the changes. `shot --full` or `full` in `picture` sends it whole, as on disk.
When the client leaves, the server forgets the pictures and closes the headless games it started.
`new` and `mcp --setup` add the server and edit hooks for Claude Code, Cursor and Codex, keeping project settings.
Clients may need approval. `help mcp` and `help hook` name the files. `doctor` checks the server.
`hook` waits up to a second for compiler errors from the running game's watcher. Uncertain inputs mean silence.

## Exit codes

0 good. 1 the answer is no: refused, failed or different. 2 wrong usage. 3 no game runs, or it is not clear which.
4 the game crashed, ended or is stuck. 5 it does not compile. 6 still working, use `agentengine wait`.
`turn` passes on the command's exit code. Excess load in `--quiet --strict` gives 75. See [turns](../turns).

## What a game has to do

A program that serves `agentengine-remote` and knows these options: `--headless` (held at its first tick), `--no-gpu`,
`--window`, `--hold`, `--seed N`, `--state FILE`, `--scene NAME`, `--speed X`, `--root FOLDER` for `.x/run`, and
`--replay FILE`, which exits 0 or 1 with a line of JSON. `--again NEW` writes what those commands do now. See `tests/ball`.
For `cook --far`, `--cook-far` caches distant geometry in place and prints maps, cells, groups and bytes as JSON.
Other optional verbs include `ui`, `act`, `scenes`, `scene`, `reload_scenes`, `inspect`, `log` with `level`, `marks`, `controls`,
`motion`, `trace`, `film`, `back`, `effect` and `critic`. `describe` with `about: commands` should return only commands.

## Invariants

- A game outlives the call that started it, and ends 15 minutes after the last question (`--keep`), 2 hours in a
  window. One whose start was interrupted before it answered is ended by the next `run` or `quit`.
- Force only ends a process that this program has started (`.x/tool/<pid>.json`) and that is still the same
  program. Everything else is asked, or left alone and named.
- Every wait has an end: 100 s for a call (50 s in `mcp`, 12 s while a first build goes on), 12 s for one answer, or
  `--timeout`. Long calls go on by themselves (`src/calls.rs`), builds in a [turn](../turns). `wait` brings the answer.
- What an answer leaves out is said in its last line, with the option that shows it. `--json` leaves out nothing.
- Scripts are read in full before running. They stop at the first failure, and go on without a reader (`| head`).
- `run` and `restart` replace a game only after the new one answers. `test`, `check` and `critic` use `.x/aside`. On
  macOS, `.x/bin` keeps three builds and those in use, with their [library](../shared) and shaders unless a game has `voice`.
- `restart` compares the last 5 s. `--effect` waits longer, `--no-effect` skips it. Only `record --again` accepts changes.
- Writes stay in `.x` (ignored by Git), the build, named files, temporary files, the line of `turns` and the caches
  below, apart from what Cargo, Metal and calls write. `worktree --clean` briefly holds the worktree's `index.lock`.
- Each call in a game leaves a line in `.x/rounds.jsonl` for `rounds`: nothing that was typed, never sent, at most half a
  megabyte. Writing it cannot fail or hold up a call (`src/rounds.rs`).
- `try` puts the state back also after a failed step, and after Ctrl-C with the next call. While a recording runs,
  `try`, `restart` and `call effect` ask for `record stop` first to keep the recording intact.
- `mcp` writes only messages to stdout, and refuses unknown arguments. The protocol, with `initialize` (2024-11-05 to
  2025-11-25) and without (2026-07-28), is written by hand: a library is async.
- Few dependencies, and no engine in it. So `src/compare.rs` reads recordings, and a test holds it to `agentengine-sim`.

## Templates and pieces

`new` writes `templates/common`, then `templates/flat` or `templates/space` over it: a file put there is in every new
game. The ending `.template` is removed, and `{{name}}`, `{{engine}}` and others are filled in, see `src/new.rs`.
`AGENTS.md` combines `common`, the game's map and tested recipes in at most 12,000 characters.
Use `new NAME --multiplayer` for a working room and predicted movement, or add `--flat` for 2D.
`kits`, `add`, `new --start` and `recipes` use `cargo metadata` for this platform to find the game's engine.
A folder keeps what a repository has at its beginning: names with a dot, texts, a license.
[kits](../../kits) and [docs/recipes](../../docs/recipes) have the rules, and share `src/kit.rs` and `src/recipe.rs`.

## Speed

Apple M5 Pro, release, against `tests/ball`, whole processes from outside; starting `/usr/bin/true` takes 2.2 ms.

| | Median |
| --- | --- |
| `help`, or `hash`, `state ball`, `step 60` with a connection; one more question in a script | 3.6 ms, 0.05 ms |
| `restart` without a change, and `kits` or `add` in a game, most of it cargo | 280 ms, 200 ms |
| build of this program from nothing; first game on a computer, from `new` to a picture | 7.7 s, 51 to 99 s |
| the next ones, with the engine in a folder, from Git or as a submodule | 3.1 to 8.8 s |

The last two are ranges with 8 jobs beside other builds (load 8 to 38 on 18 cores). `src/kept.rs` copies builds
to `~/Library/Caches/agentengine` (`%LOCALAPPDATA%`, `~/.cache`). `doctor` shows the size, `AGENTENGINE_CACHE` sets
the folder. All starts use both kinds of physics so the same build fits. After a new game's first `run`, `ahead.rs`
prepares `check` and `test`. While a game runs, `eager.rs` builds 200 ms after a source edit with spare processors.
Cargo rechecks the files on the next build and reports errors. `AGENTENGINE_EAGER=off` disables building on save.

## Limits and tests

- As a submodule the engine has to say the same in both games, to the last letter.
- `worktree NAME` reuses builds on APFS and [Linux](../../docs/Linux.md#reuse-a-build-in-another-worktree), without
  paths that macros read and the incremental cache. `--clean NAME` removes `target` and [more](src/worktree/clean/games.rs).
- A cargo without `agentengine turn --` waits for the build that runs ahead. In a script, it sees what `caller.rs` removes.
- See [Linux](../../docs/Linux.md) for Vulkan and `doctor`. [Windows](../../docs/Windows.md) is only type checked.
- Where a stuck game is busy is only told on macOS with the developer mode (`DevToolsSecurity -status`).
