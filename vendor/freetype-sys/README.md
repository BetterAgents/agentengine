# Nothing any more

The engine has FreeType in `vendor/freetype`. Games that were made before that have these lines in their `Cargo.toml`, and
Cargo would not build them without this folder. It says that the patch was not used. Delete the lines:

```toml
[patch.crates-io]
freetype-sys = { path = "../engine/vendor/freetype-sys" }
```
