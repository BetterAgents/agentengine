//! Generate one world in a fresh assets folder. See `--help` for the two ways to load it.
mod fixture;
#[cfg(test)]
mod tests;

use agentengine_core::{Fault, Result, closest};
use fixture::{HZ, Kind, generate};
use std::env;
use std::path::Path;

const USAGE: &str = "cargo run -p agentengine-scene --example worlds -- <plain|town> FOLDER [--seed N] [--baseline]";

fn main() -> Result {
    let mut args = env::args_os().skip(1);
    let mut positional = Vec::new();
    let (mut seed, mut baseline) = (1, false);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") => {
                println!(
                    "{USAGE}\n\nCreates a new FOLDER/assets with a map, scenes and prefabs (seed 1 by default).
Town also writes two static glTF models, the hall and the scan, in assets/models.
Load the map by name, or load the scene plain-all or town-all to keep everything in memory.
Use --baseline to omit the map and anchor for an engine without map support.
The route in assets/walks/NAME.toml describes the player camera at {HZ} ticks per second."
                );
                return Ok(());
            }
            Some("--baseline") => baseline = true,
            Some("--seed") => {
                seed = args.next().and_then(|s| s.to_str()?.parse().ok()).ok_or_else(|| {
                    Fault::new("missing or invalid seed").fix("give --seed an unsigned 64-bit integer")
                })?;
            }
            Some(option) if option.starts_with('-') => {
                let fix = closest(option, ["--seed", "--baseline", "--help"].into_iter());
                return Err(Fault::new(format!("unknown option `{option}`")).fix(fix));
            }
            _ => positional.push(arg),
        }
    }
    let [name, folder] = &positional[..] else {
        return Err(Fault::new("expected a world and a destination").fix(USAGE));
    };
    let kind = match name.to_string_lossy().as_ref() {
        "plain" => Kind::Plain,
        "town" => Kind::Town,
        other => {
            let fix = closest(other, ["plain", "town"].into_iter());
            return Err(Fault::new(format!("unknown world `{other}`")).fix(fix));
        }
    };
    let root = Path::new(folder).join("assets");
    let fixture = generate(kind, seed, baseline);
    fixture.write(&root)?;
    let ticks: u32 = fixture.walk.iter().map(|leg| leg.ticks).sum();
    println!("{} in {} (seed {seed}, {ticks} ticks)", kind.name(), root.display());
    Ok(())
}
