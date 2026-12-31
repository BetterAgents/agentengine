# Put a version on crates.io

All crates of the engine have one version, and `agentengine-cli` is the one that people install. A published version can
never be changed or deleted, so only somebody who owns the crates does this, after the owner of the project has said yes.

1. In the `Cargo.toml` at the top raise `version`, and with it the versions of all `agentengine-..` under
   `[workspace.dependencies]` and in `crates/{agentengine,game,mod-guest}/Cargo.toml`. Merge that.
2. `python3 tools/publish.py` packs every crate, and builds each from what is in the packages. It uploads nothing.
3. `CARGO_REGISTRY_TOKEN=.. python3 tools/publish.py --upload` publishes them, needs first. crates.io takes five new crates
   at once and then one in ten minutes, and new versions much faster. If it stops, call it again: it goes on where it was.
4. Tag the commit: `git tag v0.1.0 COMMIT && git push origin v0.1.0`.

## What is different there

- **A package has only the files of its own folder.** The script copies what the code includes from elsewhere, such as
  guides and licences, into the folder `carried` of a copy of the repository, and changes the paths there.
- **The kits, recipes and starting points are on GitHub alone.** Each package names its commit. `agentengine new` makes games
  that fetch the engine at that commit, and `agentengine add` finds the pieces of an engine from crates.io there. So a
  published commit has to stay on `main`.
- **Patches do not count there.** That is why FreeType is a [package of the engine](../vendor/freetype/README.md).
- Two crates that test each other name one another in `dev-dependencies` as a path without a version.
- `gate`, `shared`, the kits, the games and the recipes are not published.
