//! {{title}}. Begin with `src/state.rs` and `assets/scenes/main.toml`.
mod kit;
mod state;

fn main() {
    // A first launch on macOS, before any game code runs.
    if std::env::args_os().skip(1).eq(["--help", "--agentengine-warm"]) {
        return;
    }
    agentengine_game::run::<state::State>();
}
