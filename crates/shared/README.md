# agentengine-shared

The whole engine as one shared library, only for builds while developing on a Mac. After an edit cargo links the
game and not the engine, and macOS checks a small new program instead of a large one.

`agentengine new` writes what a game needs for it, and `agentengine doctor` names the lines for an older game:

```toml
[features]
shared = ["dep:agentengine-shared"]

[dependencies]
agentengine-shared = { path = "../agentengine/crates/shared", optional = true }    # from where agentengine-game comes
```

```rust
fn main() {
    #[cfg(feature = "shared")]
    agentengine_shared::same();
    agentengine_game::run::<state::State>();
}
```

`agentengine` switches the feature on by itself, see [shared.rs](../cli/src/shared.rs). It stays off for `--release`,
`--profile`, `packaged`, tests, on other systems and with `AGENTENGINE_SHARED=off`. A build without the feature does not
know this crate.

## Invariants

- **A program never goes on with the library of another build.** `same` compares a number that each compilation of this
  crate makes anew. The program has it as a constant, and the library tells its own. Cargo compiles this crate again for
  any change of the engine, its features, the profile, the flags or the compiler, also for one private field. If the
  library has other features, macOS can end the program before `same`, with "Symbol not found".
- Both also have the number in the section `__agentengine` of their file. There `agentengine` reads which library a
  program needs. What lies beside it in `target/debug` can be that of another game of the workspace or of other
  features, and older or newer than the program.
- `same` comes before anything else of the engine. For a game without that line `agentengine` builds one file.
- `same` is compiled into the program at every level of optimization, and the name of what it asks for never changes.
- `.x/bin/library/NUMBER-SIZE` of a game holds one library (150 MB, a clone at first), which never changes. Each build
  that uses it has a symbolic link beside its program. It goes with the last of them, so there are at most three beside
  those in use. A program is never put beside another library.
- Only the engine and the library of Rust are kept. The program finds those of others as it does without this crate.
- The library stays at one path. Under a new one, also that of a hard link, macOS checks it all again: 0.67 s a start.
- No file holds the path of the library. The program looks beside itself, so a copied folder uses its own.
- The features come from the game: cargo builds `agentengine-game` once, for the game and for this crate.
- A game with a voice is one file, because it has no folder of its own for each build. Only a build tells whether it has
  one, so the first with a voice is done twice, and `.x/tool/voice` remembers it.
- Only `agentengine` switches the feature on, because it also tells the linker where the program finds the library. With
  `--all-features`, or `shared` in `default` and `--release`, a program does not start. An export with it is refused.
- A game with `panic = "abort"` in `[profile.dev]` or a `#[global_allocator]` in `main.rs` is one file. The library of
  Rust can only unwind, and the engine in a library would not use the allocator. `agentengine` does not see
  `-C panic=abort` in `rustflags` or an allocator in another file. Use `AGENTENGINE_SHARED=off` for these.
- On Linux and Windows the crate is empty. Windows allows 65,535 exported names, and the engine has 170,000.

## Tests

They are in the [cli](../cli/tests/all/shared.rs), with a small library in place of the engine.
