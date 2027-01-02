use super::*;
use tempfile::TempDir;

fn game(source: &str) -> TempDir {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::create_dir(dir.join("src")).unwrap();
    fs::write(dir.join("Cargo.toml"), "").unwrap();
    fs::write(dir.join(STATE), source).unwrap();
    root
}

#[test]
fn lift_only_display_literals_and_keep_paths_and_language() {
    let source = r##"
impl Game for State {
    fn settings(s: &mut Settings) { s.title = "Game".into(); }
    fn language(&self) -> &str { "de" }
    fn ui(&self, page: &mut Ui, send: &mut Vec<Command>) {
        page.id("x").primary().button("Nächste");
        page.heading(r#"A "quote""#);
        page.heading("A quote!");
        page.button("Nächste");
        page.label(format!("number {}", 2));
        other.button("Other");
    }
    fn draw(&self, frame: &mut Frame) { frame.text("go\nnow", at, size, color); }
}"##;
    let root = game(source);
    let (_, lift) = plan(root.path()).unwrap();
    let after = &lift.changes[STATE].1;
    parse(STATE, after).unwrap();
    assert_eq!(lift.count, 4);
    assert_eq!(lift.dynamic.len(), 1);
    assert!(after.lines().nth(lift.dynamic[0] - 1).unwrap().contains("page.label(format!"));
    assert!(after.contains("TEXTS.register(s);"));
    assert_eq!(after.matches("fn language(").count(), 1);
    assert!(
        after
            .contains(r#"page.id("x").primary().default_id("Nächste").button(TEXTS.text(self.language(), "n_chste"))"#)
    );
    assert!(after.contains(r#"other.button("Other")"#));
    assert!(after.contains(r#"frame.text(&TEXTS.text(self.language(), "go_now")"#));
    let table: toml::Table = toml::from_str(&lift.changes[ENGLISH].1).unwrap();
    assert_eq!(table["a_quote"].as_str(), Some("A \"quote\""));
    assert_eq!(table["a_quote_2"].as_str(), Some("A quote!"));
    assert_eq!(table["go_now"].as_str(), Some("go\nnow"));
}

#[test]
fn both_templates_and_an_undo_after_a_bad_build() {
    for text in [
        include_str!("../../../../templates/flat/src/state.rs"),
        include_str!("../../../../templates/space/src/state.rs"),
    ] {
        let root = game(text);
        let (_, lift) = plan(root.path()).unwrap();
        assert_eq!(lift.count, 6);
        let code = &lift.changes[STATE].1;
        parse(STATE, code).unwrap();
        assert!(code.contains(r#"default_id("Menu").modal(TEXTS.text(self.language(), "menu")"#));
        assert!(code.contains("fn language(&self)"));
        let problem = patch::apply(root.path(), &lift.changes, "texts", || Err(Problem::no("bad build"))).unwrap_err();
        assert!(problem.fix.contains("undone"), "{problem}");
        assert_eq!(fs::read_to_string(root.path().join(STATE)).unwrap(), text);
        assert!(!root.path().join(ENGLISH).exists());
    }
}

#[test]
fn count_literal_keys_from_code_scenes_and_dialogue() {
    let root = game(
        r#"fn show() { TEXTS.text(lang, "go"); TEXTS.plural(lang, "coins", 3); TEXTS.render(lang, "name", None, &[]); TEXTS.line(lang, "$salute"); }"#,
    );
    let dir = root.path();
    fs::create_dir_all(dir.join("assets/texts")).unwrap();
    fs::create_dir(dir.join("assets/dialogues")).unwrap();
    let en = "go = 'Go'\nsalute = 'Hi'\nname = 'Name'\ncoins = {other = 'coins'}\nhello = 'Hello'\nyes = 'Yes'\nstale = 'Old'\n";
    fs::write(dir.join(ENGLISH), en).unwrap();
    fs::write(dir.join("assets/texts/de.toml"), "go = 'Los'").unwrap();
    fs::write(dir.join("assets/intro.toml"), "[[beat]]\nsay = '$hello'").unwrap();
    fs::write(dir.join("assets/dialogues/talk.txt"), "ada: $question\n> $yes [bye]").unwrap();
    let (missing, unused) = report::inventory(dir).unwrap();
    assert_eq!(missing["en"].iter().collect::<Vec<_>>(), ["question"]);
    assert_eq!(
        missing["de"].iter().collect::<Vec<_>>(),
        ["coins", "hello", "name", "question", "salute", "stale", "yes"]
    );
    assert_eq!(unused.iter().collect::<Vec<_>>(), ["stale"]);
    assert!(plan(dir).is_err());
    assert_eq!(fs::read_to_string(dir.join(ENGLISH)).unwrap(), en);
}

#[test]
fn attached_values_never_authorize_a_lift() {
    let root = game("impl Game for S {fn ui(&self, u:&mut Ui) { u.label(\"Here\"); }}");
    let mut context = Context::new(root.path().to_owned(), None, crate::out::PATIENCE);
    assert!(run(&mut context, &mut Args::new("texts", vec!["--lift=false".into()])).is_err());
    assert!(!root.path().join(ENGLISH).exists());
}

#[test]
fn keys_in_macro_arguments_and_escaped_lines() {
    let root = game(
        r#"fn show() { ui.label(format!("{}: {}", TEXTS.text(lang, "score"), n)); println!("{}", TEXTS.text(lang, "lost")); }"#,
    );
    let dir = root.path();
    fs::create_dir_all(dir.join("assets/texts")).unwrap();
    fs::create_dir(dir.join("assets/dialogues")).unwrap();
    fs::write(dir.join(ENGLISH), "score='Score'\n'speaker.friend'='Friend'\n'speaker.ada'='Ada'").unwrap();
    fs::write(
        dir.join("assets/intro.toml"),
        "[[beat]]\nsay='$$money'\nspeaker='friend'\n[[beat]]\nsay='$5'\nspeaker='other'",
    )
    .unwrap();
    fs::write(dir.join("assets/dialogues/talk.txt"), "ada: $é.té-3\n> $$yes [bye]\nfriend: $1,500\n> $not a key")
        .unwrap();
    let (missing, unused) = report::inventory(dir).unwrap();
    assert_eq!(missing["en"].iter().collect::<Vec<_>>(), ["lost", "é.té-3"]);
    assert!(unused.is_empty(), "{unused:?}");
}

#[test]
fn nested_widgets_draw_calls_and_helpers() {
    let root = game(
        r#"impl Game for S {
        fn ui(&self, ui: &mut Ui) {
            ui.prompt(Key::E, Pad::A, "Open");
            ui.toast("Saved");
            ui.row(|row| row.label("Lives"));
            ui.dropdown("Mode", &mut mode, &["Easy", "Hard"]);
            ui.tabs("pages", &mut page, &["Main", "Shop"]);
        }
        fn draw(&self, frame: &mut Frame) { frame.title("GAME OVER", "Press R"); }
    }
    impl S { fn hud(&self, view: &mut Ui) { view.caption("Points"); } }
    "#,
    );
    let (_, lift) = plan(root.path()).unwrap();
    let after = &lift.changes[STATE].1;
    parse(STATE, after).unwrap();
    for key in ["open", "saved", "lives", "mode", "game_over", "press_r", "points"] {
        assert!(after.contains(&format!("TEXTS.text(self.language(), \"{key}\")")), "{key}: {after}");
    }
    assert_eq!(lift.dynamic.len(), 2);
    for (line, method) in lift.dynamic.iter().zip(["dropdown(", "tabs("]) {
        assert!(after.lines().nth(line - 1).unwrap().contains(method));
    }
}

#[test]
fn typed_and_nested_containers_and_manual_labels() {
    let root = game(
        r#"impl Game for S {
    fn ui(&self, ui: &mut Ui) {
        ui.label("Home");
        ui.row(|row: &mut Ui| row.label("Lives"));
        ui.context_menu(&response, |menu| menu.menu_item("Open"));
        ui.slot(1, |slot| slot.label("Helmet"));
        ui.list("items", 10, |item, i| item.label("Item"));
        let columns = [Column::new("Score")];
        ui.table("rank", &columns, 1, None, |cell, _, _| cell.label("High"));
        ui.radial("moves", &mut chosen, &["Leap"]);
        ui.unit(" coins").number("Price", &mut price);
    }
}"#,
    );
    let (_, lift) = plan(root.path()).unwrap();
    let after = &lift.changes[STATE].1;
    parse(STATE, after).unwrap();
    for key in ["lives", "open", "helmet", "item", "high"] {
        assert!(after.contains(&format!("TEXTS.text(self.language(), \"{key}\")")), "{key}: {after}");
    }
    assert_eq!(lift.dynamic.len(), 4);
    for (line, method) in lift.dynamic.iter().zip(["Column::new(", "table(", "radial(", "unit("]) {
        assert!(after.lines().nth(line - 1).unwrap().contains(method));
    }
}

#[test]
fn point_to_outside_helpers_even_when_no_literal_can_be_lifted() {
    let root = game("impl Game for S {fn ui(&self, u:&mut Ui) { hud(u); }}");
    let source = "fn hud(ui: &mut Ui) { ui.label(\"Home\"); }\nimpl S {fn paint(&self, f: &mut Frame) {}}";
    let path = root.path().join("src/more.rs");
    fs::write(&path, source).unwrap();
    let error = plan(root.path()).err().unwrap();
    assert!(error.fix.contains("src/more.rs:1"), "{error}");
    assert!(error.fix.contains("src/more.rs:2"), "{error}");
    fs::write(root.path().join(STATE), r#"impl Game for S {fn ui(&self, u:&mut Ui) { u.label("Here"); hud(u); }}"#)
        .unwrap();
    let (_, lift) = plan(root.path()).unwrap();
    assert_eq!(lift.helpers, ["src/more.rs:1", "src/more.rs:2"]);
    assert!(!lift.changes.contains_key("src/more.rs"));
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
}

#[test]
fn dialogue_moods_and_story_control_words() {
    let root = game("");
    let dir = root.path();
    fs::create_dir_all(dir.join("assets/texts")).unwrap();
    fs::create_dir(dir.join("assets/dialogues")).unwrap();
    fs::write(
        dir.join(ENGLISH),
        "'speaker.ada'='Ada'\n'speaker.once'='Never'\n'speaker.random'='Never'\n'speaker.else'='Never'",
    )
    .unwrap();
    fs::write(dir.join("assets/dialogues/talk.txt"), "once:\n    ada (happy): $welcome\nelse:\n    random:\n        -\n            : $rain\n> $buy [needs coin: $poor]").unwrap();
    let (missing, unused) = report::inventory(dir).unwrap();
    assert_eq!(unused.iter().collect::<Vec<_>>(), ["speaker.else", "speaker.once", "speaker.random"]);
    assert_eq!(missing["en"].iter().collect::<Vec<_>>(), ["buy", "poor", "rain", "welcome"]);
}
