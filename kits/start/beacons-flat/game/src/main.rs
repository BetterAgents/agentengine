mod kit;
mod show;
mod state;
#[cfg(all(test, not(feature = "packaged")))]
mod tests;

fn main() {
    agentengine_game::net::lobby::<state::State>(option_env!("AGENTENGINE_RELAY"), kit::room::draw);
}
