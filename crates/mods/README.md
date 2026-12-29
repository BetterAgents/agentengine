# agentengine-mods

The host side of [agentengine-mod](../mod-guest). A sandbox receives bytes and a budget.
The game checks requested actions against its permissions. A recording can keep actions, answers
and saved values together in `Did` without keeping a running instance.

The runtime interfaces are present. Opening a module currently returns a fault.
Run `cargo test -p agentengine-mods` and add `--features mods-fast` for Wasmtime.
