//! Build once and drive a complete room over stdin. No socket or live invite is involved.
use crate::args::Args;
use crate::out::Context;
use crate::problem::{Problem, Result, closest};
use crate::words::{self, Word};
use crate::{compile, suite};
use agentengine_remote::Compare;
use serde_json::{Value, json};

pub fn run(context: &mut Context, args: &mut Args) -> Result<()> {
    let target = compile::target(args)?;
    let task = match args.next().map(|w| w.text).as_deref() {
        Some("describe") => json!("describe"),
        Some("replay") => json!({"replay":context.folder.join(args.need("a .net trace")?.text)}),
        Some("test") => {
            let players = args.number::<usize>("--players")?.unwrap_or(2);
            if !(2..=8).contains(&players) {
                return Err(Problem::usage(format!("{players} players in the room"))
                    .fix("give 2 to 8 players including the host"));
            }
            let seed = args.number::<u64>("--seed")?.unwrap_or(1);
            let scene = args.text("--scene")?;
            let link = link(args)?;
            let mut trace = args.text("--trace")?.map(|file| json!({"peer":2,"file":context.folder.join(file)}));
            let script = crate::text(context, &args.rest()?)?;
            let steps = steps(context, &script, &mut trace)?;
            json!({"test":{"setup":{"seed":seed,"scene":scene,"players":players,"link":link},"steps":steps,"trace":trace}})
        }
        other => {
            return Err(Problem::usage("net needs an action")
                .fix(closest(other.unwrap_or(""), &["test", "describe", "replay"])));
        }
    };
    args.end()?;
    let input = task.to_string();
    if input.len() > 256 * 1024 {
        return Err(Problem::usage("the multiplayer test exceeds 256 KiB").fix("split the script into shorter tests"));
    }
    let built = compile::build(context, &target)?;
    let (status, out, errors) = suite::with_input(context, &built, &["--net-test"], "the network test", Some(input))?;
    let answer = suite::said(&out).unwrap_or_default();
    if let Some(fault) = answer["fault"].as_str() {
        return Err(Problem::no(fault));
    }
    if errors.contains("--net-test") && !status.success() {
        return Err(Problem::no("the game cannot run network tests")
            .fix("enable multiplayer and remote in development, implement Multiplayer and start the game with net::run::<State>()"));
    }
    let Some(lines) = answer["text"].as_array().filter(|_| status.success()) else {
        return Err(suite::ended(status, &errors));
    };
    for row in answer["results"].as_array().into_iter().flatten() {
        if let Some(path) = row["shot"].as_str() {
            context.pictures.push(built.root.join(path));
        }
    }
    context.answer(
        lines.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect(),
        &answer,
        "use --all for every peer",
    );
    Ok(())
}

fn link(args: &mut Args) -> Result<Value> {
    let rtt = args.number::<u32>("--rtt-ms")?.unwrap_or(0);
    let up = args.number::<u32>("--up-ms")?.unwrap_or(rtt.div_ceil(2));
    let down = args.number::<u32>("--down-ms")?.unwrap_or(rtt / 2);
    let jitter = args.number::<u32>("--jitter-ms")?.unwrap_or(0);
    if up.max(down).saturating_add(jitter) > 1500 {
        return Err(Problem::usage("a one-way delay plus jitter exceeds 1500 ms").fix("use --loss 1 for an outage"));
    }
    let mut chance = |key| -> Result<f64> {
        let value = args.number::<f64>(key)?.unwrap_or(0.);
        if (0. ..=1.).contains(&value) {
            Ok(value)
        } else {
            Err(Problem::usage(format!("{key} must be between 0 and 1")).fix("use 0.05 for five percent"))
        }
    };
    Ok(json!({"up":up,"down":down,"jitter":jitter,"loss":chance("--loss")?,"duplicate":chance("--duplicate")?}))
}

fn steps(context: &Context, script: &str, trace: &mut Option<Value>) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for line in words::split(script, 1)? {
        let result = action(context, line.words, trace)
            .map_err(|e| Problem { place: format!("line {} in `{}`", line.number, line.text), ..e })?;
        out.extend(result);
    }
    if out.is_empty() || out.len() > 4096 {
        return Err(Problem::usage("net test needs between 1 and 4096 steps")
            .fix("try `agentengine net test \"peer 2 hold right; step 60; net check\"`"));
    }
    Ok(out)
}

const PLAYER: &[&str] = &[
    "hold", "release", "press", "axis", "predict", "leave", "link", "shot", "trace", "state", "stats", "expect",
    "until", "speak", "hears",
];
const ROOM: &[&str] = &["step", "back", "join", "record", "stats", "check"];

fn action(context: &Context, words: Vec<Word>, trace: &mut Option<Value>) -> Result<Option<Value>> {
    let mut words = words.into_iter();
    let mut next =
        || words.next().map(|w| w.text).ok_or_else(|| Problem::usage("missing action").fix("see agentengine help net"));
    let first = next()?;
    let (peer, name) = match first.as_str() {
        "peer" => {
            let id = next()?.parse::<u32>().ok().filter(|&id| id > 0).ok_or_else(|| {
                Problem::usage("peer needs a positive player number").fix("peer 1 is the host, peer 2 the first guest")
            })?;
            (Some(id), next()?)
        }
        "net" => (None, next()?),
        _ => (None, first),
    };
    let options = words.len() > 0;
    let mut args = Args::new(&name, words.collect());
    let verbs = if peer.is_some() { PLAYER } else { ROOM };
    if !verbs.contains(&name.as_str()) {
        if peer.is_none() && PLAYER.contains(&name.as_str()) {
            return Err(Problem::usage(format!("{name} needs a peer")).fix(format!("try peer 2 {name}")));
        }
        return Err(Problem::usage(format!("unknown room action `{name}`")).fix(closest(&name, verbs)));
    }
    let mut data = json!({"do":name});
    if let Some(peer) = peer {
        data["peer"] = peer.into();
    }
    let file = |args: &mut Args, ending: &str| -> Result<Value> {
        let path = context.folder.join(args.need(&format!("a .{ending} file"))?.text);
        if path.exists() || !path.extension().is_some_and(|ext| ext == ending) {
            return Err(
                Problem::usage(format!("cannot write {}", path.display())).fix(format!("choose a new .{ending} file"))
            );
        }
        Ok(json!(path))
    };
    match name.as_str() {
        "hold" | "release" | "press" | "axis" => {
            data["key"] = args.need("a key or binding")?.text.into();
            if name == "axis" {
                let value = args
                    .need("a value")?
                    .text
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| Problem::usage("an axis needs a finite number"))?;
                data["value"] = value.into();
            }
        }
        "step" | "back" => data["count"] = args.count("ticks")?.unwrap_or(1).into(),
        "predict" => {
            data["enabled"] = match args.need("on or off")?.text.as_str() {
                "on" => true.into(),
                "off" => false.into(),
                _ => return Err(Problem::usage("use predict on or predict off")),
            }
        }
        "speak" => {
            data["enabled"] = match args.maybe()?.map(|w| w.text).as_deref() {
                None | Some("on") => true.into(),
                Some("off") => false.into(),
                _ => return Err(Problem::usage("use speak or speak off")),
            }
        }
        "hears" => {
            data["not"] = args.flag("--not").into();
            data["max"] = args.number::<u64>("--max")?.unwrap_or(0).into();
            let speaker = args.need("the number of the player who speaks")?.text.parse::<u32>().ok();
            data["speaker"] = speaker
                .filter(|&id| id > 0)
                .ok_or_else(|| Problem::usage("hears needs a positive player number").fix("try peer 1 hears 2"))?
                .into();
        }
        "link" => data["link"] = link(&mut args)?,
        "join" if options => data["link"] = link(&mut args)?,
        "join" | "check" | "stats" | "leave" => {}
        "state" => data["path"] = json!(args.maybe()?.map(|w| w.text)),
        "record" => data["file"] = file(&mut args, "replay")?,
        "shot" => data["file"] = file(&mut args, "png")?,
        "trace" => {
            if trace.is_some() {
                return Err(
                    Problem::usage("a room test can trace only one guest").fix("run the same seed for the other peer")
                );
            }
            if peer == Some(1) {
                return Err(Problem::usage("peer 1 is the host")
                    .fix("use record FILE.replay for the host or peer 2 trace FILE.net for a guest"));
            }
            *trace = Some(json!({"peer":peer,"file":file(&mut args,"net")?}));
            args.end()?;
            return Ok(None);
        }
        "expect" | "until" => {
            let max = if name == "until" { args.number::<u64>("--max")?.unwrap_or(600) } else { 0 };
            let path = args.need("a state path")?.text;
            let (compare, value) = if let Some(w) = args.maybe()? {
                let op = Compare::read(&w.text)
                    .ok_or_else(|| Problem::usage(format!("unknown comparison {}", w.text)).fix(Compare::WORDS))?;
                let value = if op.is_alone() { String::new() } else { args.need("a value")?.text };
                (w.text, value)
            } else {
                ("==".into(), "true".into())
            };
            data = json!({"do":"expect","peer":peer,"path":path,"compare":compare,"value":value,"max":max});
        }
        _ => unreachable!("only known verbs"),
    }
    args.end()?;
    Ok(Some(data))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selectors_are_explicit_and_commands_are_checked_before_building() {
        let context = Context::new(".".into(), None, std::time::Duration::from_secs(1));
        let parse = |script| steps(&context, script, &mut None);
        let parsed = parse("peer 2 hold right; step 60; peer 2 release right; step 30; net check").unwrap();
        assert_eq!(parsed[0], json!({"do":"hold","peer":2,"key":"right"}));
        assert_eq!(parsed[3]["count"], 30);
        assert_eq!(parsed[4]["do"], "check");
        assert_eq!(parse("peer 3 until hits/1 >= 2 --max 30").unwrap()[0]["max"], 30);
        assert_eq!(parse("peer 2 link --up-ms 50 --loss 1").unwrap()[0]["link"]["up"], 50);
        assert_eq!(parse("peer 2 speak").unwrap()[0], json!({"do":"speak","peer":2,"enabled":true}));
        assert_eq!(parse("peer 2 speak off").unwrap()[0]["enabled"], false);
        assert_eq!(
            parse("peer 3 hears 2 --not --max 40").unwrap()[0],
            json!({"do":"hears","peer":3,"speaker":2,"not":true,"max":40})
        );
        assert_eq!(parse("join --rtt-ms 93").unwrap()[0]["link"]["down"], 46);
        for bad in [
            "hold right",
            "peer 2 step 1",
            "peer 0 leave",
            "net chck",
            "peer 2 link --loss NaN",
            "peer 2 link --rtt-ms 3001",
            "peer 2 trace a.net; peer 3 trace b.net",
            "peer 2 predict maybe",
            "peer 2 speak a.wav",
            "peer 2 hears",
            "peer 2 hears everyone",
            "peer 2 send move",
            "peer 2 axis move NaN",
            "check extra",
            "step -1",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
