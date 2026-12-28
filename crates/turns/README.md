# agentengine-turns

A line for builds and tests on one computer. When many agents build at once, each cargo starts as many jobs as
there are processors. All of them get slow, and what is short waits longest. Here they share the processors, from
all folders and programs of one user.

```rust
let Some(line) = Line::here() else { return Ok(()) };        // switched off or no locks
let wait = |_: &[Job]| true;                                 // false gives up
let turn = match kind {
    Kind::Short => line.short("cargo build")?,               // only waits for quiet
    Kind::Spare => line.spare("cargo build --all-targets")?, // what nobody else wants
    Kind::Long => line.long("cargo test --workspace", wait)?.unwrap(),
    Kind::Quiet => line.quiet("measure", Duration::from_secs(180), wait)?.unwrap(),
};
turn.equip(&mut command);                                    // the environment that tells cargo its share
command.status()?;                                           // keep the turn until this returns
```

`agentengine turn [--long | --spare | --quiet] -- COMMAND` does this for any command, and `agentengine turn` alone shows who
works and who waits. `Line::places` is for a program that does several things at once by itself: it takes a place for
each. `free(folder)` tells how many GB are free on its disk, where `df` can tell.

## Quiet turns

Use [a quiet turn](../../docs/Faster.md) for a timing. It joins the long queue. Once first, it holds back all
new jobs and gives running ones two minutes to finish. It ignores those that rest or only wait. If the time runs
out it names the running jobs and gives up. A short file lock covers each decision to start or wait. Each job
publishes updates by renaming a complete file, so a reader cannot miss a running job during its heartbeat.

A quiet turn holds all places for three minutes by default, ten at most. Its timer releases the ticket and places
even if the command continues. It uses no token pipe that the command could need later. A turn inside it shares
the reservation. Start the outer quiet turn outside other turns. Older versions of the tool ignore quiet jobs.

## How it works

The folder has a file for each processor (`places/3`) and for each job (`jobs/<time>-<process>-<n>`). Whoever has
one keeps it locked. The system gives the locks of a process back when it ends, so nobody cleans up after
`kill -9`, and there is no process in the background.

- **Cargo gets its jobs one by one**, as tokens in a pipe with a name (`CARGO_MAKEFLAGS`, the protocol of `make`).
  Each build has a pipe of its own. A thread looks at it 50 times a second: when it is empty it takes free places
  and puts as many tokens in, and when tokens lie there it takes them out and frees the places. So a build that
  links has one processor, and the others have the rest. A pipe for all builds would lose the tokens of every
  process that is killed.
- **A short job waits only for quiet.** It has its first job in any case, and a sixth of the places is only for jobs that
  began less than 10 s ago.
- **Long jobs run two at a time**, in the order in which they came. The next one begins too when half of the
  processors have been free for 2 s, up to four.
- **One that rests is not waited for**: nothing below it has used a processor for a minute, as with a test that
  hangs, or it was stopped and has said nothing for 40 s.
- **What nobody waits for** (`spare`), such as the build ahead for a new game, holds no places. Ten times a second it
  counts those that nobody has, and has as many tokens. So nobody finds less because of it, and no long job waits for
  it. What its jobs have begun they finish: start it with a low priority.
- **What runs inside of a turn** (`AGENTENGINE_TURN` is set) never waits, and shares the tokens of that turn.

`AGENTENGINE_TURNS=off` switches it off, and `AGENTENGINE_TURNS=FOLDER` makes another line. An explicit
`CARGO_BUILD_JOBS` is the most that a job gets.

## Limits

- The threads of a test program cannot change while it runs. `agentengine turn` lets cargo start each of them
  through itself, so every program gets what is free at its start, and at least a third of the processors in a long
  job. Once a second it looks how many processors these threads use, and gives back the other places: often one test
  goes on for minutes when all others are done. Windows has no `ps`, so there it keeps them until the end.
- When only the owner of a turn is killed, its cargo goes on with the tokens that it has, and nobody counts them.
- Windows has no such pipes. There a build keeps the places that were free when it began.
- Whoever types plain `cargo` takes no part and is not seen.
- Do not read all files in `jobs` with one command. Some are the pipes, and each byte read from one is a job less for
  that build. `agentengine turn` shows who is there.

## Tests

`cargo test -p agentengine-turns`: the order, sharing, a holder that is killed, one that rests or only waits, one that
gets what is left. Quiet turns also cover the queue, expiry, a timeout, reentry and the load outside a command.
