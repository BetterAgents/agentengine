use agentengine_core::{Quat, Transform3D, Vec3};
use agentengine_reflect::*;
use agentengine_world::*;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Reflect, Component)]
struct Health(i32);
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
struct Target {
    who: Option<Entity>,
}
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
struct Dead;

fn types() -> Types {
    let mut types = Types::new();
    types.add::<Health>().add::<Target>().add::<Dead>().add::<Transform>();
    types
}

fn sample() -> World {
    let mut world = World::with_types(types());
    let gone = world.spawn("gone");
    let ship = world.spawn("ship");
    let gun = world.spawn("gun");
    let bullet = world.spawn_unnamed();
    world.with(ship, Health(9)).with(ship, Transform::at(Vec3::new(1., 2., 3.)));
    world.with(gun, Transform::at(Vec3::UP)).with(gun, Target { who: Some(ship) });
    world.with(bullet, Dead);
    world.attach(gun, Some(ship)).unwrap();
    world.despawn(gone);
    world
}

fn reload(world: &World) -> World {
    load_with(&save(world), Reader::tolerant().give(Arc::new(types()))).unwrap().0
}

#[test]
fn a_save_gives_the_same_world_and_the_same_future() {
    let mut before = sample();
    let mut after = reload(&before);
    assert_eq!(state_hash(&before), state_hash(&after));
    // The free place is known too.
    assert_eq!(before.spawn("next"), after.spawn("next"));
    assert_eq!(before.spawn("more"), after.spawn("more"));
    assert_eq!(state_hash(&before), state_hash(&after));
    assert_eq!(before.to_value(), after.to_value());
}

#[test]
fn a_type_that_nobody_has_does_not_count() {
    let (mut a, b) = (sample(), sample());
    let e = a.find("ship").unwrap();
    a.insert(e, Dead);
    a.remove::<Dead>(e);
    assert_eq!(state_hash(&a), state_hash(&b));
}

#[test]
fn an_old_handle_is_noticed() {
    let mut world = sample();
    let ship = world.find("ship").unwrap();
    assert!(world.despawn(ship));
    // The gun was attached to it.
    assert_eq!((world.len(), world.find("gun")), (1, None));
    let new = world.spawn("ship");
    assert_ne!(new, ship);
    assert!(world.get::<Health>(ship).is_none() && !world.despawn(ship));
}

#[test]
fn first_follows_the_occupied_slots_across_words_and_generations() {
    let mut world = World::new();
    let slots: Vec<_> = (0..130).map(|_| world.spawn_unnamed()).collect();
    assert_eq!(world.first::<Health>(), None);
    for i in [129, 64, 127, 63, 128] {
        world.insert(slots[i], Health(i as i32));
    }
    for i in [63, 64, 127, 128, 129] {
        assert_eq!(world.first::<Health>(), Some((slots[i], &Health(i as i32))));
        if i == 64 {
            world.despawn(slots[i]);
            let next = world.spawn_unnamed();
            assert_ne!(next, slots[i]);
            assert_eq!(world.first::<Health>().unwrap().0, slots[127]);
            world.insert(next, Health(1));
            assert_eq!(world.first::<Health>(), Some((next, &Health(1))));
            world.remove::<Health>(next);
        } else {
            world.remove::<Health>(slots[i]);
        }
    }
    assert_eq!(world.first::<Health>(), None);
}

#[test]
fn all_of_a_type_come_by_index_with_any_gaps_between_them() {
    for mut world in [World::new(), World::sparse(Types::new())] {
        let slots: Vec<_> = (0..400).map(|_| world.spawn_unnamed()).collect();
        let (mut random, mut wanted) = (Random::new(5), std::collections::BTreeMap::new());
        for step in 0..600 {
            // One word is full at first, and others have a bit at either end or none at all.
            let i = if step < 64 { step + 128 } else { *random.pick(&[0, 63, 64, 127, 140, 191, 300, 399]).unwrap() };
            if step < 64 || random.chance(0.6) {
                world.insert(slots[i], Health(step as i32));
                wanted.insert(slots[i], Health(step as i32));
            } else {
                assert_eq!(world.remove::<Health>(slots[i]), wanted.remove(&slots[i]));
            }
            assert!(world.all::<Health>().eq(wanted.iter().map(|(entity, health)| (*entity, health))), "{step}");
        }
    }
}

#[test]
fn a_union_visits_each_match_once_and_respects_the_rest_of_the_query() {
    let mut world = World::new();
    let slots: Vec<_> = (0..130).map(|_| world.spawn_unnamed()).collect();
    type Either = AnyOf<(Health, Dead)>;
    assert!(world.having::<Either>().is_empty());
    world.with(slots[128], Health(3)).with(slots[63], Health(1));
    assert_eq!(world.having::<Either>(), [slots[63], slots[128]]);
    world.with(slots[128], Dead).with(slots[64], Dead).with(slots[63], Transform::default());
    let mut seen = Vec::new();
    world.each::<Either>(|e, (health, dead)| seen.push((e.index(), health.map(|h| h.0), dead.is_some())));
    assert_eq!(seen, [(63, Some(1), false), (64, None, true), (128, Some(3), true)]);
    assert_eq!(world.having::<(&Transform, Either)>(), [slots[63]]);
    world.despawn(slots[128]);
    world.remove::<Dead>(slots[64]);
    assert_eq!(world.having::<Either>(), [slots[63]]);
}

#[test]
fn a_reading_finds_what_the_world_finds() {
    for mut world in [World::new(), World::sparse(Types::new())] {
        let slots: Vec<_> = (0..130).map(|_| world.spawn_unnamed()).collect();
        assert!(!world.reading::<Health>().has(slots[0]));
        for i in [0, 63, 64, 129] {
            world.insert(slots[i], Health(i as i32));
        }
        world.despawn(slots[63]);
        let next = world.spawn_unnamed();
        world.insert(next, Health(7));
        let all = world.reading::<Health>();
        assert!(slots.iter().chain([&next]).all(|one| all.get(*one) == world.get(*one)));
        assert!(all.has(next) && !all.has(slots[63]) && all.has(slots[129]));
    }
}

#[test]
fn queries_take_what_they_name() {
    let mut world = sample();
    let mut seen = Vec::new();
    world.each::<(&Transform, Option<&mut Health>)>(|entity, (_, health)| {
        if let Some(health) = health {
            health.0 += 1;
        }
        seen.push(entity.index());
    });
    assert_eq!(seen, [1, 2]);
    assert_eq!(world.first::<Health>().unwrap().1, &Health(10));
    assert_eq!(world.having::<(&Transform, Without<Health>)>(), [world.find("gun").unwrap()]);
    assert_eq!(world.having::<(&Health, &Dead)>(), []);
    assert_eq!(world.all::<Transform>().count(), 2);
}

#[test]
#[should_panic(expected = "takes `health` twice")]
fn a_query_cannot_take_a_type_twice() {
    sample().each::<(&mut Health, &Health)>(|_, _| {});
}

#[test]
fn names_are_unique() {
    let mut world = World::new();
    let names: Vec<_> = ["box", "box", "a/b*"].map(|n| world.spawn(n)).iter().map(|e| world.label(*e)).collect();
    assert_eq!(names, ["box", "box-2", "a_b_"]);
}

#[test]
fn a_new_name_takes_the_lowest_free_number() {
    let mut world = World::new();
    let boxes: Vec<_> = (0..5).map(|_| world.spawn("box")).collect();
    world.despawn(boxes[2]);
    world.despawn(boxes[1]);
    // The same after a load, which has to search again.
    let mut again: World = load(&save(&world)).unwrap().0;
    for world in [&mut world, &mut again] {
        let new = [(); 3].map(|()| world.spawn("box"));
        assert_eq!(new.map(|e| world.label(e)), ["box-2", "box-3", "box-6"]);
    }
}

#[test]
fn a_component_can_be_known_by_name_alone() {
    let mut world = sample();
    let (ship, gun) = (world.find("ship").unwrap(), world.find("gun").unwrap());
    let mut reader = Reader::strict();
    let mut health = types().read("health", &json!(4), &mut reader).unwrap();
    health.item_mut().set_at(&[], &json!(6), &mut reader);
    world.put(gun, &health);
    assert_eq!(world.get::<Health>(gun), Some(&Health(6)));
    assert_eq!(world.component(ship, "health").unwrap().to_value(), 9);
    assert_eq!(world.copy_component(ship, "health").unwrap().get(), Some(&Health(9)));
    assert_eq!(world.component_names(gun), ["health", "target", "transform"]);
    assert!(types().read("helth", &json!(4), &mut reader).is_none());
    assert_eq!(reader.problems()[0].fix, "did you mean `health`?");
}

#[test]
fn a_file_can_name_entities_before_they_exist() {
    let later = Arc::new(Later::default());
    let mut reader = Reader::strict().give(later.clone());
    let target = types().read("target", &json!({"who": "ship"}), &mut reader).unwrap();
    let who = target.get::<Target>().unwrap().who.unwrap();
    assert_eq!((later.name(who).as_deref(), later.handle("ship")), (Some("ship"), who));
    assert_eq!(later.name(sample().find("ship").unwrap()), None);
    let friends: std::collections::BTreeSet<Entity> = Reflect::from_value(&json!(["ship"]), &mut reader).unwrap();
    assert!(friends.contains(&who) && reader.problems().is_empty());
}

#[test]
fn agents_can_change_everything() {
    let mut world = sample();
    write(&mut world, "ship/health", "5").unwrap();
    write(&mut world, "gun/parent", "null").unwrap();
    write(&mut world, "#0", r#"{"health": 1}"#).unwrap_err();
    write(&mut world, "rock", r#"{"health": 1, "transform": {"position": [1, 0, 0]}, "parent": "ship"}"#).unwrap();
    assert_eq!(find(&world, "*/health").unwrap().len(), 2);
    assert_eq!(world.parent(world.find("rock").unwrap()), world.find("ship"));
    write(&mut world, "rock/health", "null").unwrap();
    write(&mut world, "gun", "null").unwrap();
    assert_eq!((world.all::<Health>().count(), world.find("gun")), (1, None));
}

#[test]
fn what_cannot_be_set_is_told() {
    let mut world = sample();
    let (ship, rock) = (world.find("ship").unwrap(), world.spawn("rock"));
    let mut reader = Reader::tolerant();
    let zero = json!(0.);
    let mut set = |who, path: &[&str]| world.set_component(who, "transform", path, &zero, &mut reader);
    assert_eq!((set(ship, &["position", "x"]), set(rock, &["position", "x"])), (true, false));
    let problems = reader.take_problems();
    assert!(problems.len() == 1 && problems[0].cause.contains("does not have it"), "{problems:?}");
}

#[test]
fn a_mistake_leaves_the_world_as_it_was() {
    let mut world = sample();
    let before = state_hash(&world);
    for (path, text, fix) in [
        ("shp/health", "1", "did you mean `ship`?"),
        ("ship/helth", "1", "did you mean `health`?"),
        ("rock", r#"{"health": "many"}"#, ""),
        ("ship", r#"{"health": 3, "dad": {}}"#, "did you mean `dead`?"),
        ("ship/transform/who", "3", "it is a field of target: write `target = { who = 3 }`"),
        ("ship/transform", r#"{"who": 3}"#, "it is a field of target: write `target = { who = 3 }`"),
        ("ship/who", "3", "it is a field of target: write `target = { who = 3 }`"),
    ] {
        let fault = write(&mut world, path, text).unwrap_err();
        assert_eq!(fault.fix, fix, "{fault}");
        assert_eq!(state_hash(&world), before, "{path}");
    }
}

#[test]
fn a_component_that_was_half_written_comes_back() {
    let mut world = sample();
    let before = state_hash(&world);
    for (path, value) in [
        (["ship", "transform"], json!({"position": [7, 8, 9], "size": 2})),
        (["ship", "target"], json!({"who": "gun", "whom": 1})),
        (["ship", "parent"], json!("gun")),
        (["ship", "id"], json!(7)),
        (["rock", "health"], json!(1)),
    ] {
        let mut reader = Reader::strict();
        world.set_at(&path, &value, &mut reader);
        assert!(!reader.problems().is_empty(), "{path:?}");
        assert_eq!(state_hash(&world), before, "{path:?}");
    }
}

#[test]
fn a_child_moves_with_its_parent() {
    let mut world = sample();
    let (ship, gun) = (world.find("ship").unwrap(), world.find("gun").unwrap());
    world.get_mut::<Transform>(ship).unwrap().rotation = Quat::from_euler(Vec3::new(0., 0., std::f32::consts::PI));
    let global: Transform3D = world.global(gun);
    assert!((global.origin - Vec3::new(1., 1., 3.)).length() < 1e-5, "{:?}", global.origin);
    assert!(world.attach(ship, Some(gun)).is_err());
}

#[test]
fn a_damaged_save_is_a_fault() {
    for bad in [r#"{"entities": [{"id": "9v0"}]}"#, r#"{"entities": [{"id": "0v0"}, {"id": "0v0"}]}"#, "3"] {
        assert!(load::<World>(bad.as_bytes()).is_err(), "{bad}");
    }
}

#[test]
fn random_numbers_never_change() {
    let mut random = Random::new(1234567);
    assert_eq!([random.bits(), random.bits()], [6457827717110365317, 3203168211198807973]);
    let rolls: Vec<i64> = (0..1000).map(|_| random.whole(1, 6)).collect();
    assert!((1..=6).all(|n| rolls.contains(&n)) && rolls.iter().all(|n| (1..=6).contains(n)));
    assert!((random.direction().length() - 1.).abs() < 1e-6);
}

#[test]
fn an_agent_names_an_entity_in_a_component() {
    let mut world = sample();
    let gone = world.spawn("wolf");
    for (path, text) in
        [("gun/target/who", "wolf"), ("gun/target", r#"{"who": "wolf"}"#), ("gun", r#"{"target": {"who": "wolf"}}"#)]
    {
        world.insert(world.find("gun").unwrap(), Target { who: None });
        write(&mut world, path, text).unwrap();
        assert_eq!(world.get::<Target>(world.find("gun").unwrap()).unwrap().who, Some(gone), "{path}");
    }
    assert!(write(&mut world, "gun/target/who", "wulf").is_err());
}

/// It would hide the parent that every entity can have.
#[test]
#[should_panic(expected = "`parent`")]
fn a_component_cannot_be_called_like_a_part_of_every_entity() {
    #[derive(Clone, Reflect, Component)]
    struct Parent(u8);
    Types::new().add::<Parent>();
}

/// Whoever reads it has to know which two.
#[test]
#[should_panic(expected = "called `dead`: world::Dead and world::two_types_cannot_have_one_name::own::Dead")]
fn two_types_cannot_have_one_name() {
    mod own {
        #[derive(Clone, super::Reflect, super::Component)]
        pub struct Dead(pub u8);
    }
    types().add::<own::Dead>();
}

/// A game from before the library had one.
#[test]
fn a_type_that_is_offered_leaves_its_name_to_another() {
    mod own {
        #[derive(Clone, Debug, PartialEq, super::Reflect, super::Component)]
        pub struct Dead(pub u8);
    }
    let (mut before, mut after, mut alone) = (Types::new(), Types::new(), Types::new());
    before.add::<own::Dead>().offer::<Dead>();
    after.offer::<Dead>().add::<own::Dead>();
    alone.offer::<Dead>().offer::<Dead>();
    assert!(before.agree(&after, "dead") && !before.agree(&alone, "dead") && !before.agree(&alone, "health"));
    // Whoever did it by mistake is told which two they are.
    let taken = |types: &Types| types.taken().collect::<Vec<_>>();
    assert_eq!((taken(&before), taken(&alone)), (taken(&after), Vec::new()));
    let (name, [offered, own]) = taken(&after)[0];
    assert!(name == "dead" && own.ends_with("own::Dead") && !offered.contains("own"), "{offered} {own}");
    let mut world = World::with_types(after);
    let one = world.spawn("one");
    write(&mut world, "one/dead", "3").unwrap();
    assert_eq!(world.get(one), Some(&own::Dead(3)));
    assert_eq!(world.get::<Dead>(one), None);
}

#[test]
fn a_component_of_a_game_takes_the_name_of_one_that_came_later() {
    #[derive(Clone, Reflect, Component)]
    #[component(name = "wind")]
    struct New(u8);
    #[derive(Clone, Reflect, Component)]
    struct Wind(String);
    let made = |list: fn(&mut Types)| {
        let mut types = Types::new();
        list(&mut types);
        let mut world = World::with_types(types);
        let one = world.spawn("one");
        (world, one)
    };
    let both: [fn(&mut Types); 2] = [
        |types| {
            types.offer::<New>().add::<Wind>();
        },
        |types| {
            types.add::<Wind>().offer::<New>();
        },
    ];
    for list in both {
        let (mut world, one) = made(list);
        write(&mut world, "one/wind", "\"north\"").unwrap();
        assert_eq!(world.get::<Wind>(one).unwrap().0, "north");
    }
    let (mut world, one) = made(|types| {
        types.offer::<New>();
    });
    write(&mut world, "one/wind", "3").unwrap();
    assert_eq!(world.get::<New>(one).unwrap().0, 3);
}

#[test]
fn random_histories_go_on_the_same_after_a_load_or_a_copy() {
    for seed in 0..60 {
        let mut random = Random::new(seed);
        let (mut world, mut other) = (sample(), sample());
        for step in 0..150 {
            let mut same = random.clone();
            change(&mut world, &mut random);
            change(&mut other, &mut same);
            if random.chance(0.1) {
                let reader = Reader::tolerant().give(Arc::new(types()));
                other = if random.chance(0.5) { copy_with(&other, reader).unwrap().0 } else { reload(&other) };
            }
            assert_eq!(state_hash(&world), state_hash(&other), "seed {seed}, step {step}");
        }
        assert_eq!(save(&world), save(&other), "seed {seed}");
    }
}

fn change(world: &mut World, random: &mut Random) {
    let all: Vec<Entity> = world.entities().collect();
    let mut one = || random.pick(&all).copied().unwrap_or(Entity::from_bits(3));
    let (one, two) = (one(), one());
    let name = *random.pick(&["a", "a-2", "a-3", "a-02", "a-", "x/y", "#3", "", "a-4294967295"]).unwrap();
    match random.whole(0, 9) {
        0 | 1 => drop(world.spawn(name)),
        2 => drop(world.spawn_unnamed()),
        3 => drop(world.despawn(one)),
        4 => drop(world.rename(one, name)),
        5 => drop(world.attach(one, Some(two))),
        6 => drop(world.attach(one, None)),
        7 => drop(world.insert(one, Target { who: Some(two) })),
        8 => drop(world.remove::<Target>(one)),
        _ => {
            let before = state_hash(world);
            let path =
                *random.pick(&["", "a", "a/target", "a/target/who", "a/parent", "a/id", "*/health", "#0"]).unwrap();
            let text =
                *random.pick(&["null", "3", "{}", "a", r#"{"health": 1, "helth": 2}"#, r#"{"parent": "a"}"#]).unwrap();
            if write(world, path, text).is_err() {
                assert_eq!(state_hash(world), before, "{path} = {text}");
            }
        }
    }
}

#[test]
fn two_worlds_with_the_same_version_have_the_same_components() {
    let make = |health| {
        let mut world = World::new();
        let one = world.spawn("one");
        world.with(one, Health(health));
        (world, one)
    };
    let ((mut world, one), (other, _)) = (make(1), make(2));
    let version = |world: &World| world.version::<Health>();
    assert_ne!(version(&world), version(&other));
    // A copy has it too, until somebody changes one of the two.
    let (mut copy, before) = (world.clone(), version(&world));
    assert_eq!(version(&copy), before);
    world.with(one, Health(3));
    copy.with(one, Health(4));
    assert!(version(&world) != before && version(&copy) != before && version(&world) != version(&copy));
}

#[test]
fn reserved_handles_survive_copies_and_saves_but_despawned_handles_do_not() {
    let mut world = World::sparse(types());
    let ids: Vec<_> = (0..132).map(|_| world.reserve()).collect();
    assert!(world.is_empty());
    let (ship, gun) = (ids[63], ids[131]);
    assert!(world.resume(ship) && world.resume(gun));
    world.rename(ship, "ship");
    world.with(ship, Health(5)).with(gun, Health(10));
    world.attach(gun, Some(ship)).unwrap();
    let mut copy = world.clone();
    copy.each::<&mut Health>(|_, health| health.0 -= 1);
    assert_eq!(world.get::<Health>(ship), Some(&Health(5)));
    assert_eq!(copy.get::<Health>(ship), Some(&Health(4)));
    assert!(world.suspend(ship));
    assert_eq!(world.parent(gun), None);
    assert_eq!(world.first::<Health>().unwrap().0, gun);
    assert_eq!(world.find("ship"), None);
    assert_eq!(world.len(), 1);
    assert!(world.is_reserved(ship) && !world.contains(ship));
    assert!(!world.suspend(ship) && !world.resume(gun));
    let mut again = reload(&world);
    assert_eq!(state_hash(&again), state_hash(&world));
    for world in [&mut world, &mut again] {
        assert_eq!(world.spawn_unnamed().index(), ids.len());
        assert!(world.resume(ship));
        assert_eq!(world.get::<Health>(ship), None);
        assert!(world.despawn(ship));
        assert!(!world.is_reserved(ship) && !world.resume(ship));
        let next = world.spawn_unnamed();
        assert_ne!(ship, next);
        assert_eq!(ship.index(), next.index());
    }
    assert_eq!(state_hash(&again), state_hash(&world));
}

#[test]
fn a_partial_save_keeps_children_and_rejects_conflicting_slots() {
    let mut world = World::sparse(types());
    let first = world.reserve();
    let second = world.spawn("parent");
    let third = world.spawn("child");
    world.attach(third, Some(second)).unwrap();
    world.insert(third, Health(4));
    let save = world.save_except(|entity| entity != third);
    assert_eq!(save["entities"].as_array().unwrap().len(), 1);
    let mut reader = Reader::tolerant().give(Arc::new(types()));
    let mut again = World::restore_with(&save, &mut reader, &[(first, false), (second, true)]).unwrap();
    reader.finish().unwrap();
    again.rename(second, "parent");
    assert_eq!(state_hash(&again), state_hash(&world));
    let mut reader = Reader::strict();
    assert!(World::restore_with(&save, &mut reader, &[(first, false), (third, true)]).is_none());
    assert!(reader.finish().is_err());
}

#[test]
fn a_registration_changes_only_with_what_the_types_know() {
    #[derive(Clone, Reflect, Component)]
    struct Plan;
    impl Maker for Plan {
        fn make(&self, _: &mut Parts) {}
    }
    #[derive(Clone, Reflect, Component)]
    struct Wall;
    let mut types = Types::new();
    types.add::<Plan>().offer::<Wall>();
    let same = types.clone();
    types.add::<Plan>().offer::<Wall>().add::<Wall>();
    assert!(types.registration() == same.registration());
    types.add_maker::<Plan>();
    assert!(types.registration() != same.registration() && !types.same(&same));
    let maker = types.registration().clone();
    types.add_maker::<Plan>().add::<Plan>();
    assert!(types.registration() == &maker);
    let mut other = Types::new();
    other.add_maker::<Plan>().add::<Wall>();
    assert!(types.registration() != other.registration() && types.same(&other));
}

#[test]
fn a_world_is_found_where_it_is_not_always_there() {
    use agentengine_reflect::Reflect;
    let is_world = |item: &dyn Reflect| item.as_any().is_some_and(|any| any.is::<World>());
    assert!(is_world(&Some(World::default())) && is_world(&Box::new(World::default())));
    assert!(!is_world(&None::<World>) && !is_world(&Some(1)));
}

/// The rule in one line: the smallest number that is free now. So a save, a recording and a new run give the same names.
#[test]
fn a_new_name_is_the_same_as_that_of_a_plain_search() {
    let mut world = World::new();
    let mut random = Random::new(7);
    let mut all: Vec<Entity> = Vec::new();
    let wanted = ["a", "a", "a", "a-2", "a-3", "a-7", "a-02", "a-2-3", "b"];
    for step in 0..20_000 {
        let pick = |random: &mut Random, many: usize| random.whole(0, many as i64 - 1) as usize;
        match pick(&mut random, 9) {
            // It grows, and then nearly all of them go.
            0..=3 if !all.is_empty() && (step / 2000) % 2 == 1 || all.len() > 300 => {
                let at = pick(&mut random, all.len());
                world.despawn(all.swap_remove(at));
            }
            kind => {
                let base = wanted[pick(&mut random, wanted.len())];
                let new =
                    if kind == 8 && !all.is_empty() { all[pick(&mut random, all.len())] } else { world.spawn("") };
                let own = world.name(new).map(str::to_owned);
                let is_free = |name: &String| own.as_ref() == Some(name) || world.find(name).is_none();
                let names = std::iter::once(base.to_owned()).chain((2..).map(|number| format!("{base}-{number}")));
                let plain = names.into_iter().find(is_free).unwrap();
                assert_eq!(world.rename(new, base), plain, "step {step}");
                if !all.contains(&new) {
                    all.push(new);
                }
            }
        }
    }
}
