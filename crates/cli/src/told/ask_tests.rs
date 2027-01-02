use super::*;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap()
}

#[test]
fn source_signatures_and_names_before_the_first_build() {
    let files = super::super::files(root(), None);
    for (question, wanted) in [
        ("Step sound", "place: impl Into<Place>) -> &mut Sound"),
        ("Transform.look_at", "target: Vec3) -> Self"),
        ("World all", "all<T: Component>"),
        ("Ui::panel", "FnOnce(&mut Ui)"),
        ("Game step", "step: &mut Step<Self::Command>"),
        ("OnGround", "above the ground"),
        ("Controls join", "places: usize"),
        ("Physics2 ray", "filter: &Filter2"),
        ("Filter2 on", "layers: impl Into<Layers>"),
        ("Vec3 length", "length(self) -> f64"),
        ("Vec3 lerp", "fn lerp(self, to: Self"),
        ("Vec2 x", "x: f32"),
        ("Vec2.x()", "x() -> f64"),
        ("Vec2i y()", "y() -> i64"),
        ("Color r()", "r() -> f64"),
        ("Vec3 cubic_interpolate_in_time", "post_b_t: f64) -> Self"),
        ("cubic_interpolate_angle_in_time", "post_t: f64) -> f64"),
        ("math::real::sin", "sin(x: f64) -> f64"),
        ("Game::Command", "type Command: Reflect"),
        ("agentengine ask Step sound", "fn sound("),
        ("Vec3 ZERO", "const ZERO: Self"),
        ("Vec2 new", "new(x: f32, y: f32)"),
        ("Vec2 to_array", "to_array(self) -> [f32; 2]"),
        ("Color hex", "hex(hex: u32)"),
        ("Quat slerp", "slerp(self, to: Self"),
        ("Tick", "prelude::Tick"),
        ("Fault", "prelude::Fault"),
        ("smoothstep", "math::scalar::smoothstep"),
        ("lerp_angle", "math::scalar::lerp_angle"),
        ("math::scalar::lerp", "fn lerp(from: f64"),
        ("physics::Shape2", "Box { size: Vec2"),
        ("Goal", "nav::Goal"),
        ("Theme", "ui::Theme"),
        ("View", "yaw: f32"),
        ("Anchor", "ui::Anchor"),
        ("Game film_last", "No direct answer"),
        ("Game sheet", "No direct answer"),
        ("self.world.get::<Transform>(e)", "fn get<"),
        ("self.world.despawn(it)", "fn despawn("),
        ("let hit = self.physics.ray(a, b, 5., &f);", "fn ray("),
        ("use agentengine_game::world::World;", "use agentengine_game::world::World;"),
        ("Filter without", "fn without("),
        ("Filter without", "pub without:"),
        ("Collider sensor", "fn sensor("),
        ("Vec3 distance", "distance_to"),
        ("Canvas rect", "draw_rect"),
        ("Rect2 contains", "has_point"),
        ("what is a tick", "prelude::Tick"),
        ("Physics ray", "from: Vec3"),
        ("Physics overlap", "place: &Transform"),
        ("jump", "Character2 jump"),
        ("velocity", "velocity: Vec2"),
        ("path", "nav::Path"),
        ("transform", "world::Transform2"),
        ("Unity Rigidbody.AddForce", "force: Vec3"),
        ("Vector2", "math::Vec2"),
        ("Vector3.zero", "const ZERO"),
        ("Vector3.Distance", "fn distance_to"),
        ("Quaternion", "math::Quat"),
        ("Res<Time>", "tick: Tick"),
        ("Godot Label", "fn label("),
        ("if let Some(hit) = self.physics.ray(a,b)", "fn ray("),
        ("Vector3.Lerp", "lerp(self, to: Self"),
        ("Quaternion.Slerp", "slerp(self, to: Self"),
        ("Godot Node2D", "world::Transform2"),
        ("step.sound(\"x\", ())", "fn sound("),
        ("world.get::<Transform>", "fn get<"),
        ("describe Step sound", "fn sound("),
        ("Commands::spawn", "fn spawn("),
        ("vec2", "vec2(x, y)"),
        ("physics ray", "from: Vec2"),
        ("run_in", "fn run_in<G: Game>"),
        ("Ui telekinesis", "No direct answer"),
    ] {
        let mut search = Search::new(question);
        search.source(root(), None, &files, Some("flat"));
        search.hits.sort_by_key(|hit| std::cmp::Reverse(hit.score));
        assert!(!search.hits.is_empty(), "{question}");
        let text = render(&search.hits, LIMIT, 80);
        assert!(text.contains(wanted), "{question}: {text}");
        assert!(text.len() < LIMIT);
    }
}

#[test]
fn names_from_other_engines_and_partial_matches() {
    for (question, wanted) in [
        ("Godot CharacterBody3D", "character.walk"),
        ("Unity Physics.Raycast", "physics.ray"),
        ("Bevy Query", "world.each"),
        ("Bevy Commands", "step.spawn"),
        ("Bevy Res", "shared data"),
        ("Bevy EventReader", "events()"),
        ("Bevy AssetServer", "assets"),
        ("Bevy Plugin", "agentengine add"),
        ("Bevy With", "world.each"),
        ("Bevy Handle", "assets"),
        ("Option", "Some(value)"),
        ("state player", "help state"),
        ("state world/player", "help state"),
        ("add system/health", "help add"),
        ("new NAME --start grove", "help new"),
        ("Bevy Commands.spawn", "step.spawn"),
        ("xyzzy sound", "No direct answer"),
        ("first_hit", "No direct answer"),
        ("quantum jump", "No direct answer"),
        ("double jump", "on_ground"),
        ("full screen shader", "fn screen"),
        ("move/platformer", "air_jumps"),
        ("test", "start --scene"),
        ("shot --overlay", "--overlay"),
        ("shot --eye", "--eye"),
        ("helth bar", "frame.at"),
    ] {
        let mut search = Search::new(question);
        search.guides(root(), None);
        search.hits.sort_by_key(|hit| std::cmp::Reverse(hit.score));
        assert!(!search.hits.is_empty(), "{question}");
        let text = render(&search.hits, LIMIT, 80);
        assert!(text.contains(wanted), "{question}: {text}");
        if question == "shot --eye" {
            assert_eq!(text.matches("--eye").count(), 1);
        }
    }
}

#[test]
fn pointers_are_local_to_the_game_session_and_answer() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    for (game, id, text, expected) in [
        (&a, "one", "signature", false),
        (&a, "one", "signature", true),
        (&a, "two", "signature", false),
        (&b, "one", "signature", false),
        (&a, "one", "changed", false),
    ] {
        assert_eq!(seen(game.path(), id, text, None), Some(expected));
    }
    let stored = fs::read_to_string(a.path().join(".x/ask/read")).unwrap();
    assert!(!stored.contains("one") && !stored.contains("signature"));
}

#[test]
fn limits_include_the_command_and_final_newline() {
    let hits =
        [Hit { prior: None, score: 150, command: "recipes test".into(), text: "⛵".repeat(36) + "\nmore\nmore" }];
    for limit in 128..160 {
        assert!(render(&hits, limit, 80).len() < limit);
    }
    assert_eq!(render(&hits, LIMIT, 1), "agentengine recipes test");
}

#[test]
fn sections_are_inside_the_engine_and_outside_code() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("docs");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("One.md"),
        "```\n## First\nignored\n```\n## First\n```\n# annotation\n```\n[more](Two.md)\n## Second\nend",
    )
    .unwrap();
    fs::write(dir.join("Two.md"), "hello").unwrap();
    let text = pages::open(root.path(), "docs/One.md#first").unwrap();
    assert!(
        text.contains("agentengine ask --page docs/Two.md") && !text.contains("Second") && !text.contains("ignored"),
        "{text}"
    );
    assert!(pages::open(root.path(), "docs/One.md#annotation").is_err());
    assert!(pages::open(&dir, "../docs/One.md#missing").is_err());
    assert!(pages::open(&dir, "../outside.md").is_err());
    assert!(pages::open(root.path(), "docs/Ono.md").unwrap_err().to_string().contains("docs/One.md"));
    #[cfg(unix)]
    {
        fs::write(root.path().join("outside.md"), "outside").unwrap();
        std::os::unix::fs::symlink("../outside.md", dir.join("link.md")).unwrap();
        assert!(pages::open(&dir, "link.md").is_err());
    }
}

#[test]
fn a_ray_in_space_uses_no_flat_example() {
    let recipes = recipe::all(&root().join("docs/recipes")).0;
    assert!(
        example(&recipes, "describe agentengine_game::physics::Physics ray", None)
            .is_none_or(|line| !line.contains("Vec2"))
    );
}

#[test]
fn const_methods_are_readable_through_the_link() {
    let files = super::super::files(root(), None);
    for (owner, member) in [("Vec3", "ZERO"), ("Vec2", "new"), ("Vec3", "lerp"), ("Color", "hex"), ("Game", "Command")]
    {
        let text = answer(root(), &files, owner).unwrap();
        let context = Context::new(root().to_owned(), None, crate::out::PATIENCE);
        let lines = brief::told(&context, text.lines().map(str::to_owned).collect(), owner, Some(member)).unwrap();
        assert!(lines.join("\n").contains(member));
    }
}

#[test]
fn a_member_already_described_can_be_followed_by_pointer() {
    let files = super::super::files(root(), None);
    let text = answer(root(), &files, "Step").unwrap();
    let described = brief::part(&text.lines().map(str::to_owned).collect::<Vec<_>>(), "effect").unwrap();
    let mut search = Search::new("Step effect");
    search.source(root(), None, &files, None);
    let hit = search.hits.iter().max_by_key(|h| h.score).unwrap();
    let game = tempfile::tempdir().unwrap();
    assert_eq!(seen(game.path(), "a", &described.join("\n"), None), Some(false));
    assert_eq!(seen(game.path(), "a", &hit.text, hit.prior), Some(true));
    assert_eq!(seen(game.path(), "b", &hit.text, hit.prior), Some(false));
}

#[test]
fn source_names_keep_their_owners_and_commands() {
    let files = super::super::files(root(), None);
    for (query, expected) in [
        ("solid", "agentengine_game::Solid"),
        ("blocks", "agentengine_game::Blocks"),
        ("look", "agentengine_game::Look"),
        ("view", "agentengine_game::View"),
        ("play", "agentengine_game::Play"),
        ("screen", "agentengine_game::ui::Screen"),
        ("block", "agentengine_game::Block"),
    ] {
        let described = answer(root(), &files, query).unwrap();
        assert!(described.contains(expected), "{query}: {described}");
        let mut ask = Search::new(query);
        ask.source(root(), None, &files, None);
        let hit = ask.hits.iter().max_by_key(|hit| hit.score).unwrap();
        assert!(hit.text.contains(expected), "{query}: {}", hit.text);
    }
    for (query, expected) in [("run", "use agentengine_game::run;"), ("real::sin", "fn sin(")] {
        assert!(answer(root(), &files, query).unwrap().contains(expected));
    }
    assert!(!answer(root(), &files, "Game").unwrap().contains("fn film_last"));
    for (query, wanted) in [
        ("how do I change the camera", "follow-with-the-camera"),
        ("where do assets go", "own-files"),
        ("2d camera follow", "follow-with-the-camera"),
        ("Unreal Actor", "world::Entity"),
        ("Unity Physics.Raycast", "recipes raycast"),
        ("Game sheet", "describe agentengine_game::Game"),
    ] {
        let mut search = Search::new(query);
        search.source(root(), None, &files, None);
        search.guides(root(), None);
        search.hits.sort_by_key(|hit| std::cmp::Reverse(hit.score));
        assert!(search.hits[0].command.contains(wanted), "{query}: {}", search.hits[0].command);
    }
}

#[test]
fn ordinary_questions_and_pasted_commands_reach_the_right_guide() {
    let files = super::super::files(root(), None);
    for (question, command) in [
        ("Why is my game slow", "recipes slow-frame"),
        ("How do I keep two players in one picture", "recipes camera-two-players"),
        ("How does smoke cast a shadow", "recipes smoke-shadow"),
        ("Camera shake", "recipes screen-shake"),
        ("Screen shake", "recipes screen-shake"),
        ("Play a sound", "recipes play-a-sound"),
        ("State machine", "recipes state-machine"),
        ("Light through doors", "recipes light-through-doors"),
        ("add a pause menu", "recipes pause-menu"),
        ("add a health bar", "recipes health-bar"),
        ("add double jump", "recipes double-jump"),
        ("add gravity", "recipes gravity"),
        ("state machine", "recipes state-machine"),
        ("how do I make the player jump", "recipes double-jump"),
        ("how do I run the tests", "help test"),
        ("run --scene crypt", "help run"),
        ("log --last 20", "help log"),
        ("new mygame --flat", "help new"),
        ("do \"press space\"", "help do"),
        ("restart \"step 20\"", "help restart"),
        ("until player/on_floor", "help until"),
        ("set player/health 5", "help set"),
        ("doctor", "help doctor"),
        ("help", "help help"),
        ("list", "help list"),
        ("Unity Prefab", "recipes prefab"),
        ("Unity Timeline", "recipes cut-scene"),
        ("Godot AnimationPlayer", "recipes cut-scene"),
        ("Unreal Sequencer", "recipes cut-scene"),
        ("i18n", "recipes localised-texts"),
        ("localization", "recipes localised-texts"),
    ] {
        let mut search = Search::new(question);
        search.source(root(), None, &files, None);
        search.guides(root(), None);
        search.hits.sort_by_key(|h| std::cmp::Reverse(h.score));
        let best = &search.hits[0];
        assert_eq!(best.command, command, "{question}");
        assert!(best.score >= 100, "{question}");
    }
}

#[test]
fn local_types_precede_engine_names_and_private_methods_do_not_escape() {
    let game = tempfile::tempdir().unwrap();
    fs::create_dir(game.path().join("src")).unwrap();
    fs::write(game.path().join("src/state.rs"), "pub struct State {\n    pub score: i32,\n}").unwrap();
    let files = super::super::files(root(), Some(game.path()));
    let best = |question: &str| {
        let mut search = Search::new(question);
        search.source(root(), Some(game.path()), &files, None);
        search.hits.into_iter().max_by_key(|h| h.score).unwrap()
    };
    assert!(best("State").text.contains("use crate::state::State;"));
    for (question, wrong) in [("stronger", "Light"), ("first_hit", "Rays"), ("clamp", "Limits")] {
        assert!(!best(question).text.contains(&format!("use agentengine_game::{wrong};")));
    }
}
