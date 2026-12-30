//! Surface functions of mods. What is wrong in one is found before any card sees it.
use super::*;
use crate::picture::{Pixels, Shot};
use std::time::{Duration, Instant};

/// A box from above. Without its function it is red.
const SCENE: &str = "\
[entities.sky]
sky = { mood = \"studio\", glow = 0, shadows = false }
[entities.eye]
at = [0, 10, 0]
transform.rotation = [-90, 0, 0]
camera.ortho = 4
[entities.box]
mesh.box.size = [3, 1, 3]
material = { color = '#c02020', shader = 'lava' }
";
const GREEN: &str = "//! numbers green=1
fn surface(at: Point) -> Look {
    var look = plain(at);
    look.color = vec3f(0.0, at.my.green, 0.0);
    return look;
}";
const PLAIN: &str = "fn surface(at: Point) -> Look { return plain(at); }";

/// A game with these shaders of its own, by their names.
fn game(shaders: &[(&str, &str)]) -> Result<tempfile::TempDir> {
    let root = tempdir()?;
    stock(root.path());
    write(root.path(), "assets/scenes/main.toml", SCENE);
    shaders.iter().for_each(|(name, text)| write(root.path(), &format!("shaders/{name}.wgsl"), text));
    Ok(root)
}
fn open(root: &Path, names: &[&str]) -> Result<Play<Sample>> {
    Play::with_mods(root, 1, None, &selected(names))
}
fn functions(play: &Play<Sample>) -> std::sync::Arc<crate::functions::Functions> {
    play.host.composer.library.functions()
}
fn names(play: &Play<Sample>) -> Vec<String> {
    functions(play).all().iter().map(|function| function.name().to_owned()).collect()
}
fn view(play: &mut Play<Sample>) -> Result<Pixels> {
    play.step(1).host.take(&Shot { grain: false, ..Shot::new([64, 64]) })
}

#[test]
fn what_a_mod_cannot_have_is_refused_with_its_place() -> Result<()> {
    let root = game(&[("lava", GREEN), ("glow", "//! pass=opaque\nfn vs() {}")])?;
    let root = root.path();
    let folder = install(root, "lamps", "");
    let long = format!("{PLAIN}\n// {}", "x".repeat(16 << 10));
    let looped = "fn surface(at: Point) -> Look {\n    loop { break; }\n    return plain(at);\n}";
    let letters = "1 to 64 small letters";
    for (path, text, place, cause, fix) in [
        ("lava.wgsl", PLAIN, "lava.wgsl: ", "only as shaders/NAME.wgsl", "move it there"),
        ("shaders/a/lava.wgsl", PLAIN, "shaders/a/lava.wgsl: ", "only as shaders/NAME.wgsl", "move it there"),
        ("shaders/Fire.wgsl", PLAIN, "shaders/Fire.wgsl: ", letters, "rename the file"),
        ("shaders/2d.wgsl", PLAIN, "shaders/2d.wgsl: ", letters, "rename the file"),
        ("shaders/fire.add.wgsl", PLAIN, "shaders/fire.add.wgsl: ", letters, "rename the file"),
        ("shaders/fire.wgsl", long.as_str(), "shaders/fire.wgsl: ", "at most 16384", "shorten it"),
        ("shaders/fire.wgsl", looped, "shaders/fire.wgsl:2: ", "a loop", "write its rounds out"),
        ("shaders/fire.wgsl", "//! pass=opaque", "shaders/fire.wgsl:1: ", "a whole shader", "fn surface"),
        ("shaders/soft.wgsl", PLAIN, "shaders/soft.wgsl: ", "a shader of the engine", "another name"),
        // Only beside this game.
        ("shaders/glow.wgsl", PLAIN, "mods/lamps/shaders/glow.wgsl: ", "the game has another", "another name"),
        ("shaders/lava.wgsl", PLAIN, "mods/lamps/shaders/lava.wgsl:1: ", "the game has the number", "add `green=1`"),
    ] {
        write(&folder, path, text);
        let fault = text_failure(open(root, &["lamps"]));
        assert!([place, cause, fix].iter().all(|part| fault.contains(part)), "{path}: {fault}");
        let packed = pack(&folder, &root.join("lamps.mod"));
        assert_eq!(packed.is_ok(), cause.contains("the game"), "{path}: {packed:?}");
        fs::remove_file(folder.join(path))?;
    }
    (0..9).for_each(|i| write(&folder, &format!("shaders/f{i}.wgsl"), PLAIN));
    assert!(text_failure(open(root, &["lamps"])).contains("9 surface functions, a mod has at most 8"));
    fs::remove_file(folder.join("shaders/f8.wgsl"))?;
    open(root, &["lamps"]).map(drop)
}

#[test]
fn a_function_has_to_fit_the_includes_of_the_game() -> Result<()> {
    let noise = agentengine_gpu::library("include/noise.wgsl").unwrap();
    let noise = format!("{noise}\nfn dapple(x: f32) -> f32 {{ return x; }}\n");
    let root = game(&[("include/noise", &noise)])?;
    let folder = install(root.path(), "lamps", "");
    write(&folder, "shaders/lava.wgsl", PLAIN);
    open(root.path(), &["lamps"])?;
    write(&folder, "shaders/lava.wgsl", format!("{PLAIN}\nfn dapple(x: f32) -> f32 {{ return x; }}"));
    assert!(text_failure(open(root.path(), &["lamps"])).contains("mods/lamps/shaders/lava.wgsl"));
    Ok(())
}

#[test]
fn what_has_no_room_is_off_alone_and_the_page_says_so() -> Result<()> {
    let root = game(&[])?;
    let root = root.path();
    (0..14).for_each(|i| write(root, &format!("shaders/f{i:02}.wgsl"), PLAIN));
    write(&install(root, "rocks", ""), "shaders/slate.wgsl", PLAIN);
    let lamps = install(root, "lamps", "");
    ["a", "b", "c", "d", "e", "f", "g", "lava"]
        .iter()
        .for_each(|name| write(&lamps, &format!("shaders/{name}.wgsl"), PLAIN));
    // It takes the place of one of the game, so it needs none.
    write(&install(root, "swap", ""), "shaders/f03.wgsl", GREEN);
    let play = open(root, &["rocks", "lamps", "swap"])?;
    let mut all: Vec<_> = (0..14).map(|i| format!("f{i:02}")).collect();
    all.extend(["slate", "a"].map(String::from));
    assert_eq!(names(&play), all);
    assert_eq!(functions(&play).all()[3].numbers().len(), 1);
    assert_eq!(play.file_mods().len(), 3);

    let cause = "`lamps` has no room for its surfaces `b`, `c`, `d`, `e`, `f`, `g`, `lava`, so they show a plain color";
    let fix = "switch off a mod with surfaces: `rocks` has 1)";
    // The scene names one of them, and still it is told once.
    let told = play.log();
    let lines: Vec<_> = told.iter().filter(|line| line.contains("no room")).collect();
    assert!(matches!(lines[..], [line] if line.contains(cause) && line.contains(fix)), "{told:?}");
    let faults = |play: &Play<Sample>| {
        let all = play.host.session.mods.borrow_mut().list();
        all.into_iter().map(|one| (one.name, one.fault)).collect::<BTreeMap<_, _>>()
    };
    let page = faults(&play);
    assert!(page["lamps"].starts_with(cause) && page["lamps"].ends_with(fix), "{page:?}");
    assert!(page["rocks"].is_empty() && page["swap"].is_empty(), "{page:?}");
    // The next start is another one.
    play.host.session.mods.borrow_mut().choose(&["lamps".into(), "swap".into()])?;
    assert!(faults(&play)["lamps"].is_empty());
    let play = open(root, &["lamps", "swap"])?;
    assert!(
        names(&play).len() == 16 && faults(&play)["lamps"].contains("nothing has to be done"),
        "{:?}",
        faults(&play)
    );
    Ok(())
}

#[test]
fn the_last_mod_gives_the_function_of_a_name() -> Result<()> {
    let root = game(&[("lava", GREEN), ("moss", PLAIN)])?;
    let root = root.path();
    write(&install(root, "one", ""), "shaders/lava.wgsl", PLAIN.replace("fn", "//! numbers green=3\nfn"));
    write(&install(root, "two", ""), "shaders/lava.wgsl", GREEN);
    for (order, usual) in [(["one", "two"], 1.), (["two", "one"], 3.)] {
        let play = open(root, &order)?;
        assert_eq!(names(&play), ["lava", "moss"]);
        assert_eq!(functions(&play).get("lava").unwrap().numbers(), [("green".to_owned(), usual)]);
        let hint = format!("`{}` overrides `{}`", order[1], order[0]);
        let told = play.log();
        assert!(told.iter().any(|line| line.contains(&hint) && line.contains("shaders/lava.wgsl")), "{told:?}");
    }
    // Without the files of the mods there are none of their functions.
    assert_eq!(functions(&open(root, &[])?).get("lava").unwrap().numbers(), [("green".to_owned(), 1.)]);
    Ok(())
}

/// The materials and scenes of the first mod set its numbers, so without them the set would fail at a file of that mod.
#[test]
fn a_mod_needs_the_numbers_of_the_mod_that_it_replaces() -> Result<()> {
    let root = game(&[("lava", GREEN)])?;
    let root = root.path();
    let (one, two) = (install(root, "one", ""), install(root, "two", ""));
    write(&one, "shaders/moss.wgsl", format!("//! numbers wet=1\n{PLAIN}"));
    write(&one, "materials/moss.toml", "shader = 'moss'\nnumbers = { wet = 2 }");
    write(&two, "shaders/moss.wgsl", PLAIN);
    for good in [&["one"][..], &["two"], &["two", "one"]] {
        open(root, good)?;
    }
    let refused = |number: &str, file: &str| {
        let fault = text_failure(open(root, &["one", "two"]));
        let place = format!("mods/two/shaders/{file}.wgsl:1: `{file}` of `one` has the number `{number}`");
        let fix = format!("add `{number}=1` to its first line, `//! numbers ..`, or switch off one of the two mods");
        assert!(fault.contains(&place) && fault.contains(&fix), "{fault}");
    };
    refused("wet", "moss");
    write(&two, "shaders/moss.wgsl", format!("//! numbers dry=1 wet=3\n{PLAIN}"));
    open(root, &["one", "two"])?;
    // The same for a number that the first one adds to a function of the game.
    write(&one, "shaders/lava.wgsl", GREEN.replace("green=1", "heat=1 green=1"));
    write(&two, "shaders/lava.wgsl", GREEN);
    refused("heat", "lava");
    Ok(())
}

#[test]
fn it_is_drawn_like_one_of_the_game_and_an_edit_shows_after_a_reload() -> Result<()> {
    let stock = view(&mut open(game(&[("lava", GREEN)])?.path(), &[])?)?;
    let root = game(&[])?;
    let root = root.path();
    let folder = install(root, "lamps", "");
    write(&folder, "shaders/lava.wgsl", GREEN);
    assert!(view(&mut open(root, &[])?)?.mismatches(&stock)? > 0);
    let mut play = open(root, &["lamps"])?;
    assert_eq!(view(&mut play)?.mismatches(&stock)?, 0);

    // A mistake changes nothing.
    let known = functions(&play);
    write(&folder, "shaders/lava.wgsl", GREEN.replace("at.my.green", "at.my.gren"));
    let faults = play.host.session.reload_scenes().unwrap_err();
    assert!(faults[0].file.ends_with("shaders/lava.wgsl") && faults[0].line == 4, "{faults:?}");
    assert!(!play.host.reload().is_empty());
    assert_eq!(functions(&play).all(), known.all());
    assert_eq!(view(&mut play)?.mismatches(&stock)?, 0);

    // A new one compiles, so the game that runs waits for whoever asks.
    write(&folder, "shaders/lava.wgsl", GREEN.replace("0.0, at.my.green", "at.my.green, 0.0"));
    play.host.session.reload_scenes().unwrap();
    assert_eq!(view(&mut play)?.mismatches(&stock)?, 0);
    assert_eq!(play.host.reload(), []);
    let edited = view(&mut play)?;
    assert!(edited.mismatches(&stock)? > 0);

    // A pack is the same as its folder.
    let identity = pack(&folder, &root.join("lamps.mod"))?;
    fs::remove_dir_all(&folder)?;
    fs::rename(root.join("lamps.mod"), root.join("mods/lamps.mod"))?;
    let mut packed = open(root, &["lamps"])?;
    assert_eq!(packed.file_mods(), [identity]);
    assert_eq!(view(&mut packed)?.mismatches(&edited)?, 0);
    Ok(())
}

#[test]
fn a_copy_of_the_game_has_its_functions_whatever_the_files_say_by_now() -> Result<()> {
    let root = game(&[("moss", PLAIN)])?;
    write(&install(root.path(), "lamps", ""), "shaders/lava.wgsl", GREEN);
    let play = open(root.path(), &["lamps"])?;
    let known = functions(&play);
    write(root.path(), "shaders/moss.wgsl", "fn surface(");
    let copy = play.host.session.base().for_copy();
    assert!(!copy.library.same_shelf(&play.host.composer.library));
    assert!(std::sync::Arc::ptr_eq(&copy.library.functions(), &known));
    assert!(copy.library.stock_functions().get("moss").is_some());
    Ok(())
}

/// Words of a good text removed, doubled, swapped, copied, replaced and put into brackets.
fn change(text: &str, draw: &mut Draw) -> String {
    const OTHER: [&str; 16] =
        ["(", ")", "{", "}", ";", ",", "-", "/", "0", "4294967296", "1e38", "array", "vec3f", "loop", "at", "surface"];
    let mut words = Vec::new();
    for part in text.split_inclusive(|c: char| !c.is_ascii_alphanumeric()) {
        let is_word = part.ends_with(|c: char| c.is_ascii_alphanumeric());
        let (word, end) = part.split_at(part.len() - usize::from(!is_word));
        words.extend([word, end].into_iter().filter(|word| !word.is_empty()));
    }
    for _ in 0..1 + draw.next() % 4 {
        let from = draw.next() % words.len();
        let to = (from + 1 + draw.next() % 12).min(words.len());
        let some = words[from..to].to_vec();
        match draw.next() % 6 {
            0 if words.len() > 24 => drop(words.drain(from..to)),
            1 => drop(words.splice(from..from, some.repeat(1 + draw.next() % 8))),
            2 => words.swap(from, to - 1),
            3 => {
                let at = draw.next() % words.len();
                words.splice(at..at, some);
            }
            4 => words[from] = draw.of(&OTHER),
            _ => {
                let deep = 1 + draw.next() % 8;
                words.splice(to..to, vec![")"; deep]);
                words.splice(from..from, vec!["("; deep]);
            }
        }
    }
    words.concat()
}

/// Nothing here grows over a few KiB, so the limits of the reader hold the memory. The answer has how many were taken and
/// refused, and the longest time for one.
fn change_texts(mut goes_on: impl FnMut(u64) -> bool) -> (u64, u64, Duration) {
    let table = "const TABLE = array<vec3f, 3>(vec3f(1.0), vec3f(0.5, 0.2, 0.1), vec3f());
fn pick(at: vec3f, i: u32) -> vec3f { if i > 2u { return at; } return TABLE[i] * at; }
fn surface(at: Point) -> Look {
    var look = plain(at);
    let high = hills3(at.place / 2.0 + vec3f(0.0, at.time * 0.1, 0.0), 64);
    switch u32(high * 4.0) { case 1u, 2u: { look.color = pick(at.color, 1u); } default: { look.light *= high; } }
    look.roughness = mix(0.9, 0.4, smoothstep(0.3, 0.6, high));
    return look;
}";
    let (mut draw, mut taken, mut refused, mut slowest) = (Draw(77_013), 0, 0, Duration::ZERO);
    while goes_on(taken + refused) {
        let text = change([GREEN, table][draw.next() % 2], &mut draw);
        let read = || {
            let start = Instant::now();
            (crate::mods::surfaces::one("shaders/lava.wgsl", &text), start.elapsed())
        };
        let (answer, took) = read();
        match answer {
            Ok(_) => taken += 1,
            Err(fault) => {
                assert!(fault.file == "shaders/lava.wgsl" && !fault.cause.is_empty(), "{fault}\n{text}");
                refused += 1;
            }
        }
        // A slow text is slow twice. Once can also be another program that had the processor.
        if took > slowest {
            slowest = slowest.max(took.min(read().1));
        }
    }
    assert!(taken > 0 && refused > 0, "taken {taken}, refused {refused}");
    (taken, refused, slowest)
}

#[test]
fn changed_texts_are_taken_or_refused() {
    change_texts(|count| count < 1024);
}

#[test]
#[ignore = "ten minutes of changed surface functions in a long turn"]
fn changed_texts_for_ten_minutes() {
    let start = Instant::now();
    let seconds = std::env::var("AE_SECONDS").ok().and_then(|n| n.parse().ok()).unwrap_or(600);
    let (taken, refused, slowest) = change_texts(|_| start.elapsed().as_secs() < seconds);
    println!("Took {taken} changed texts and refused {refused} in {seconds} seconds, the slowest in {slowest:?}");
    assert!(slowest < Duration::from_secs(1), "{slowest:?}");
}
