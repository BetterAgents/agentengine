//! `agentengine`: make, run, inspect and test games. `agentengine help` explains everything.
mod add;
mod again;
mod ahead;
mod args;
mod bindings;
mod brief;
mod caller;
mod calls;
mod check;
mod clip;
mod closest;
mod compare;
mod compile;
mod cook;
mod critic;
mod digest;
mod doctor;
mod eager;
mod echo;
mod effect;
mod engine;
mod film;
mod first;
mod games;
mod help;
mod kept;
mod kit;
mod kits;
mod launch;
mod mcp;
mod mods;
mod motions;
mod mouths;
mod names;
mod net;
mod new;
mod notes;
mod out;
mod pictures;
mod play;
mod playtest;
mod problem;
mod process;
mod recipe;
mod recipes;
mod reel;
mod rounds;
mod seen;
mod setup;
mod shared;
mod sheets;
mod show;
mod step;
mod suite;
mod sweep;
mod told;
mod tune;
mod turn;
mod voice;
mod watch;
mod wish;
mod words;
mod worktree;

use args::{Args, duration};
use eager::promises;
use launch::Start;
use out::Context;
use problem::{Kind, Problem, Result, closest};
use rounds::{Answer, Round};
use std::path::PathBuf;
use std::process::ExitCode;
use step::Step;
use words::Word;

impl From<agentengine_core::Fault> for Problem {
    fn from(fault: agentengine_core::Fault) -> Self {
        let agentengine_core::Fault { file, line, cause, fix } = fault;
        Self::from(agentengine_remote::Failure { file, line: line.into(), cause, fix })
    }
}

/// Every documented command that is not a step of a script.
const COMMANDS: &[&str] = &[
    "ask", // Searches the rest of this list as well as the source.
    "new", "run", "restart", "do", "try", "check", "cook", "critic", "test", "record", "replay", "compare", "playtest",
    "sweep", "watch", "net", "list", "log", "quit", "kits", "add", "recipes", "turn", "worktree", "doctor", "mcp",
    "hook", "help", "echo", "voice", "mod", "motions", "mouths", "notes", "rounds", "promises", "texts",
];

fn main() -> ExitCode {
    process::keep_pipes();
    let mut own = std::env::args_os().skip(1);
    match own.next().as_deref().and_then(std::ffi::OsStr::to_str) {
        Some(calls::WORK) => return calls::work(own.next().unwrap_or_default().into()),
        Some(eager::WORK) => {
            eager::work(own.next().and_then(|word| word.into_string().ok()));
            return ExitCode::SUCCESS;
        }
        Some(promises::WORK) => {
            promises::work(own.next());
            return ExitCode::SUCCESS;
        }
        Some(effect::WORK) => return effect::work(),
        _ => {}
    }
    let words: Vec<Word> = std::env::args_os().skip(1).map(|word| word.to_string_lossy().as_ref().into()).collect();
    let round = Round::begin();
    // Where the call was, and which, for its line in `rounds`.
    let (mut folder, mut name, mut pictures) = (std::env::current_dir().unwrap_or_default(), String::new(), 0);
    let (mut json, mut serves) = (false, false);
    let result = settings(words, &mut folder).and_then(|(mut context, command, args)| {
        json = context.json;
        name.clone_from(&command);
        if command == "mcp" && args.is_empty() {
            serves = true;
            return mcp::serve(context);
        }
        if command == "turn" {
            // Whatever the command answers is the answer.
            let code = turn::run(&context, args)?;
            round.end(&context.folder, &command, Answer { code, ..Answer::default() });
            std::process::exit(code);
        }
        let result = calls::execute(&mut context, &command, args);
        // `new` moves into the game.
        folder.clone_from(&context.folder);
        pictures = context.pictures.len();
        if !json && context.shots.len() > 1 {
            for note in seen::notes(&context.shots) {
                context.say(&note);
            }
        }
        // Whoever works for a player hears of them at the next answer, and has to ask for nothing.
        if !matches!(command.as_str(), "notes" | "hook" | "version" | "--version")
            && std::env::var_os(agentengine_remote::UNREAD).is_none()
            && let Some(news) = notes::news(&folder)
        {
            out::complain(&news);
        }
        result
    });
    let leave = |problem: Option<&Problem>| {
        // The server tells of each call that it gets.
        if !serves {
            round.end(&folder, &name, Answer { problem, bytes: Some(rounds::said()), pictures, code: 0 });
        }
    };
    let Err(problem) = result else {
        leave(None);
        return ExitCode::SUCCESS;
    };
    if problem.is_told() {
        // The answer is there already.
    } else if json {
        Context::new(PathBuf::new(), None, out::PATIENCE)
            .say(&serde_json::json!({"error": problem.to_value()}).to_string());
    } else {
        out::complain(&problem.to_string());
    }
    leave(Some(&problem));
    ExitCode::from(problem.kind as u8)
}

/// How many of the words are for this program. What follows `--`, or the name of a program after `turn`, belongs to that
/// one: `turn cargo fmt --all`.
fn own(words: &[Word]) -> usize {
    if let Some(dashes) = words.iter().position(|word| !word.quoted && word.text == "--") {
        return dashes;
    }
    let (mut at, mut turn) = (0, false);
    while let Some(word) = words.get(at) {
        match word.text.as_str() {
            "-C" | "--timeout" | "--lines" | "--game" => at += 2,
            option if option.starts_with('-') => at += 1,
            "turn" if !turn => (at, turn) = (at + 1, true),
            _ => break,
        }
    }
    if turn { at.min(words.len()) } else { words.len() }
}

/// Take the options that every command knows, and the name of the command.
/// `place` becomes the folder of the call, also when the rest is wrong.
fn settings(mut words: Vec<Word>, place: &mut PathBuf) -> Result<(Context, String, Vec<Word>)> {
    let others = words.split_off(own(&words));
    let mut args = Args::new("", words);
    let here = std::env::current_dir().map_err(|e| Problem::usage(format!("there is no working folder: {e}")))?;
    let folder = args.text("-C")?.map_or_else(|| here.clone(), |folder| here.join(folder));
    place.clone_from(&folder);
    if !folder.is_dir() {
        return Err(Problem::usage(format!("there is no folder {}", folder.display())));
    }
    let timeout = args.text("--timeout")?.map(|text| duration(&text)).transpose()?;
    let mut context = Context::new(folder, timeout, out::PATIENCE);
    context.waits = true;
    context.json = args.flag("--json");
    let lines = args.number("--lines")?;
    context.most = if args.flag("--all") { usize::MAX } else { lines.unwrap_or(context.most) };
    let game = args.text("--game")?;
    context.game = game.clone().or_else(|| std::env::var("AGENTENGINE_GAME").ok().filter(|name| !name.is_empty()));
    let first = args.next();
    let mut rest = args.left();
    let command = match first {
        None => "help".to_owned(),
        // `agentengine "step 5; state"` can only be a script.
        Some(word) if word.text.contains([' ', ';', '\n']) => {
            rest.insert(0, word);
            "do".to_owned()
        }
        Some(word) => names::meant(&word.text).to_owned(),
    };
    // `quit --all` means the games, and not the lines.
    if command == "quit" && context.most == usize::MAX {
        rest.push("--all".into());
    }
    // `voice --game b.wav` is the sound of a game, and not its name.
    if let Some(sound) = game.filter(|_| command == "voice") {
        rest.extend(["--game".into(), sound.as_str().into()]);
    }
    rest.extend(others);
    Ok((context, command, rest))
}

/// Do what one command says.
pub fn execute(context: &mut Context, command: &str, words: Vec<Word>) -> Result<()> {
    let describes_net = matches!(words.as_slice(), [one] if one.text == "net");
    let mut args = Args::new(command, words);
    if args.flag("--help") || args.flag("-h") {
        return help(context, command);
    }
    match command {
        "help" | "--help" | "-h" => help(context, &args.next().map(|word| word.text).unwrap_or_default()),
        "--version" | "version" => {
            context.say(&format!("agentengine {} ({})", env!("CARGO_PKG_VERSION"), env!("AGENTENGINE_COMMIT")));
            Ok(())
        }
        "new" => {
            let (flat, space) = (args.flag("--flat"), args.flag("--space"));
            let flat = (flat || space).then_some(flat);
            let waits = args.flag("--no-build");
            let mut start = args.text("--start")?;
            if args.flag("--multiplayer") {
                if start.is_some() {
                    return Err(Problem::usage("`--multiplayer` already selects a starting point")
                        .fix("choose either `--start NAME` or `--multiplayer` with optional `--flat`"));
                }
                start = Some(if flat == Some(true) { "beacons-flat" } else { "beacons" }.into());
            }
            let wish = new::Wish {
                flat,
                engine: args.text("--engine")?,
                start,
                style: args.text("--style")?,
                quality: args.text("--quality")?,
                waits,
            };
            let name = args.need("a name")?.text;
            args.end()?;
            new::run(context, &name, &wish)?;
            context.folder.push(name);
            rounds::begin(&context.folder);
            Ok(())
        }
        "ask" => told::ask::run(context, &mut args),
        "kits" => {
            let sheet = args.flag("--sheet");
            let mut words: Vec<String> = args.rest()?.into_iter().map(|word| word.text).collect();
            if !sheet {
                return kits::run(context, &words);
            }
            let file = words.pop_if(|word| word.to_lowercase().ends_with(".png"));
            kits::sheet(context, &words, file.as_deref())
        }
        "recipes" => {
            let words: Vec<String> = args.rest()?.into_iter().map(|word| word.text).collect();
            recipes::run(context, &words)
        }
        "add" => {
            let force = args.flag("--force");
            let preview = args.flag("--preview");
            let patch = args.text("--patch")?;
            let names: Vec<String> = args.rest()?.into_iter().map(|word| word.text).collect();
            add::run(context, &names, force, preview, patch.as_deref())
        }
        "run" => {
            let sheet = step::optional_path(&mut args, "--sheet")?;
            let start = Start::read(&mut args)?;
            let steps = script(context, args.rest()?)?;
            let game = launch::run(context, &start, &steps)?;
            if let Some(file) = sheet {
                play::sheet(context, &game.root, &file)?;
            }
            last(context, &steps, game)?;
            // It builds what is built most often.
            if start.build.is_empty() {
                ahead::begin(&context.folder);
            }
            Ok(())
        }
        "restart" => {
            let mode = effect::Mode::read(&mut args)?;
            let steps = script(context, args.rest()?)?;
            let game = launch::restart(context, &steps, false, mode)?;
            last(context, &steps, game)
        }
        "do" => {
            let sheet = step::optional_path(&mut args, "--sheet")?;
            // Without quotes the other options belong to the step.
            let steps = script(context, args.left())?;
            if steps.is_empty() {
                return Err(Problem::usage("`do` needs steps").fix("such as `agentengine do \"step 60; state\"`"));
            }
            let mut game = play::find(context)?;
            let played = play::run(&mut game, context, &steps);
            if let Some(file) = sheet.filter(|_| played.is_ok() || !context.shots.is_empty()) {
                play::sheet(context, &game.root, &file)?;
            }
            played?;
            last(context, &steps, game)
        }
        "try" => {
            let diff = step::optional_path(&mut args, "--diff")?;
            let steps = script(context, args.left())?;
            play::attempt(&mut play::find(context)?, context, &steps, diff.as_deref())
        }
        "sweep" => sweep::run(context, &mut args),
        "promises" => {
            args.end()?;
            promises::status(context)
        }
        // For `calls::begin`.
        "build" => {
            let target = compile::target(&mut args)?;
            let promises = promises::Build::begin(&context.folder, &target);
            let built = compile::build(context, &target)?;
            if let Some(request) = promises {
                request.start(&built);
            }
            context.answer(vec![format!("{} is built", built.name)], &serde_json::json!({"built": built.name}), "");
            Ok(())
        }
        "check" => {
            let types_only = args.flag("--types");
            let model = args.text("--model")?;
            let graph = args.text("--graph")?;
            let start = Start::read(&mut args)?;
            args.end()?;
            match model {
                Some(_) if types_only => Err(Problem::usage("`--types` and `--model` do not go together")),
                Some(name) => check::model(context, &start, &name, graph.as_deref()),
                None if graph.is_some() => Err(Problem::usage("give `--graph` with `--model`")),
                None => check::run(context, &start, types_only),
            }
        }
        "cook" => cook::run(context, &mut args),
        "echo" => echo::run(context, &mut args),
        "rounds" => rounds::run(context, &mut args),
        "motions" | "mouths" => {
            let words: Vec<_> = args.left().into_iter().map(|word| word.text).collect();
            if command == "motions" { motions::run(context, &words) } else { mouths::run(context, &words) }
        }
        "test" => {
            let jobs = args.number("--jobs")?;
            let start = Start::read(&mut args)?;
            let filter = args.next().map(|word| word.text);
            args.end()?;
            suite::run(context, &start, filter.as_deref(), jobs)
        }
        "critic" => critic::run(context, args),
        "replay" => {
            let effect = args.flag("--effect");
            let target = compile::target(&mut args)?;
            let file = context.folder.join(args.need("a recording")?.text);
            args.end()?;
            let built = compile::build(context, &target)?;
            if effect {
                return effect::retry(context, &built, &file);
            }
            let told = suite::recording(context, &built, &file)?;
            let said = told.text;
            if told.agrees {
                context.answer(
                    vec![format!("the recording agrees: {said}")],
                    &serde_json::json!({"same": true, "said": said}),
                    "",
                );
                Ok(())
            } else {
                let fix = suite::accept(&file.strip_prefix(&context.folder).unwrap_or(&file).display().to_string());
                let problem = Problem::no(format!("the recording does not agree: {said}"));
                Err(if told.unsteady { problem } else { problem.fix(fix) })
            }
        }
        "record" => record(context, args),
        "compare" => {
            let out = args.text("--out")?;
            let (a, b) = (args.need("two files")?.text, args.need("two files")?.text);
            args.end()?;
            compare::run(context, &a, &b, out.as_deref())
        }
        "net" => net::run(context, &mut args),
        "voice" => voice::run(context, &mut args),
        "mod" => mods::run(context, &mut args),
        "describe" if describes_net => net::run(context, &mut Args::new("net", vec!["describe".into()])),
        "playtest" => playtest::run(context, &mut args),
        "watch" => watch::run(context, &mut args),
        "worktree" => {
            let (gone, branch) = (args.flag("--remove"), args.text("--branch")?);
            let with_saves = args.sure("--delete-saves")?;
            if with_saves && !gone {
                return Err(Problem::usage("`--delete-saves` is for `--remove`")
                    .fix("use `agentengine worktree --remove NAME --delete-saves`"));
            }
            if let Some(name) = args.text("--clean")? {
                if gone || branch.is_some() || name.is_empty() {
                    return Err(
                        Problem::usage("`--clean` takes only a name").fix("use `agentengine worktree --clean NAME`")
                    );
                }
                args.end()?;
                return worktree::clean(context, &name);
            }
            if !gone && branch.is_none() && args.is_empty() {
                return worktree::list(context);
            }
            let name = args.need("a name")?.text;
            args.end()?;
            match branch {
                Some(_) if gone => Err(Problem::usage("`--remove` keeps the branch").fix("leave out `--branch`")),
                _ if gone => worktree::remove(context, &name, with_saves),
                branch => worktree::make(context, &name, branch),
            }
        }
        "list" => args.end().and_then(|()| doctor::list(context)),
        "doctor" => args.end().and_then(|()| doctor::doctor(context)),
        "hook" => setup::hook(context, &mut args),
        "quit" => {
            let all = args.flag("--all");
            args.end()?;
            launch::quit(context, all)
        }
        "mcp" => {
            // Without a word more it has begun to serve already.
            let setup = args.flag("--setup");
            args.end()?;
            if setup { setup::run(context) } else { Err(Problem::usage("the server runs in a process of its own")) }
        }
        "texts" => tune::texts::run(context, &mut args),
        "tune" => tune::run(context, args.left()),
        "notes" => notes::run(context, &mut args),
        name if step::NAMES.contains(&name) => {
            let words = args.left();
            if name == "sheet" && sheets::are_pictures(&words) {
                return sheets::run(context, words);
            }
            one(context, name, words)
        }
        name => Err(unknown(name)),
    }
}

/// A script can end with `quit`, which means the game that it has played, whoever else runs one here. After a step that
/// failed the game stays, so that somebody can look at it.
fn last(context: &mut Context, steps: &[Step], game: games::Game) -> Result<()> {
    if steps.last().is_some_and(Step::quits) { launch::finish(context, game) } else { Ok(()) }
}

/// There is no such command. The whole list is in `help`, so the advice has only what is near.
fn unknown(name: &str) -> Problem {
    let known: Vec<&str> = COMMANDS.iter().chain(step::NAMES).copied().collect();
    let near = closest(name, &known);
    let advice = match names::otherwise(name) {
        Some(advice) => advice.to_owned(),
        None if near.starts_with("use one of") => format!(
            "`agentengine help` shows all. For a command of the game it is `send {name}`, for a verb of its own \
             `call {name}`"
        ),
        None => near,
    };
    Problem::usage(format!("there is no command `{name}`")).fix(advice)
}

/// A step as a command of its own.
fn one(context: &mut Context, name: &str, words: Vec<Word>) -> Result<()> {
    let text = [name].into_iter().chain(words.iter().map(|word| word.text.as_str())).collect::<Vec<_>>().join(" ");
    let action = step::action(name, words, 1)?;
    match play::find(context) {
        Ok(mut game) => {
            let asked = about(&action);
            let done = play::run(&mut game, context, &[Step { line: 1, text, action, most: None }]);
            // A game knows its own types and those that most games call, the source has all of them.
            match (done, asked) {
                (Err(problem), Some(name))
                    if ["there is no type", "has no part"].iter().any(|what| problem.cause.contains(what)) =>
                {
                    told::beside(context, &name)
                }
                (done, _) => done,
            }
        }
        // Then its last words are what is left of the game.
        Err(problem) if matches!(action, step::Action::Log { .. }) && problem.kind == Kind::NoGame => {
            Err(games::epilogue(&context.folder, problem))
        }
        // The source tells most of it. It is no answer to somebody who has several games.
        Err(problem) if problem.kind == Kind::NoGame && context.game.is_none() => match about(&action) {
            Some(name) if games::all(&context.folder).0.is_empty() => told::run(context, &name),
            _ => Err(problem),
        },
        Err(problem) => Err(problem),
    }
}

/// The name that a `describe` asks for.
fn about(action: &step::Action) -> Option<String> {
    match action {
        step::Action::Call { verb, args } if *verb == "describe" => args["about"].as_str().map(str::to_owned),
        _ => None,
    }
}

/// `record FILE SCRIPT`, `record --again [FILE ..]`, or one of the steps `record start` and `record stop`.
fn record(context: &mut Context, mut args: Args) -> Result<()> {
    if args.flag("--again") {
        let target = compile::target(&mut args)?;
        let files: Vec<String> = args.rest()?.into_iter().map(|word| word.text).collect();
        return again::run(context, &target, &files);
    }
    let (replace, won, scene) = (args.flag("--replace"), args.flag("--won"), args.text("--scene")?);
    let mut words = args.rest()?;
    if words.first().is_some_and(|word| word.text == "start" || word.text == "stop") {
        words.extend(replace.then(|| "--replace".into()));
        words.extend(won.then(|| "--won".into()));
        return one(context, "record", words);
    }
    if words.len() < 2 {
        return Err(
            Problem::usage("`record` needs a file and a script, or start or stop").fix("see `agentengine help record`")
        );
    }
    let file = words.remove(0);
    let start = ["start".into(), file].into_iter().chain(replace.then(|| "--replace".into()));
    let start = step::action("record", start.collect(), 1)?;
    let stop = ["stop".into()].into_iter().chain(won.then(|| "--won".into()));
    let stop = step::action("record", stop.collect(), 1)?;
    let (options, steps) = with_options(context, words)?;
    let scene = scene.map(|name| step::action("scene", vec![name.as_str().into()], 1)).transpose()?;
    let step = |text: &str, action| Step { line: 1, text: text.into(), action, most: None };
    let (start, stop) = (step("record start", start), step("record stop", stop));
    let first = scene.map(|scene| step("scene", scene)).into_iter().chain([start]).collect::<Vec<_>>();
    if options.is_empty() {
        return play::recorded(&mut play::find(context)?, context, &first, &steps, stop);
    }
    // A script that says how its game starts gets such a game, as in `test`.
    let built = compile::build(context, &[])?;
    // Without a window it is held at its first tick.
    let options: Vec<String> =
        ["--headless".into()].into_iter().chain(options.into_iter().map(|word| word.text)).collect();
    let mut game = launch::aside(context, &built, &options, Some(&steps))?;
    // The recording belongs to the project and not to the folder of this game, which is removed.
    game.game.root = built.root.clone();
    play::recorded(&mut game.game, context, &first, &steps, stop)
}

/// The steps in some words: a script, the name of a file with one, or `-` for stdin.
pub fn script(context: &Context, words: Vec<Word>) -> Result<Vec<Step>> {
    let (options, steps) = with_options(context, words)?;
    if options.is_empty() {
        return Ok(steps);
    }
    Err(Problem::usage("`start` is only for files that `test` runs, and for `record`")
        .fix("give these options to `run`"))
}

/// The same, and what its line `start` says of the game.
fn with_options(context: &Context, words: Vec<Word>) -> Result<(Vec<Word>, Vec<Step>)> {
    suite::read_script(&text(context, &words)?)
}

fn text(context: &Context, words: &[Word]) -> Result<String> {
    Ok(match words {
        [one] if one.text == "-" => {
            std::io::read_to_string(std::io::stdin()).map_err(|e| Problem::usage(format!("stdin: {e}")))?
        }
        [one] if !one.text.contains([';', '\n']) && context.folder.join(&one.text).is_file() => {
            let file = context.folder.join(&one.text);
            std::fs::read_to_string(&file).map_err(|e| Problem::file(&file, &e))?
        }
        // `do step 60` lacks its quotes, and `do "step 60" shot` has one step in each word.
        words => {
            let apart = words.iter().any(|word| word.text.contains([' ', ';', '\n']));
            words.iter().map(|word| word.text.as_str()).collect::<Vec<_>>().join(if apart { "\n" } else { " " })
        }
    })
}

fn help(context: &mut Context, name: &str) -> Result<()> {
    if name.is_empty() || name == "help" {
        context.say(help::ALL);
        return Ok(());
    }
    let name = names::meant(name);
    if let Some(text) = help::about(name) {
        context.say(text);
        return Ok(());
    }
    // Small ones have only their line on the page.
    let lines: Vec<&str> =
        help::ALL.lines().filter(|line| line.split([' ', ',', '|']).any(|word| word == name)).collect();
    if lines.is_empty() {
        return Err(unknown(name));
    }
    context.say(&lines.join("\n"));
    Ok(())
}

#[test]
fn the_sound_of_a_game_reaches_voice_and_its_name_the_others() {
    let read = |line: &str| {
        let (context, _, rest) = settings(line.split(' ').map(Into::into).collect(), &mut PathBuf::new()).unwrap();
        (context.game, rest.into_iter().map(|word| word.text).collect::<Vec<_>>().join(" "))
    };
    assert_eq!(read("voice --from a.wav --game b.wav").1, "--from a.wav --game b.wav");
    assert_eq!(read("state ball --game hop"), (Some("hop".into()), "ball".into()));
}

#[test]
fn a_graph_check_needs_the_model_it_will_fit() {
    let mut context = Context::new(PathBuf::new(), None, out::PATIENCE);
    let problem = execute(&mut context, "check", vec!["--graph".into(), "walk".into()]).unwrap_err();
    assert_eq!(problem.kind, Kind::Usage);
    assert!(problem.cause.contains("--graph") && problem.cause.contains("--model"));
}

#[test]
fn mod_says_what_it_can_do() {
    let mut context = Context::new(PathBuf::new(), None, out::PATIENCE);
    for (words, fix) in
        [(&[][..], "use one of: new, api, list, check, test, pack"), (&["nwe"][..], "did you mean `new`?")]
    {
        let problem = execute(&mut context, "mod", words.iter().map(|word| Word::from(*word)).collect()).unwrap_err();
        assert_eq!((problem.kind, problem.fix.as_str()), (Kind::Usage, fix));
    }
}
