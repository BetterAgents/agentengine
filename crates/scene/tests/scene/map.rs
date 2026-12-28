use super::*;
use agentengine_core::Tick;
use agentengine_scene::{Map, map::Event};
use std::sync::Arc;

const MAP: &str = r#"
cell = 100
near = 8
ahead = 2
always = ["sky"]
cells = "fields/*"
[places.inside]
scene = "inside"
doors = ["gate"]
"#;
const SKY: &str = r#"
[entities.eye]
anchor = {}
at = [50, 0, 50]
gun.owner = "lamp"
"#;
const WEST: &str = r#"
[entities.gate]
at = [95, 0, 50]
health.now = 50
[entities.cart]
at = [55, 0, 50]
health = {now = 80, most = 120}
gun = {owner = "lamp", ammo = {small = 12, big = 2}}
[entities.cart.parts.wheel]
solid = {}
[entities.tree]
at = [40, 0, 50]
[entities.badge]
stays = true
at = [42, 0, 50]
"#;
const EAST: &str = r#"
[entities.lamp]
at = [150, 1, 50]
gun.owner = "cart"
"#;
const A: Cell = Cell::Grid(0, 0);
const B: Cell = Cell::Grid(1, 0);

fn files(map: &str) -> Scenes {
    Scenes::from_texts([
        ("maps/main.toml", map),
        ("scenes/sky.toml", SKY),
        ("scenes/fields/0_0.toml", WEST),
        ("scenes/fields/1_0.toml", EAST),
        ("scenes/fields/-2_0.toml", "[entities.rock]\nat = [-130, 1, 50]"),
        ("scenes/inside.toml", "[entities.mat]\nat = [95, 1, 51]"),
    ])
}

fn begin(scenes: &Scenes) -> Map {
    let faults = told(scenes, false);
    assert!(faults.is_empty(), "{faults}");
    scenes.map(&types(), "main").unwrap()
}

fn eye(map: &mut Map, x: f32) {
    let id = map.world.find("eye").unwrap();
    map.world.get_mut::<Transform>(id).unwrap().position.x = x;
}

fn step(map: &mut Map, tick: u64) -> Vec<Event> {
    map.step(Tick(tick)).unwrap()
}

fn reader(scenes: &Scenes) -> Reader {
    Reader::tolerant().give(Arc::new(types())).give(Arc::new(scenes.clone()))
}

fn again(map: &Map, scenes: &Scenes) -> Map {
    let bytes = save(map);
    let (copy, notes) = load_with::<Map>(&bytes, reader(scenes)).unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(copy.world.to_value(), map.world.to_value());
    assert_eq!(copy.to_save(), map.to_save());
    assert_eq!(state_hash(map), state_hash(&copy));
    copy
}

#[test]
fn a_door_works_from_either_side_of_arrival_and_cross_cell_links_follow_visibility() {
    let scenes = files(MAP);
    let mut map = begin(&scenes);
    assert_eq!(map.live().count(), 1);
    assert!(step(&mut map, 0).is_empty());
    assert_eq!(map.arrival(&A), Some(Tick(2)));
    assert_eq!(map.arrival(&B), None);
    assert!(map.world.find("cart").is_none());
    assert_eq!(get::<Gun>(&map.world, "eye").owner, None);
    assert!(step(&mut map, 1).is_empty());
    assert_eq!(step(&mut map, 2), [Event::Came { cell: A, ticks_away: 0 }]);
    assert_eq!(get::<Gun>(&map.world, "cart").owner, None);
    let cart = map.world.find("cart").unwrap();
    eye(&mut map, 95.);
    step(&mut map, 3);
    let place = Cell::Place("inside".into());
    assert_eq!(map.arrival(&place), Some(Tick(5)));
    let gate = map.world.find("gate").unwrap();
    map.world.get_mut::<Health>(gate).unwrap().now = 0;
    step(&mut map, 4);
    assert_eq!(
        step(&mut map, 5),
        [Event::Came { cell: B, ticks_away: 0 }, Event::Came { cell: place.clone(), ticks_away: 0 }]
    );
    let lamp = map.world.find("lamp").unwrap();
    assert_eq!(get::<Gun>(&map.world, "lamp").owner, Some(cart));
    assert_eq!(get::<Gun>(&map.world, "cart").owner, Some(lamp));
    assert_eq!(get::<Gun>(&map.world, "eye").owner, Some(lamp));
    assert_eq!(get::<Health>(&map.world, "gate").now, 0);
    assert!(map.world.find("mat").is_some());
    eye(&mut map, 10.);
    assert_eq!(step(&mut map, 6), [Event::Left { cell: B, tick: Tick(6) }, Event::Left { cell: place, tick: Tick(6) }]);
    assert_eq!(get::<Gun>(&map.world, "cart").owner, None);
    assert_eq!(get::<Gun>(&map.world, "eye").owner, None);
    let mut map = again(&map, &scenes);
    eye(&mut map, 95.);
    step(&mut map, 7);
    step(&mut map, 8);
    assert_eq!(step(&mut map, 9)[0], Event::Came { cell: B, ticks_away: 3 });
    assert_eq!(map.world.find("lamp"), Some(lamp));
    assert_eq!(get::<Gun>(&map.world, "cart").owner, Some(lamp));
}

#[test]
fn changes_removals_and_new_spawns_survive_a_round_trip_without_copying_the_files() {
    let scenes = files(MAP);
    let mut map = begin(&scenes);
    for tick in 0..=2 {
        step(&mut map, tick);
    }
    let cart = map.world.find("cart").unwrap();
    let tree = map.world.find("tree").unwrap();
    let wheel = map.world.find("cart.wheel").unwrap();
    let badge = map.world.find("badge").unwrap();
    map.world.get_mut::<Health>(cart).unwrap().now = 41;
    let gun = map.world.get_mut::<Gun>(cart).unwrap();
    gun.ammo.remove("big");
    gun.label = Some("spare".into());
    map.world.remove::<Solid>(wheel);
    map.world.insert(wheel, Health { now: 1, most: 2 });
    assert!(map.world.despawn(tree));
    let spawned = map.world.spawn("new");
    map.world.attach(spawned, Some(badge)).unwrap();
    eye(&mut map, 350.);
    assert_eq!(step(&mut map, 3), [Event::Left { cell: A, tick: Tick(3) }]);
    assert!(!map.world.contains(cart) && !map.world.contains(wheel));
    assert!(map.world.contains(badge));
    assert_eq!(map.world.parent(spawned), Some(badge));
    let saved = map.to_save();
    assert!(!saved.to_string().contains("fields/0_0"));
    let changes = &saved["changes"][cart.to_string()]["edits"];
    assert_eq!(changes.as_array().unwrap().len(), 3);
    assert!(!changes.to_string().contains("small") && !changes.to_string().contains("\"most\""));
    let mut map = again(&map, &scenes);
    eye(&mut map, 50.);
    for tick in 4..=6 {
        step(&mut map, tick);
    }
    assert_eq!(map.world.find("cart"), Some(cart));
    assert_eq!(map.world.parent(wheel), Some(cart));
    assert_eq!(get::<Health>(&map.world, "cart"), Health { now: 41, most: 120 });
    let gun = get::<Gun>(&map.world, "cart");
    assert_eq!(gun.ammo, BTreeMap::from([("small".into(), 12)]));
    assert_eq!(gun.label.as_deref(), Some("spare"));
    assert!(!map.world.has::<Solid>(wheel) && map.world.has::<Health>(wheel));
    assert!(map.world.find("tree").is_none());
    assert!(map.world.contains(spawned));
    again(&map, &scenes);
}

#[test]
fn two_distant_anchors_and_a_hold_have_independent_lifetimes() {
    let scenes = files(MAP);
    let mut map = begin(&scenes);
    let second = map.world.spawn("other");
    map.world.with(second, Anchor).with(second, Transform::at(Vec3::new(-130., 0., 50.)));
    assert_eq!(map.at(Vec3::new(-100.5, 0., 50.)), Some(Cell::Grid(-2, 0)));
    assert_eq!(map.at(Vec3::new(-100., 0., 50.)), None);
    assert_eq!(map.hold(B).unwrap(), Tick(2));
    assert_eq!(map.hold(B).unwrap(), Tick(2));
    map.release(&B).unwrap();
    for tick in 0..=2 {
        step(&mut map, tick);
    }
    assert!(map.is_live(&B) && map.is_live(&A) && map.is_live(&Cell::Grid(-2, 0)));
    map.world.despawn(second);
    eye(&mut map, 10.);
    step(&mut map, 3);
    assert!(map.is_live(&B) && !map.is_live(&Cell::Grid(-2, 0)));
    map.release(&B).unwrap();
    assert!(map.release(&B).is_err());
    step(&mut map, 4);
    assert!(!map.is_live(&B));
    for tick in 5..=12 {
        eye(&mut map, if tick % 2 == 0 { 91. } else { 93. });
        step(&mut map, tick);
    }
    assert!(map.is_live(&B));
    assert!(map.pending().next().is_none());
}

#[test]
fn the_tick_is_promised_even_with_a_partial_save_and_a_shared_budget() {
    let scenes = files(&format!("budget = {{ entities = 2, colliders = 1, tiles = 2 }}\n{MAP}"));
    let mut map = begin(&scenes);
    map.set_work(A, 4, 5).unwrap();
    let promised = map.hold(A).unwrap();
    assert_eq!(promised, Tick(5));
    assert_eq!(map.hold(B).unwrap(), Tick(5));
    assert_eq!(map.holds(&A), 1);
    let mut copy = again(&map, &scenes);
    for tick in 0..=5 {
        let mut used = [0; 3];
        let mut order = Vec::new();
        let events = map
            .step_with(Tick(tick), |batch| {
                used[0] += batch.count.entities;
                used[1] += batch.count.colliders;
                used[2] += batch.count.tiles;
                order.push(batch.cell.clone());
            })
            .unwrap();
        assert!(used[0] <= 2 && used[1] <= 1 && used[2] <= 2);
        assert!(order.is_sorted());
        assert_eq!(step(&mut copy, tick), events);
        assert_eq!(state_hash(&copy), state_hash(&map), "tick {tick}");
        assert_eq!(map.is_live(&A), tick == promised.0);
        if tick == 2 {
            assert!(map.world.find("gate").is_some());
            assert!(map.world.find("cart").is_none());
        }
        copy = again(&map, &scenes);
    }
    assert!(map.is_live(&A) && map.is_live(&B));
    assert!(map.step(Tick(5)).is_err());
}

#[test]
fn malformed_maps_are_reported_at_the_files_before_the_world_changes() {
    let scenes = Scenes::from_texts([
        ("maps/main.toml", MAP),
        ("scenes/sky.toml", SKY),
        ("scenes/fields/0_0.toml", "[entities.same]"),
        ("scenes/fields/1_0.toml", "[entities.same]"),
        ("scenes/inside.toml", "[entities.floor]"),
    ]);
    let faults = told(&scenes, false);
    for expected in ["two cells", "same", "gate", "lamp", "maps/main.toml", "scenes/sky.toml"] {
        assert!(faults.contains(expected), "{expected} in {faults}");
    }
    assert!(scenes.map(&types(), "main").is_err());
    let overlap =
        Scenes::from_texts([("maps/main.toml", MAP), ("scenes/fields/0_0.toml", ""), ("scenes/fields/-0_0.toml", "")]);
    assert!(told(&overlap, false).contains("overlap"));
    for bad in
        [MAP.replace("cell = 100", "cell = 0"), MAP.replace("near = 8", "near = -1"), MAP.replace("ahead =", "ahed =")]
    {
        assert!(files(&bad).map(&types(), "main").is_err());
    }
}

#[test]
fn movement_transfers_the_whole_tree_and_a_held_item_can_outlive_its_cell() {
    let scenes = files(MAP);
    let mut map = begin(&scenes);
    map.hold(B).unwrap();
    for tick in 0..=2 {
        step(&mut map, tick);
    }
    let cart = map.world.find("cart").unwrap();
    let wheel = map.world.find("cart.wheel").unwrap();
    let tree = map.world.find("tree").unwrap();
    let eye_id = map.world.find("eye").unwrap();
    map.world.attach(tree, Some(eye_id)).unwrap();
    map.world.get_mut::<Transform>(cart).unwrap().position.x = 175.;
    eye(&mut map, 300.);
    step(&mut map, 3);
    assert_eq!(map.owner(cart), Some(&B));
    assert_eq!(map.owner(wheel), Some(&B));
    assert_eq!(map.world.parent(tree), Some(eye_id));
    assert!(map.world.contains(cart) && map.world.contains(wheel));
    assert!(!map.is_live(&A));
    map.release(&B).unwrap();
    step(&mut map, 4);
    assert!(!map.world.contains(cart) && !map.world.contains(wheel));
    let mut map = again(&map, &scenes);
    eye(&mut map, 50.);
    for tick in 5..=7 {
        step(&mut map, tick);
    }
    assert!(map.is_live(&A) && !map.world.contains(cart));
    map.world.attach(tree, None).unwrap();
    map.hold(B).unwrap();
    eye(&mut map, 300.);
    step(&mut map, 8);
    assert!(!map.world.contains(tree));
    step(&mut map, 9);
    assert_eq!(map.world.find("cart"), Some(cart));
    assert_eq!(map.world.parent(wheel), Some(cart));
    assert_eq!(place(&map.world, "cart")[0], 175.);
}

#[test]
fn reloading_a_teleport_keeps_the_item_in_hand_and_the_first_arrival_tick() {
    let mut scenes = files(MAP);
    let mut map = begin(&scenes);
    for tick in 0..=2 {
        step(&mut map, tick);
    }
    let tree = map.world.find("tree").unwrap();
    let player = map.world.find("eye").unwrap();
    map.world.attach(tree, Some(player)).unwrap();
    eye(&mut map, -130.);
    step(&mut map, 3);
    let to = Cell::Grid(-2, 0);
    assert_eq!(map.arrival(&to), Some(Tick(5)));
    assert!(!map.is_live(&A) && map.world.find("rock").is_none());
    let before = save(&map);
    for edit in [
        Edits::new().delete("scenes/fields/-2_0.toml"),
        Edits::new().write("scenes/fields/-2_0.toml", "[entities.rock"),
    ] {
        assert!(scenes.reload_map(&mut map, &edit).is_err());
        assert_eq!(save(&map), before);
    }
    let edit = Edits::new()
        .write("scenes/fields/0_0.toml", WEST.replace("[entities.tree]", "[entities.tree]\nhealth.now = 38"))
        .write("scenes/fields/-2_0.toml", "[entities.rock]\nat = [-129, 1, 50]");
    scenes.reload_map(&mut map, &edit).unwrap();
    let mut map = again(&map, &scenes);
    assert_eq!(map.world.parent(tree), Some(player));
    assert_eq!(get::<Health>(&map.world, "tree").now, 38);
    assert_eq!(map.arrival(&to), Some(Tick(5)));
    step(&mut map, 4);
    assert!(map.world.find("rock").is_none());
    assert_eq!(step(&mut map, 5), [Event::Came { cell: to, ticks_away: 0 }]);
    assert_eq!(place(&map.world, "rock")[0], -129.);
    map.world.attach(tree, None).unwrap();
    step(&mut map, 6);
    assert!(!map.world.contains(tree));
}

#[test]
fn reloading_at_an_edge_keeps_the_door_edit_and_the_other_anchor() {
    let mut scenes = files(MAP);
    let mut map = begin(&scenes);
    let other = map.world.spawn("other");
    map.world.with(other, Anchor).with(other, Transform::at(Vec3::new(-130., 0., 50.)));
    for tick in 0..=2 {
        step(&mut map, tick);
    }
    let rock = map.world.find("rock").unwrap();
    let gate = map.world.find("gate").unwrap();
    let inside = Cell::Place("inside".into());
    eye(&mut map, 99.);
    step(&mut map, 3);
    map.world.get_mut::<Health>(gate).unwrap().now = 0;
    let door = WEST.replace("health.now = 50", "health = { now = 50, most = 150 }");
    let edit = Edits::new()
        .write("scenes/fields/0_0.toml", &door)
        .write("scenes/inside.toml", "[entities.mat]\nat = [95, 1, 52]");
    scenes.reload_map(&mut map, &edit).unwrap();
    assert_eq!(map.arrival(&inside), Some(Tick(5)));
    let mut map = again(&map, &scenes);
    for tick in 4..=31 {
        eye(&mut map, if tick % 2 == 0 { 101. } else { 99. });
        let events = step(&mut map, tick);
        if tick == 5 {
            assert_eq!(events.len(), 2);
            assert_eq!(place(&map.world, "mat")[2], 52.);
        } else {
            assert!(events.is_empty(), "{events:?}");
        }
        assert_eq!(get::<Health>(&map.world, "gate"), Health { now: 0, most: 150 });
        assert_eq!(map.world.find("gate"), Some(gate));
        assert_eq!(map.world.find("rock"), Some(rock));
        if tick == 12 {
            let edit = Edits::new().write("scenes/fields/-2_0.toml", "[entities.rock]\nat = [-132, 1, 50]");
            scenes.reload_map(&mut map, &edit).unwrap();
            map = again(&map, &scenes);
            assert_eq!(place(&map.world, "rock")[0], -132.);
        }
    }
    assert!(map.is_live(&A) && map.is_live(&B) && map.is_live(&inside));
    // Editing the very field that opened the door wins over the change in play.
    let edit = Edits::new().write("scenes/fields/0_0.toml", door.replace("now = 50", "now = 41"));
    scenes.reload_map(&mut map, &edit).unwrap();
    assert_eq!(get::<Health>(&map.world, "gate"), Health { now: 41, most: 150 });
}

#[test]
fn a_bad_or_missing_cell_cannot_replace_the_last_good_map() {
    let mut scenes = files(MAP);
    let mut map = begin(&scenes);
    step(&mut map, 0);
    let before = (save(&map), scenes.hash());
    for edits in [
        Edits::new().delete("scenes/fields/-2_0.toml"),
        Edits::new().write("scenes/fields/0_0.toml", "[entities.bad"),
        Edits::new().write("scenes/fields/1_0.toml", "[entities.limp]"),
        Edits::new().delete("maps/main.toml"),
    ] {
        let faults = scenes.reload_map(&mut map, &edits).unwrap_err();
        assert!(!faults.is_empty());
        assert_eq!((save(&map), scenes.hash()), before);
    }
    step(&mut map, 1);
    step(&mut map, 2);
    assert!(map.world.find("gate").is_some());
}

#[test]
fn a_reload_changes_only_file_edits_live_away_and_halfway_through_an_arrival() {
    let mut scenes = files(&format!("budget = {{ entities = 2 }}\n{MAP}"));
    let mut map = begin(&scenes);
    for tick in 0..=2 {
        step(&mut map, tick);
    }
    let gate = map.world.find("gate").unwrap();
    let promised = map.arrival(&A);
    let edit = |text: &str| Edits::new().write("scenes/fields/0_0.toml", text);
    let text = WEST.replace("now = 80", "now = 65").replace("now = 50", "now = 55");
    scenes.reload_map(&mut map, &edit(&text)).unwrap();
    assert_eq!(map.arrival(&A), promised);
    assert_eq!(map.world.find("gate"), Some(gate));
    assert_eq!(get::<Health>(&map.world, "gate").now, 55);
    let mut map = again(&map, &scenes);
    step(&mut map, 3);
    step(&mut map, 4);
    let cart = map.world.find("cart").unwrap();
    assert_eq!(get::<Health>(&map.world, "cart").now, 65);
    map.world.get_mut::<Health>(cart).unwrap().now = 23;
    let tree = map.world.find("tree").unwrap();
    map.world.despawn(tree);
    let text = text.replace("most = 120", "most = 110") + "\n[entities.flower]\nat = [25,0,20]";
    scenes.reload_map(&mut map, &edit(&text)).unwrap();
    assert_eq!(get::<Health>(&map.world, "cart"), Health { now: 23, most: 110 });
    assert!(map.world.find("tree").is_none());
    let flower = map.world.find("flower").unwrap();
    eye(&mut map, 300.);
    for tick in 5..=8 {
        step(&mut map, tick);
    }
    assert!(!map.is_live(&A));
    let text = text.replace("most = 110", "most = 105");
    scenes.reload_map(&mut map, &edit(&text)).unwrap();
    let mut map = again(&map, &scenes);
    eye(&mut map, 50.);
    for tick in 9..=14 {
        step(&mut map, tick);
    }
    assert_eq!(map.world.find("cart"), Some(cart));
    assert_eq!(map.world.find("flower"), Some(flower));
    assert_eq!(map.world.parent(map.world.find("cart.wheel").unwrap()), Some(cart));
    assert_eq!(get::<Health>(&map.world, "cart"), Health { now: 23, most: 105 });
    assert!(map.world.find("tree").is_none());
    let text = text.replace("now = 65", "now = 67");
    scenes.reload_map(&mut map, &edit(&text)).unwrap();
    assert_eq!(get::<Health>(&map.world, "cart").now, 67);
    again(&map, &scenes);
}

#[test]
fn an_edit_of_the_pending_roster_keeps_the_installed_part_and_replaces_the_job() {
    let mut scenes = files(&format!("budget = {{ entities = 2 }}\n{MAP}"));
    let mut map = begin(&scenes);
    for tick in 0..=2 {
        step(&mut map, tick);
    }
    let gate = map.world.find("gate").unwrap();
    map.world.get_mut::<Health>(gate).unwrap().now = 14;
    let text = WEST.replace("entities.tree", "entities.fern") + "\n[entities.leaf]\nat = [56,0,40]";
    let edits = Edits::new().write("scenes/fields/0_0.toml", text);
    scenes.reload_map(&mut map, &edits).unwrap();
    assert_eq!(map.arrival(&A), Some(Tick(5)));
    let mut map = again(&map, &scenes);
    for tick in 3..=5 {
        step(&mut map, tick);
    }
    assert!(map.world.contains(gate));
    assert_eq!(get::<Health>(&map.world, "gate").now, 14);
    assert!(map.world.find("fern").is_some() && map.world.find("leaf").is_some());
    assert!(map.world.find("tree").is_none());
    again(&map, &scenes);
}

#[test]
fn saves_reject_foreign_maps_and_damaged_ranges() {
    let scenes = files(MAP);
    let mut map = begin(&scenes);
    step(&mut map, 0);
    let mut saved = map.to_save();
    assert!(load_with::<Map>(&save(&map), reader(&files(&MAP.replace("near = 8", "near = 9")))).is_err());
    assert!(agentengine_reflect::load::<Map>(&save(&map)).is_err());
    saved["present"][0]["len"] = Value::from(u32::MAX);
    assert!(load_with::<Map>(&save(&saved), reader(&scenes)).is_err());
    let mut saved = map.to_save();
    saved["state"]["future"]["2"][0]["members"][0]["first"] = Value::from("999v0");
    assert!(load_with::<Map>(&save(&saved), reader(&scenes)).is_err());
}

#[test]
fn copies_on_the_worker_pool_can_finish_their_own_requests() {
    let scenes = files(&MAP.replace("ahead = 2", "ahead = 0"));
    let original = begin(&scenes);
    let run = |_: &u8| {
        let (mut map, notes) = copy_with(&original, reader(&scenes)).unwrap();
        assert!(notes.is_empty());
        let mut hashes = Vec::new();
        for (tick, x) in [50., 98., 206., -134., 50., 92., 300., 50.].into_iter().enumerate() {
            eye(&mut map, x);
            step(&mut map, tick as u64);
            hashes.push(state_hash(&map));
        }
        hashes
    };
    let expected = run(&0);
    let results = agentengine_core::jobs::map(&[0; 12], run);
    assert!(results.iter().all(|hashes| hashes == &expected));
    assert_eq!(original.live().count(), 1);
}

#[test]
fn saving_after_an_edit_does_not_apply_the_next_ticks_links_early() {
    let scenes = files(MAP);
    let mut map = begin(&scenes);
    map.hold(B).unwrap();
    for tick in 0..=2 {
        step(&mut map, tick);
    }
    let lamp = map.world.find("lamp").unwrap();
    let cart = map.world.find("cart").unwrap();
    map.world.get_mut::<Gun>(cart).unwrap().damage = -0.;
    map.world.get_mut::<Transform>(cart).unwrap().position.y = -0.;
    map.world.despawn(lamp);
    assert_eq!(get::<Gun>(&map.world, "cart").owner, Some(lamp));
    let mut copy = again(&map, &scenes);
    assert_eq!(get::<Gun>(&copy.world, "cart").owner, Some(lamp));
    step(&mut copy, 3);
    assert_eq!(get::<Gun>(&copy.world, "cart").owner, None);
    let eye = copy.world.find("eye").unwrap();
    copy.world.get_mut::<Gun>(eye).unwrap().owner = Some(cart);
    let mut restored = again(&copy, &scenes);
    step(&mut restored, 4);
    assert_eq!(get::<Gun>(&restored.world, "eye").owner, Some(cart));
    assert!(get::<Gun>(&restored.world, "cart").damage.is_sign_negative());
    assert!(get::<Transform>(&restored.world, "cart").position.y.is_sign_negative());
}

#[test]
fn a_hold_while_leaving_books_the_next_arrival_after_the_departure() {
    let scenes = files(&format!("budget = {{ entities = 2 }}\n{MAP}"));
    let mut map = begin(&scenes);
    for tick in 0..=4 {
        step(&mut map, tick);
    }
    eye(&mut map, 300.);
    step(&mut map, 5);
    assert_eq!(map.arrival(&A), None);
    let due = map.hold(A).unwrap();
    assert_eq!(due, Tick(10));
    for tick in 6..=10 {
        map = again(&map, &scenes);
        let events = step(&mut map, tick);
        match tick {
            7 => assert_eq!(events, [Event::Left { cell: A, tick: Tick(7) }]),
            10 => assert_eq!(events, [Event::Came { cell: A, ticks_away: 3 }]),
            _ => assert!(events.is_empty()),
        }
    }
    assert!(map.world.find("cart.wheel").is_some());
}

#[test]
fn a_save_for_sixteen_square_kilometres_only_carries_the_thousand_edits() {
    let mut files =
        vec![("maps/main.toml".to_owned(), "cell = 250\nnear = 0\nahead = 1\ncells = \"fields/*\"".to_owned())];
    let mut cells = Vec::new();
    for x in -8..8 {
        for z in -8..8 {
            let key = format!("{x}_{z}");
            let text = (0..6)
                .map(|n| {
                    format!(
                        "[entities.tree-{key}-{n}]\nat = [{},0,{}]\nhealth.now = 50\n",
                        x * 250 + 1 + n,
                        z * 250 + 1
                    )
                })
                .collect::<String>();
            cells.push(Cell::Grid(x, z));
            files.push((format!("scenes/fields/{key}.toml"), text));
        }
    }
    let scenes = Scenes::from_texts(files);
    let mut map = begin(&scenes);
    let end = cells.iter().map(|cell| map.hold(cell.clone()).unwrap()).max().unwrap();
    for tick in 0..=end.0 {
        step(&mut map, tick);
    }
    let edited: Vec<_> = map.world.all::<Health>().map(|(id, _)| id).take(1000).collect();
    assert_eq!(edited.len(), 1000);
    for &id in &edited {
        map.world.get_mut::<Health>(id).unwrap().now -= 1;
    }
    for cell in &cells {
        map.release(cell).unwrap();
    }
    for tick in end.0 + 1..=2 * end.0 {
        step(&mut map, tick);
    }
    assert!(map.world.is_empty());
    let bytes = save(&map);
    assert!(bytes.len() < 5_000_000, "{} bytes", bytes.len());
    let saved = map.to_save();
    assert_eq!(saved["changes"].as_object().unwrap().len(), 1000);
    assert!(!saved.to_string().contains("tree-"));
    let mut map = again(&map, &scenes);
    let end = cells.into_iter().map(|cell| map.hold(cell).unwrap()).max().unwrap();
    for tick in map.tick().0 + 1..=end.0 {
        step(&mut map, tick);
    }
    assert!(edited.into_iter().all(|id| map.world.get::<Health>(id).unwrap().now == 49));
    assert_eq!(map.world.all::<Health>().filter(|(_, h)| h.now == 50).count(), 536);
}

#[test]
fn an_empty_entry_of_a_collection_and_a_missing_one_are_different_edits() {
    #[derive(Clone, Default, Component, Reflect)]
    struct Notes(BTreeMap<String, Option<u32>>);
    let mut types = types();
    types.add::<Notes>();
    let scenes = Scenes::from_texts([
        ("maps/main.toml", "cell = 100\nnear = 8\nahead = 2\nalways = [\"sky\"]\ncells = \"fields/*\""),
        ("scenes/sky.toml", "[entities.eye]\nanchor = {}\nat = [50,0,50]"),
        ("scenes/fields/0_0.toml", "[entities.cart]\nnotes = {earlier = 1}"),
    ]);
    let mut map = scenes.map(&types, "main").unwrap();
    for tick in 0..=2 {
        step(&mut map, tick);
    }
    let cart = map.world.find("cart").unwrap();
    map.world.get_mut::<Notes>(cart).unwrap().0.insert("later".into(), None);
    eye(&mut map, 300.);
    step(&mut map, 3);
    eye(&mut map, 50.);
    for tick in 4..=6 {
        step(&mut map, tick);
    }
    assert_eq!(map.world.get::<Notes>(cart).unwrap().0.get("later"), Some(&None));
}

#[test]
fn changing_the_number_of_solids_or_the_budget_replans_only_unfinished_work() {
    let mut scenes = files(&format!("budget = {{ colliders = 1 }}\n{MAP}"));
    let mut map = begin(&scenes);
    assert!(map.set_work(A, u32::MAX, u32::MAX).is_err());
    step(&mut map, 0);
    assert_eq!(map.arrival(&A), Some(Tick(2)));
    let extra = WEST
        .replace("health.now = 50", "health.now = 50\nsolid = {}")
        .replace("[entities.tree]", "[entities.tree]\nsolid = {}");
    scenes.reload_map(&mut map, &Edits::new().write("scenes/fields/0_0.toml", &extra)).unwrap();
    assert_eq!(map.arrival(&A), Some(Tick(4)));
    for tick in 1..=2 {
        step(&mut map, tick);
    }
    let cart = map.world.find("cart").unwrap();
    let new = format!("budget = {{ colliders = 2 }}\n{MAP}");
    let changes = scenes.reload_map(&mut map, &Edits::new().write("maps/main.toml", new)).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(map.arrival(&A), Some(Tick(3)));
    let mut map = again(&map, &scenes);
    let batch = map.pending().next().unwrap();
    assert_eq!((batch.from.colliders, batch.count.colliders), (1, 2));
    assert_eq!(batch.count.entities, 0);
    assert_eq!(step(&mut map, 3), [Event::Came { cell: A, ticks_away: 0 }]);
    assert_eq!(map.world.find("cart"), Some(cart));
}

#[test]
fn moving_a_name_between_files_preserves_its_handle_and_game_edits() {
    let mut scenes = files(MAP);
    let mut map = begin(&scenes);
    for tick in 0..=2 {
        step(&mut map, tick);
    }
    let tree = map.world.find("tree").unwrap();
    map.world.insert(tree, Health { now: 18, most: 30 });
    eye(&mut map, 150.);
    for tick in 3..=5 {
        step(&mut map, tick);
    }
    eye(&mut map, 190.);
    step(&mut map, 6);
    assert!(!map.is_live(&A));
    let west = WEST.replace("[entities.tree]\nat = [40, 0, 50]", "");
    let east = format!("{EAST}\n[entities.tree]\nat = [180,0,50]");
    let edits = Edits::new().write("scenes/fields/0_0.toml", west).write("scenes/fields/1_0.toml", east);
    scenes.reload_map(&mut map, &edits).unwrap();
    assert_eq!(map.world.find("tree"), Some(tree));
    assert_eq!(map.owner(tree), Some(&B));
    assert_eq!(map.world.get::<Health>(tree).unwrap().now, 18);
    assert_eq!(place(&map.world, "tree")[0], 180.);
    again(&map, &scenes);
}

#[test]
fn bad_parent_chains_and_non_optional_crossings_name_the_offending_field() {
    let scenes = Scenes::from_texts([
        ("maps/fields.toml", "cell = 10\nnear = 4\nahead = 10\ncells = \"fields/*\""),
        ("scenes/fields/0_0.toml", "[entities.one]\nparent = \"two\"\nhunts = \"two\""),
        ("scenes/fields/1_0.toml", "[entities.two]\nparent = \"one\"\ngun.owner = \"onee\""),
    ]);
    let faults = scenes.check(&types());
    assert!(faults.iter().any(|fault| fault.cause.contains("lead back")));
    assert!(faults.iter().any(|fault| fault.cause.contains("one.hunts") && fault.fix.contains("Option<Entity>")));
    let missing = faults.iter().find(|fault| fault.cause.contains("onee")).unwrap();
    assert_eq!(missing.line, 3);
    assert!(missing.fix.contains("one"));
}

#[test]
fn a_marker_on_a_game_spawn_keeps_its_parent_until_release() {
    let scenes = files(MAP);
    let mut map = begin(&scenes);
    for tick in 0..=2 {
        step(&mut map, tick);
    }
    let cart = map.world.find("cart").unwrap();
    let rider = map.world.spawn("rider");
    map.world.attach(rider, Some(cart)).unwrap();
    map.world.insert(rider, Stays(true));
    eye(&mut map, 300.);
    step(&mut map, 3);
    assert_eq!(map.world.parent(rider), Some(cart));
    map.world.remove::<Stays>(rider);
    step(&mut map, 4);
    assert!(!map.world.contains(cart));
    assert_eq!(map.world.parent(rider), None);
    let mut map = again(&map, &scenes);
    eye(&mut map, 50.);
    for tick in 5..=7 {
        step(&mut map, tick);
    }
    assert_eq!(map.world.parent(rider), Some(cart));
}

#[test]
fn a_busy_map_starts_each_cell_with_its_tiles_nearest_first() {
    let scenes = files(&MAP.replace("near = 8", "near = 70\nbudget.tiles = 2"));
    let mut map = begin(&scenes);
    let west = Cell::Grid(-2, 0);
    for cell in [A, B, west.clone()] {
        map.set_work(cell, 0, 4).unwrap();
    }
    eye(&mut map, 150.);
    step(&mut map, 0);
    let first =
        |map: &Map, cell: &Cell| map.pending().find(|batch| batch.arriving && &batch.cell == cell).unwrap().tick;
    assert_eq!(first(&map, &B), Tick(2));
    assert_eq!(first(&map, &A), Tick(4));
    assert_eq!(map.arrival(&B), Some(Tick(3)));
    assert_eq!(map.arrival(&A), Some(Tick(5)));
    let mut restored = again(&map, &scenes);
    for map in [&mut map, &mut restored] {
        for tick in 1..=5 {
            step(map, tick);
            assert_eq!(map.world.find("lamp").is_some(), tick >= 2);
            assert_eq!(map.world.find("cart").is_some(), tick >= 4);
        }
        // The two departing cells could otherwise fill the next four ticks.
        eye(map, -150.);
        step(map, 6);
        assert_eq!(first(map, &west), Tick(8));
        for tick in 7..=11 {
            let mut tiles = 0;
            map.step_with(Tick(tick), |batch| tiles += batch.count.tiles).unwrap();
            assert!(tiles <= 2);
        }
        assert!(map.is_live(&west));
        assert!(!map.is_live(&A) && !map.is_live(&B));
    }
    assert_eq!(state_hash(&map), state_hash(&restored));
}

#[test]
fn a_worker_uses_file_handles_and_only_publishes_at_the_scheduled_tick() {
    let scenes = files(&MAP.replace("ahead = 2", "ahead = 2\nbudget.tiles = 3"));
    let mut map = begin(&scenes);
    map.set_work(A, 1, 5).unwrap();
    let empty = save(&map);
    let make = |source: &agentengine_scene::map::CellFiles, cell: &Cell| {
        let world = source.world([cell, &B])?;
        if *cell == A {
            let cart = world.find("cart").unwrap();
            assert_eq!(source.owner(cart), Some(&A));
            assert_eq!(world.get::<Gun>(cart).unwrap().owner, world.find("lamp"));
        }
        Ok(Arc::new(world))
    };
    map.prepare_cells(make).unwrap();
    assert_eq!(empty, save(&map));
    let product = |map: &Map| map.prepared::<World>().find_map(|(cell, ready)| (*cell == A).then_some(ready));
    step(&mut map, 0);
    let mut copy = map.clone();
    for tick in 1..=2 {
        assert!(product(&map).is_none());
        step(&mut map, tick);
        step(&mut copy, tick);
    }
    let ready = product(&map).unwrap();
    assert!(Arc::ptr_eq(&ready, &product(&copy).unwrap()));
    assert_eq!(map.installed(&A).tiles, 3);
    assert_eq!(ready.find("cart"), map.world.find("cart"));
    assert!(map.world.find("lamp").is_none());
    let mut restored = again(&map, &scenes);
    assert!(!restored.has_worker());
    restored.prepare_cells(make).unwrap();
    assert_eq!(restored.installed(&A).tiles, 3);
    assert_eq!(product(&restored).unwrap().find("cart"), ready.find("cart"));
    for own in [&mut map, &mut restored] {
        step(own, 3);
        assert_eq!(own.installed(&A).tiles, 5);
        eye(own, 350.);
        step(own, 4);
        assert_eq!(own.installed(&A).tiles, 2);
        step(own, 5);
        assert!(product(own).is_none());
        assert_eq!(own.installed(&A).tiles, 0);
    }
    assert_eq!(state_hash(&map), state_hash(&restored));
}

#[test]
fn a_failure_of_the_cell_worker_stops_before_the_first_entity_is_installed() {
    let mut map = begin(&files(MAP));
    map.prepare_cells(|_, cell| {
        if *cell == A {
            return Err(agentengine_core::Fault::new("bad field").fix("repair the field"));
        }
        Ok(Arc::new(()))
    })
    .unwrap();
    step(&mut map, 0);
    step(&mut map, 1);
    let before = state_hash(&map);
    assert_eq!(map.step(Tick(2)).unwrap_err().cause, "bad field");
    assert_eq!(state_hash(&map), before);
    assert!(map.world.find("cart").is_none());
    map.prepare_cells(|_, _| Ok(Arc::new(()))).unwrap();
    step(&mut map, 2);
    assert!(map.world.find("cart").is_some());
}

#[test]
fn indexed_colliders_arrive_with_their_entities_under_the_shared_limit() {
    let mut scenes = files(&format!("budget = {{ colliders = 1 }}\n{MAP}"));
    let extra = WEST
        .replace("health.now = 50", "health.now = 50\nsolid = {}")
        .replace("[entities.tree]", "[entities.tree]\nsolid = {}");
    let mut map = begin(&scenes);
    let old = map.work(&A).unwrap();
    map.set_work(A, old.0, 0).unwrap();
    scenes.reload_map(&mut map, &Edits::new().write("scenes/fields/0_0.toml", extra)).unwrap();
    assert_eq!(map.work(&A).unwrap().0, 3);
    for tick in 0..=4 {
        step(&mut map, tick);
        let seen = ["gate", "cart.wheel", "tree"].iter().filter(|name| map.world.find(name).is_some()).count();
        assert_eq!(seen, tick.saturating_sub(1) as usize);
        map = again(&map, &scenes);
    }
}
