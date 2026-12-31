//! What a mod with code asks for, and its file in a folder and in a pack.
use super::*;

const EMPTY: &[u8] = b"\0asm\x01\0\0\0";

fn with_code(root: &Path, extra: &str) -> PathBuf {
    let folder = install(root, "lamps", &format!("[code]\nfile = 'mod.wasm'\n{extra}"));
    write(&folder, "mod.wasm", EMPTY);
    write(&folder, "scenes/main.add.toml", "entities.pen.ink.amount = 13");
    folder
}

#[test]
fn a_pack_with_code_has_it_apart_from_the_files() -> Result<()> {
    let root = tempdir()?;
    let folder = with_code(root.path(), "reads = ['points']\nevery = 3");
    let place = root.path().join("lamps.mod");
    let identity = pack(&folder, &place)?;
    let bytes = fs::read(&place)?;
    assert_eq!(&bytes[..5], b"AMOD2");
    let opened = package::from_bytes(bytes.clone(), true)?;
    assert_eq!(opened.identity, identity);
    assert_eq!(*opened.code.unwrap()?.0, *EMPTY);
    let code = opened.manifest.code.unwrap();
    assert_eq!((code.reads, code.every), (vec!["points".to_owned()], 3));
    assert_eq!(package::inspect(&place, "lamps")?.name, "lamps");
    // The files of a mod are the same ones with other code.
    write(&folder, "mod.wasm", [EMPTY, &[0, 1, 0]].concat());
    assert_eq!(pack(&folder, &place)?, identity);

    for end in 0..bytes.len() {
        assert!(package::from_bytes(bytes[..end].to_vec(), true).is_err(), "cut at {end}");
    }
    for at in (5..17).step_by(4) {
        for size in [0, 1, u32::MAX] {
            let mut wrong = bytes.clone();
            wrong[at..at + 4].copy_from_slice(&size.to_le_bytes());
            assert!(package::from_bytes(wrong, true).is_err(), "length {size} at {at}");
        }
    }
    // Neither kind of pack can say that it is the other one.
    let mut wrong = bytes;
    wrong[4] = b'1';
    assert!(package::from_bytes(wrong, true).is_err());
    Ok(())
}

#[test]
fn the_files_of_a_mod_work_without_its_code() -> Result<()> {
    let root = tempdir()?;
    let folder = with_code(root.path(), "");
    fs::remove_file(folder.join("mod.wasm"))?;
    let opened = package::open(&folder, root.path(), true)?;
    let fault = opened.code.unwrap().err().unwrap().to_string();
    assert!(fault.contains("mod.wasm") && fault.contains("wasm32-unknown-unknown"), "{fault}");
    assert!(pack(&folder, &root.path().join("lamps.mod")).is_err(), "a pack is whole");
    write(&folder, "mod.wasm", "(module)");
    let opened = package::open(&folder, root.path(), true)?;
    assert!(opened.code.unwrap().err().unwrap().to_string().contains("expected a WebAssembly module"));
    Ok(())
}

/// The warning for formats that nobody reads is about files of the game, and not about what the code is made of.
#[test]
fn a_mod_brings_code_and_a_font() -> Result<()> {
    let root = tempdir()?;
    let folder = with_code(root.path(), "");
    write(&folder, "fonts/title.ttf", include_bytes!("../../../../canvas/fonts/space-grotesk.ttf"));
    for source in ["Cargo.toml", "Cargo.lock", "src/lib.rs", "src/notes.mp3", "target/release/lamps.wasm"] {
        write(&folder, source, "no file of the game");
    }
    let both = Mods { code: true, ..allow() };
    let resolve = |choice: Choice, permissions| {
        Selection { active: vec![choice] }.resolve(root.path(), None, "sample", permissions)
    };
    let layers = resolve(Choice::with_code("lamps"), both)?;
    assert!(layers.hints.is_empty(), "{:?}", layers.hints);
    assert_eq!((layers.layers[0].assets.list(Kind::Font, "").len(), layers.with_code().count()), (1, 1));

    write(&folder, "hum.mp3", "unread");
    let layers = resolve(Choice::with_code("lamps"), both)?;
    let [hint] = &layers.hints[..] else { panic!("{:?}", layers.hints) };
    assert_eq!(hint.file, "hum.mp3");
    let layers = resolve(Choice::with_code("lamps"), Mods { files: false, ..both })?;
    assert!(layers.hints.is_empty() && layers.layers[0].assets.is_empty(), "{:?}", layers.hints);

    let place = root.path().join("lamps.mod");
    pack(&folder, &place)?;
    for wanted in [true, false] {
        let opened = package::from_bytes(fs::read(&place)?, wanted)?;
        assert_eq!(opened.assets.list(Kind::Font, "").len(), usize::from(wanted));
        assert_eq!(*opened.code.unwrap()?.0, *EMPTY);
    }
    Ok(())
}

#[test]
fn a_declaration_of_code_is_checked() {
    let long = format!("reads = ['{}']", "a".repeat(513));
    let many = format!("sends = [{}]", (0..257).map(|at| format!("'a{at}',")).collect::<String>());
    let deep = format!("\n[settings]\na = {}1{}", "[".repeat(18), "]".repeat(18));
    let cases = [
        ("", None),
        ("does = ['play', 'tell']\n[settings]\ncount = 40\nnames = ['a', 'b']", None),
        ("every = 0", Some("at least one tick")),
        ("raeds = ['a']", Some("raeds")),
        ("reads = ['a', 'a']", Some("different")),
        ("reads = ['']", Some("different")),
        ("answers = [\"a\\u001b[2J\"]", Some("visible")),
        (&long, Some("512")),
        (&many, Some("256")),
        (&deep, Some("16 levels")),
        ("reads = ['a*b*c*d*/a*b*c*d*']", None),
        ("reads = ['b', 'a/a*b*c*d*e*']", Some("more than 4 `*`")),
    ];
    for (extra, wrong) in cases {
        let text = declaration("lamps", &format!("[code]\nfile = 'mod.wasm'\n{extra}"));
        match (Manifest::parse(&text), wrong) {
            (Ok(_), None) => {}
            (Err(fault), Some(wrong)) => assert!(fault.to_string().contains(wrong), "{extra}: {fault}"),
            (other, _) => panic!("{extra}: {other:?}"),
        }
    }
    for file in ["mod.txt", "../mod.wasm", "a/mod.wasm", ".wasm", "a\\\\mod.wasm", "con.wasm", ""] {
        let text = declaration("lamps", &format!("[code]\nfile = \"{file}\""));
        assert!(Manifest::parse(&text).is_err(), "{file}");
    }
}
