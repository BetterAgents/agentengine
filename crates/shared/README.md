# agentengine-shared

The whole engine as one shared library, only for builds while developing on a Mac. After an edit cargo links the
game and not the engine. The new program is small, but macOS still checks the library again at each new build, so an
edit is not faster than with one file yet.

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
  any change of the engine, its features, the profile, the flags or the compiler, also for one private field.
- `same` comes before anything else of the engine. For a game without that line `agentengine` builds one file.
- `same` is compiled into the program at every level of optimization, and the name of what it asks for never changes.
- `.x/bin/TIME-SIZE` of a game holds one library (150 MB, a clone at first). Each build that uses it has it beside its
  program as another name of the same file (a hard link), which saves disk space. It goes with the last of them, so
  there are at most three beside those in use. A program is never put beside another library.
- macOS checks the library again under each new path, so also behind each new hard link: about 0.67 s a start. The first
  start of a new program took 0.149 s with a symbolic link in its place, which is not built.
- No file holds the path of the library. The program looks beside itself, so a copied folder uses its own.
- The features come from the game: cargo builds `agentengine-game` once, for the game and for this crate.
- On Linux and Windows the crate is empty. Windows allows 65,535 exported names, and the engine has 170,000.

## Tests

They are in the [cli](../cli/tests/all/shared.rs), with a small library in place of the engine.
