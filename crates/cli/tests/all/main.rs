//! The program as an agent uses it, with real processes. `Project::unchanged` shares the build of `tests/ball`,
//! with a folder of its own for each game. Use `Project::new` for a test that changes the code or how it builds.
mod builds;
#[cfg(unix)]
mod eager;
mod effect;
mod folders;
mod helper;
mod kept;
mod kits;
mod mcp;
mod mods;
mod new;
mod notes;
mod play;
mod processes;
mod promises;
mod rounds;
#[cfg(target_os = "macos")]
mod shared;
mod sweep;
#[cfg(unix)]
mod turns;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod worktree;
