use super::*;
use agentengine_reflect::json;

#[test]
fn each_type_of_the_engine_has_a_row_and_each_row_a_type() {
    let types = known();
    let missing: Vec<_> = types.names().filter(|name| !ROWS.iter().any(|row| row.name == *name)).collect();
    assert!(missing.is_empty(), "say in `ROWS` what the engine does because of {missing:?}");
    let count = ROWS.iter().filter(|row| types.contains(row.name)).count();
    assert_eq!(count, types.names().count(), "a row stands there twice");
}

/// The fields that a row names exist, and a field that can name an entity is a link or belongs to the engine.
#[test]
fn a_field_with_an_entity_is_a_link() {
    fn has_entity(shape: &Shape, shapes: &Shapes, seen: &mut Vec<String>) -> bool {
        match shape {
            Shape::Handle(name) => return *name == "Entity",
            Shape::Named(name) if seen.contains(name) => return false,
            Shape::Named(name) => seen.push(name.clone()),
            _ => {}
        }
        let mut found = false;
        super::super::rights::inside(shape, shapes, &mut |inner| found = found || has_entity(inner, shapes, seen));
        found
    }
    let mut shapes = Shapes::default();
    let all = known().shapes(&mut shapes);
    for row in ROWS.iter().filter(|row| !matches!(row.hold, Hold::Refused(_))) {
        let Some(shape) = all.get(row.name) else { continue };
        let mut names = Vec::new();
        if let Shape::Named(name) = shape
            && let Some(agentengine_reflect::TypeKind::Struct { fields, .. }) =
                shapes.get(name).map(|shape| &shape.kind)
        {
            names = fields
                .iter()
                .filter(|field| has_entity(&field.shape, &shapes, &mut Vec::new()))
                .map(|f| f.name)
                .collect();
            let has = |key: &str| fields.iter().find(|field| field.name == key.trim_end_matches('?'));
            assert!(row.most.is_none_or(|(key, _)| has(key).is_some()), "{row:?}");
            for key in row.kept {
                let field = has(key).unwrap_or_else(|| panic!("`{}` has no `{key}`", row.name));
                assert_eq!(key.ends_with('?'), matches!(field.shape, Shape::Optional(_)), "`{}/{key}`", row.name);
            }
        } else {
            assert!(
                row.kept.is_empty() && row.most.is_none() && !has_entity(shape, &shapes, &mut Vec::new()),
                "{row:?}"
            );
        }
        names.retain(|name| !row.kept.iter().any(|key| key.trim_end_matches('?') == *name));
        assert_eq!(!names.is_empty(), row.links.is_some(), "`{}` has {names:?}", row.name);
    }
}

/// Somebody has thought about each free one, and the player reads what each named one can do.
#[test]
fn each_row_says_why() {
    for row in ROWS.iter().chain([&PARENT]) {
        match row.hold {
            Hold::Free(why) | Hold::Refused(why) => assert!(why.len() > 9 && !why.ends_with('.'), "{row:?}"),
            Hold::Named(says) => assert!(says.starts_with("It can ") && !says.ends_with('.'), "{row:?}"),
            Hold::Counted | Hold::Play => {}
        }
    }
    for (_, says) in RESOURCES.iter().flat_map(|one| one.parts) {
        assert!(says.starts_with("It can "), "{says}");
    }
}

/// Its world is that of a map.
#[derive(Clone, agentengine_reflect::Reflect)]
struct Field {
    map: agentengine_scene::Map,
}
impl crate::Game for Field {
    const NAME: &str = "field";
    type Command = ();
    fn new(start: &mut crate::Start) -> agentengine_core::Result<Self> {
        Ok(Self { map: start.map("field")? })
    }
    fn step(&mut self, _: &mut crate::Step<()>) {}
}

#[test]
fn water_of_its_own_is_a_smaller_sentence() {
    use crate::prelude::*;
    #[derive(Clone, agentengine_reflect::Reflect)]
    struct Pool {
        world: World,
    }
    impl Game for Pool {
        const NAME: &str = "pool";
        type Command = ();
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self { world: World::new() })
        }
        fn step(&mut self, _: &mut Step<()>) {}
    }
    // The same with the world of a map.
    let known = Known::of(GameKind::of::<Field>());
    assert_eq!(known.says("map/world/*/water/**", false), Some(WATER));
    assert!(known.is_own("map/world/lamps:*/water/**", "lamps") && !known.is_own("map/world/*/water/**", "lamps"));

    let known = Known::of(GameKind::of::<Pool>());
    for (right, is_own, says) in [
        ("world/*/water/**", false, WATER),
        ("world/lamps:*/water/**", true, OWN_WATER),
        ("world/lamps:*/stamp/**", true, GROUND),
        ("world/lamps*/water", false, WATER),
    ] {
        assert_eq!(known.is_own(right, "lamps"), is_own, "{right}");
        assert_eq!(known.says(right, is_own), Some(says), "{right}");
    }
}

/// Each named one stands for itself, or it does not matter where it is.
#[test]
fn a_place_is_that_of_its_own_component() {
    for (row, place) in placed() {
        assert!(matches!(row.hold, Hold::Named(_)), "{row:?}");
        let mut world = World::with_types(known().clone());
        let [one, other] = ["one", "other"].map(|name| world.spawn(name));
        // It fills in what is not written, but for the variants of a stamp and the size of a mirror.
        let value = match row.name {
            "stamp" => json!({"raise": {}}),
            "mirror_room" => json!({"size": [8, 3, 6]}),
            _ => json!({}),
        };
        agentengine_reflect::write(&mut world, &format!("one/{}", row.name), &value.to_string()).unwrap();
        assert!((place.is_somewhere)(&world) && (place.is_at)(&world, one) && !(place.is_at)(&world, other), "{row:?}");
    }
    let without: Vec<_> = (ROWS.iter().filter(|row| matches!(row.hold, Hold::Named(_)) && row.place.is_none()))
        .map(|row| row.name)
        .collect();
    let known = [
        "spans",
        "build",
        "group",
        "terrain_look",
        "ambient2",
        "hearing",
        "music",
        "sky",
        "post_process",
        "hidden",
        "movable",
    ];
    assert_eq!(without, known);
}

/// What a picture has to have ready follows from the rights that the game gives.
#[test]
fn the_rights_tell_what_mods_can_bring() {
    let known = Known::of(GameKind::of::<Field>());
    let all: [(&[&str], &[&str], &[&str]); 7] = [
        (&["write:map/world/*/health", "remove:*", "play"], &[], &["grass", "trail", "emitter", "water"]),
        (&["write:map/world/*/trail/**"], &["trail"], &["grass", "water"]),
        (&["write:map/world/*/light*/**"], &["light", "light2"], &["emitter"]),
        (
            &["write:map/world/*/*/**"],
            &["grass", "emitter", "mesh"],
            &["water", "sky", "post_process", "air", "freeze"],
        ),
        (&["write:**"], &["grass", "emitter"], &["water", "sky"]),
        (&["spawn:owl"], &["grass", "sprite"], &["water", "terrain"]),
        (&["write:map/world/*/water/**"], &["water"], &["grass", "water_flow"]),
    ];
    for (does, brings, not) in all {
        for name in brings {
            assert!(known.brings(does, name), "{does:?} brings `{name}`");
        }
        for name in not {
            assert!(!known.brings(does, name), "{does:?} does not bring `{name}`");
        }
    }
}
