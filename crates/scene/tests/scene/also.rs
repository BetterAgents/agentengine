//! A field that has a second way to write it, such as the lens of a camera.
use super::*;

const METRES: Also =
    Also { key: "feet", doc: "", min: 0., max: 900., read: |feet| feet * 0.25, show: |high| high * 4. };

/// How far something looks.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default)]
struct Sees {
    #[reflect(also = METRES)]
    far: f32,
    wide: f32,
}
fn types() -> Types {
    let mut types = super::types();
    types.add::<Sees>();
    types
}
fn scenes(level: &str) -> Scenes {
    Scenes::from_texts([("prefabs/owl.toml", "sees = { far = 3, wide = 1 }\n"), ("scenes/level.toml", level)])
}
fn load(scenes: &Scenes) -> World {
    let mut world = World::with_types(types());
    scenes.load(&mut world, "level").unwrap();
    world
}

#[test]
fn the_scene_can_say_it_in_the_other_way_than_its_prefab() {
    let all = scenes("[entities.a]\nprefab = \"owl\"\nsees.feet = 20\n[entities.b]\nsees = { feet = 8 }\n");
    let world = load(&all);
    assert_eq!(get::<Sees>(&world, "a"), Sees { far: 5., wide: 1. });
    assert_eq!(get::<Sees>(&world, "b"), Sees { far: 2., wide: 0. });
    // Wherever it is written, it is found by the name of the field and by its own.
    for path in ["a/sees/far", "a/sees/feet"] {
        let from = all.where_from(&world, path).unwrap().to_string();
        assert!(from.contains("scenes/level.toml:3"), "{path}: {from}");
    }
    let from = all.where_from(&world, "a/sees/wide").unwrap().to_string();
    assert!(from.contains("prefabs/owl.toml:1"), "{from}");
}

#[test]
fn the_last_layer_wins_even_when_it_uses_the_other_name() {
    let base = scenes("entities.a.sees.wide = 1");
    let layer = |name: &str, fields: &str| {
        (name.to_owned(), "scenes/level.add.toml".to_owned(), format!("[entities.a.sees]\n{fields}"))
    };
    let far = layer("near", "far = 3");
    let feet = layer("high", "feet = 20");
    let mut hot = base.clone();
    let mut world = load(&hot);
    for (edits, expected, winner) in [
        ([far.clone(), feet.clone()], 5., "high"),
        ([feet.clone(), far.clone()], 3., "near"),
        ([far, feet], 5., "high"),
    ] {
        let cold = base.layered(edits).unwrap();
        let faults = cold.check(&types());
        assert!(faults.iter().all(is_warning), "{faults:?}");
        let hint = faults.iter().find(|f| f.cause.contains("near") && f.cause.contains("high")).unwrap();
        assert_eq!(hint.file, format!("mods/{winner}/scenes/level.add.toml"));
        assert_eq!(hint.line, 2);
        let (mut next, edits) = hot.towards(&cold);
        next.reload(&mut world, &edits).unwrap();
        hot = next;
        assert_eq!(get::<Sees>(&world, "a"), Sees { far: expected, wide: 1. });
        assert_eq!(get::<Sees>(&world, "a"), get::<Sees>(&load(&cold), "a"));
        for path in ["a/sees/far", "a/sees/feet"] {
            let from = hot.where_from(&world, path).unwrap();
            assert_eq!(from.lines[0].0, format!("mods/{winner}/scenes/level.add.toml"), "{from}");
            assert_eq!(from.lines[0].1, 2);
        }
    }
    let both = base.layered([layer("both", "feet = 20\nfar = 3")]).unwrap();
    let faults = both.check(&types());
    assert!(faults.iter().any(|f| !is_warning(f) && f.cause.contains("feet") && f.cause.contains("far")), "{faults:?}");
}

#[test]
fn reordering_aliases_over_a_stock_field_changes_the_result_and_hash() {
    let layer = |name: &str, field: &str| {
        (name.to_owned(), "scenes/level.add.toml".to_owned(), format!("entities.a.sees.{field}"))
    };
    let far = layer("near", "far = 3");
    let feet = layer("high", "feet = 20");
    for base in [scenes("entities.a.sees.far = 1"), scenes("values.look.far = 1\nentities.a.sees = '$look'")] {
        let before = base.layered([far.clone(), feet.clone()]).unwrap();
        let after = base.layered([feet.clone(), far.clone()]).unwrap();
        let mut live = load(&before);
        assert_eq!(get::<Sees>(&live, "a").far, 5.);
        let (mut next, edits) = before.towards(&after);
        next.reload(&mut live, &edits).unwrap();
        assert_eq!(get::<Sees>(&live, "a").far, 3.);
        assert_eq!(get::<Sees>(&live, "a"), get::<Sees>(&load(&after), "a"));
        assert_ne!(before.hash(), after.hash());
    }
}

#[test]
fn empty_additions_keep_the_order_of_alias_writers() {
    let base = scenes("entities.a.sees.far = 1");
    let layer = |name: &str, text: &str| (name.to_owned(), "scenes/level.add.toml".to_owned(), text.to_owned());
    let far = layer("near", "entities.a.sees.far = 3");
    let feet = layer("high", "entities.a.sees.feet = 20");
    for text in ["entities.a.sees = {}", "entities.a = {}", "entities = {}", ""] {
        let empty = layer("empty", text);
        assert_eq!(base.layered([empty.clone()]).unwrap().hash(), base.hash());
        let before = base.layered([far.clone(), empty.clone(), feet.clone()]).unwrap();
        let after = base.layered([feet.clone(), empty, far.clone()]).unwrap();
        let mut live = load(&before);
        assert_eq!(get::<Sees>(&live, "a").far, 5.);
        assert_eq!(get::<Sees>(&load(&after), "a").far, 3.);
        let (mut next, edits) = before.towards(&after);
        assert!(!edits.is_empty(), "{text}");
        next.reload(&mut live, &edits).unwrap();
        assert_eq!(get::<Sees>(&live, "a").far, 3., "{text}");
        assert_ne!(before.hash(), after.hash(), "{text}");
        assert_eq!(next.where_from(&live, "a/sees/far").unwrap().lines[0].0, "mods/near/scenes/level.add.toml");
    }
}

#[test]
fn aliases_inside_a_shared_table_follow_the_writers_of_its_fields() {
    for key in ["look", "parts", "entities"] {
        check_shared_aliases(key);
    }
}

fn check_shared_aliases(key: &str) {
    let base = Scenes::from_texts([
        ("values.toml", format!("{key} = {{ far = 1, wide = 2 }}")),
        ("scenes/level.toml", format!("entities.a.sees = '${key}'")),
        ("scenes/row/0_0.toml", String::new()),
        ("maps/field.toml", "cell = 100\nnear = 1\nahead = 1\nalways = ['level']\ncells = 'row/*'".into()),
    ]);
    let layer = |name: &str, text: &str| (name.to_owned(), "values.add.toml".to_owned(), format!("{key}.{text}"));
    let far = layer("near", "far = 3");
    let feet = layer("high", "feet = 20");
    let empty = ("empty".to_owned(), "values.add.toml".to_owned(), format!("{key} = {{}}"));
    let mut hot = base.clone();
    let mut live = load(&hot);
    let mut map = hot.map(&types(), "field").unwrap();
    for (layers, expected, winner) in [
        (vec![far.clone(), feet.clone()], 5., "high"),
        (vec![feet.clone(), far.clone()], 3., "near"),
        (vec![far.clone(), empty.clone(), feet.clone()], 5., "high"),
        (vec![feet, empty, far], 3., "near"),
    ] {
        let cold = base.layered(layers).unwrap();
        let faults = cold.check(&types());
        assert!(
            faults.iter().any(|f| is_warning(f) && f.cause.contains("near") && f.cause.contains("high")),
            "{faults:?}"
        );
        assert_eq!(get::<Sees>(&load(&cold), "a").far, expected);
        assert_ne!(hot.hash(), cold.hash(), "{key}");
        let (mut next, edits) = hot.towards(&cold);
        assert!(!edits.is_empty(), "{key}");
        let fresh = cold.map(&types(), "field").unwrap();
        assert_ne!(map.files_hash(), fresh.files_hash(), "{key}");
        next.clone().reload_map(&mut map, &edits).unwrap();
        assert_eq!(map.files_hash(), fresh.files_hash());
        assert_eq!(get::<Sees>(&map.world, "a").far, expected);
        next.reload(&mut live, &edits).unwrap();
        hot = next;
        assert_eq!(get::<Sees>(&live, "a"), Sees { far: expected, wide: 2. });
        assert_eq!(get::<Sees>(&live, "a"), get::<Sees>(&load(&cold), "a"));
        let found = hot.where_from(&live, "a/sees/far").unwrap();
        assert_eq!(found.lines[0].0, format!("mods/{winner}/values.add.toml"));
    }
}

#[test]
fn aliases_inside_local_values_and_component_fields_follow_their_writers() {
    #[derive(Clone, Reflect, Component)]
    struct View {
        parts: Sees,
        entities: Sees,
    }
    let mut types = types();
    types.add::<View>();
    for (path, key, level) in [
        ("scenes/level", "values", "entities.a.view.parts = '$parts'\nentities.a.view.entities = '$entities'"),
        ("scenes/level", "entities.a.view", ""),
        ("prefabs/owl", "parts.tip.view", "entities.a.prefab = 'owl'"),
    ] {
        let fields = |field: &str| format!("{key}.parts.{field}\n{key}.entities.{field}");
        let patch = |name: &str, field| (name.to_owned(), format!("{path}.add.toml"), fields(field));
        let base = if path == "scenes/level" {
            scenes(&format!("{}\n{level}", fields("far = 1")))
        } else {
            Scenes::from_texts([("prefabs/owl.toml", fields("far = 1")), ("scenes/level.toml", level.into())])
        };
        let far = patch("near", "far = 3");
        let feet = patch("high", "feet = 20");
        let before = base.layered([far.clone(), feet.clone()]).unwrap();
        let after = base.layered([feet, far]).unwrap();
        let load = |scenes: &Scenes| {
            let mut world = World::with_types(types.clone());
            scenes.load(&mut world, "level").unwrap();
            world
        };
        let read = |world: &World| {
            let view = get::<View>(world, if path == "scenes/level" { "a" } else { "a.tip" });
            (view.parts.far, view.entities.far)
        };
        let mut live = load(&before);
        assert_eq!(read(&live), (5., 5.));
        assert_eq!(read(&load(&after)), (3., 3.));
        assert_ne!(before.hash(), after.hash(), "{key}");
        let (mut next, edits) = before.towards(&after);
        next.reload(&mut live, &edits).unwrap();
        assert_eq!(read(&live), (3., 3.), "{key}");
    }
}

#[test]
fn aliases_follow_the_type_of_the_nested_table_and_leave_other_keys_alone() {
    #[derive(Clone, Reflect, Component)]
    struct View {
        lens: Sees,
        labels: BTreeMap<String, i32>,
    }
    let mut types = types();
    types.add::<View>();
    let base = Scenes::from_texts([
        ("values.toml", "look.lens = { far = 1, wide = 2 }\nlook.labels = { feet = 4, far = 3 }"),
        ("prefabs/owl.toml", "view = '$look'"),
        ("scenes/level.toml", "entities.a.prefab = 'owl'"),
    ]);
    let patch = |name: &str, text: &str| (name.to_owned(), "prefabs/owl.add.toml".to_owned(), text.to_owned());
    let mut world = World::with_types(types);
    let all = base.layered([patch("extend", "view.lens.feet = 20")]).unwrap();
    all.load(&mut world, "level").unwrap();
    let view = world.get::<View>(world.find("a").unwrap()).unwrap();
    assert_eq!(view.lens, Sees { far: 5., wide: 2. });
    assert_eq!((view.labels["feet"], view.labels["far"]), (4, 3));
    let found = all.where_from(&world, "a/view/lens/far").unwrap();
    assert_eq!(found.lines[0].0, "mods/extend/prefabs/owl.add.toml");
}

#[test]
fn both_in_one_place_are_a_mistake_with_its_line() {
    let all = scenes("[entities.a]\nat = [0, 0, 0]\nsees = { feet = 8, far = 2 }\n");
    let told = all.check(&types()).iter().map(|fault| format!("{fault:?} {fault}")).collect::<String>();
    assert!(told.contains("`feet`") && told.contains("`far`") && told.contains("scenes/level.toml:3"), "{told}");
}

#[test]
fn what_is_written_keeps_the_way_of_the_file() {
    let level = "[entities.a]\nsees = { feet = 8 } # Near.\n[entities.b]\nsees = { far = 7 }\n";
    let all = scenes(level);
    let mut world = load(&all);
    assert_eq!(all.to_text(&world, "level").unwrap().text, level);
    for name in ["a", "b"] {
        let one = world.find(name).unwrap();
        world.get_mut::<Sees>(one).unwrap().far = 3.;
    }
    let written = all.to_text(&world, "level").unwrap().text;
    assert_eq!(written, level.replace("feet = 8", "feet = 12").replace("far = 7", "far = 3"));
}
