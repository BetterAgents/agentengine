use super::*;
use agentengine_reflect::{find, json, load, parse, save, state_hash, write};

fn hills() -> Cells {
    let mut cells = Cells::default();
    cells.fill([-20, -3, -9], [50, 9, 40], "stone");
    cells.fill([-20, 6, -9], [50, 1, 40], "grass");
    cells.clear_ball(Vec3::new(1., 5., 2.), 3.5);
    cells.set([3, 30, 200], "lamp");
    cells
}

#[test]
fn the_way_to_the_blocks_does_not_matter() {
    let (mut one, mut two) = (Cells::default(), Cells::default());
    one.fill([-3, -3, -3], [20, 20, 20], "grass");
    one.set([0, 0, 0], "stone");
    two.set([0, 0, 0], "stone");
    two.set([500, 50, -70], "gone");
    for cell in (-3..17).flat_map(|x| (-3..17).flat_map(move |y| (-3..17).map(move |z| [x, y, z]))) {
        if cell != [0, 0, 0] {
            two.set(cell, "grass");
        }
    }
    assert!(one != two && state_hash(&one) != state_hash(&two));
    assert_eq!(two.clear([500, 50, -70]).as_deref(), Some("gone"));
    assert_eq!((state_hash(&one), &one), (state_hash(&two), &two));
    assert_eq!(save(&one), save(&two));
    assert_eq!((one.count(), one.bounds()), (8000, Some(([-3; 3], [20; 3]))));
    // A copy shares all chunks but the one that changes.
    let before = one.clone();
    one.set([1, 1, 1], "stone");
    assert!(before != one && before == two && state_hash(&before) == state_hash(&two));
    let shared = before.chunks.values().zip(one.chunks.values()).filter(|(a, b)| Arc::ptr_eq(a, b)).count();
    assert_eq!(shared, one.chunks.len() - 1);
}

/// The place of each name and of each cell counts.
#[test]
fn other_blocks_have_another_hash() {
    let of = |blocks: &[(Cell, &str)]| {
        let mut cells = Cells::default();
        blocks.iter().for_each(|(at, kind)| cells.set(*at, kind));
        state_hash(&cells)
    };
    let all = [
        of(&[]),
        of(&[([0, 0, 0], "a")]),
        of(&[([0, 0, 0], "b")]),
        of(&[([1, 0, 0], "a")]),
        of(&[([0, 1, 0], "a")]),
        of(&[([0, 0, 1], "a")]),
        of(&[([16, 0, 0], "a")]),
        of(&[([0, 0, 0], "a"), ([1, 0, 0], "b")]),
        of(&[([0, 0, 0], "b"), ([1, 0, 0], "a")]),
        of(&[([0, 0, 0], "a"), ([1, 0, 0], "a")]),
    ];
    assert_eq!(all.iter().collect::<BTreeSet<_>>().len(), all.len());
}

#[test]
fn a_save_holds_the_same_blocks_in_few_letters() {
    let cells = hills();
    let text = save(&cells);
    let again = load::<Cells>(&text).unwrap().0;
    assert_eq!((state_hash(&again), &again), (state_hash(&cells), &cells));
    assert_eq!(save(&again), text);
    let mut flat = Cells::default();
    flat.fill([0, 0, 0], [16, 8, 16], "stone");
    assert_eq!(flat.to_save(), json!({ "kinds": ["stone"], "chunks": { "0,0,0": "2048a2048." } }));
    // Names are in the save, so a new kind before them changes nothing.
    let mut many = Cells::default();
    for n in 0..800 {
        many.set([n % 40, n / 40, 3], &format!("kind{n}"));
    }
    let again = load::<Cells>(&save(&many)).unwrap().0;
    assert_eq!(again.get([799 % 40, 799 / 40, 3]), Some("kind799"));
    assert_eq!(again, many);
    assert_eq!([0, 25, 26, 51, 52, 701, 702].map(letters), ["a", "z", "Aa", "Az", "Ba", "Zz", "AAa"]);
}

#[test]
fn boxes_in_a_file() {
    let cells: Cells = parse(&json!([
        { "at": [0, 0, 0], "size": [20, 4, 20], "kind": "stone" },
        { "at": [2, 2, 2], "size": [3, 2, 3] },
        { "at": [3, 2, 3], "kind": "lamp" },
    ]))
    .unwrap();
    assert_eq!(cells.count(), 20 * 4 * 20 - 18 + 1);
    assert_eq!([[3, 2, 3], [2, 3, 2], [2, 1, 2]].map(|at| cells.get(at)), [Some("lamp"), None, Some("stone")]);
    assert_eq!(
        cells.to_value(),
        json!({ "at": [0, 0, 0], "size": [20, 4, 20], "count": { "lamp": 1, "stone": 1582 } })
    );
    for (wrong, told) in [
        (json!([{ "at": [0, 0, 0], "size": [0, 1, 1], "kind": "a" }]), "0: a box of [0, 1, 1]"),
        (json!([{ "at": [i32::MAX, 0, 0], "size": [2, 1, 1], "kind": "a" }]), "is not possible"),
        (json!([{ "at": [0, 0, 0], "kind": "" }]), "cannot be the name of a kind"),
        (json!([{ "at": [0, 0, 0], "knd": "a" }]), "knd"),
        (json!("stone"), "a list of boxes"),
        (json!({ "kinds": ["a"], "chunks": { "0,0,0": "4096b" } }), "chunks/0,0,0: there is no kind number 1, only 1"),
        (json!({ "kinds": ["a"], "chunks": { "0,0,0": "4095a" } }), "4095 cells and not 4096"),
        (json!({ "kinds": ["a"], "chunks": { "0,0,0": "4096a." } }), "more than 4096"),
        (json!({ "kinds": ["a"], "chunks": { "0,0,0": "99999999999999999999a" } }), "a run is longer"),
        (json!({ "kinds": ["a"], "chunks": { "0,0": "4096a" } }), "three whole numbers"),
    ] {
        let fault = parse::<Cells>(&wrong).unwrap_err().to_string();
        assert!(fault.contains(told), "{fault}");
    }
}

#[test]
fn one_block_by_its_path() {
    let mut cells = Cells::default();
    write(&mut cells, "-40,70,3", "\"stone\"").unwrap();
    assert_eq!(cells.get([-40, 70, 3]), Some("stone"));
    assert_eq!(find(&cells, "-40,70,3").unwrap()[0].1, json!("stone"));
    write(&mut cells, "-40,70,3", "\".\"").unwrap();
    assert_eq!((cells.is_empty(), &cells), (true, &Cells::default()));
    assert!(write(&mut cells, "1,2", "\"stone\"").is_err());
}

/// A few letters can ask for a whole world.
#[test]
fn a_stranger_pays_for_what_is_made() {
    let read = |value: &Value, room: usize| {
        let mut reader = Reader::strict().finite().room(room);
        let cells = Cells::from_value(value, &mut reader);
        reader.finish().map(|()| cells.unwrap())
    };
    let huge = json!([{ "at": [0, 0, 0], "size": [LONGEST, LONGEST, LONGEST], "kind": "a" }]);
    assert!(read(&huge, 1 << 30).is_err());
    let small = json!([{ "at": [0, 0, 0], "size": [17, 1, 1], "kind": "a" }]);
    let name = size_of::<(String, u64)>() + 1;
    assert!(read(&small, 2 * HELD + name).is_ok());
    assert!(read(&small, 2 * HELD + name - 1).is_err());
    let text: String = (0..ALL / 2).map(|_| ".a").collect();
    let chunks: BTreeMap<String, String> = (0..9).map(|n| (format!("{n},0,0"), text.clone())).collect();
    let many = json!({ "kinds": ["a"], "chunks": chunks });
    let cells = read(&many, 9 * HELD + name).unwrap();
    assert!(read(&many, 9 * HELD).is_err());
    assert!(cells.more_bytes(Cost::Hold) >= cells.to_save().to_string().len());
    let mut cells = cells;
    for (path, room, fits) in [("1,1,1", 0, true), ("900,0,0", HELD - 1, false), ("900,0,0", HELD, true)] {
        let mut reader = Reader::strict().finite().room(room);
        cells.set_at(&[path], &json!("a"), &mut reader);
        assert_eq!(reader.finish().is_ok(), fits, "{path} {room}");
    }
}

#[test]
fn a_ball_takes_what_has_its_middle_inside() {
    let mut cells = Cells::default();
    cells.fill_ball(Vec3::new(0.5, 0.5, 0.5), 1., "stone");
    assert_eq!(cells.count(), 7);
    let gone = cells.clear_ball(Vec3::new(0.5, 1.5, 0.5), 0.1);
    assert_eq!(gone, [([0, 1, 0], "stone".to_owned())]);
    for radius in [0., -1., f32::NAN] {
        assert!(cells.clear_ball(Vec3::new(0.5, 0.5, 0.5), radius).is_empty());
    }
    cells.fill_ball(Vec3::new(f32::INFINITY, 0., 0.), 2., "stone");
    assert_eq!(cells.count(), 6);
}

#[test]
fn a_wide_hole_costs_what_is_there() {
    let started = std::time::Instant::now();
    let mut cells = Cells::default();
    cells.fill([-20, 0, 0], [40, 1, 1], "stone");
    cells.set([i32::MAX; 3], "stone");
    cells.set([i32::MIN; 3], "stone");
    let long = i32::MAX / 2;
    cells.clear_box([1, -long, -long], [i32::MAX; 3]);
    assert_eq!(cells.iter().count(), 23);
    assert!(cells.iter().all(|(cell, kind)| cells.get(cell) == Some(kind)));
    assert_eq!(cells.count(), 21 + 2, "only what lies from 1 on has gone");
    assert_eq!(cells.in_ball(Vec3::new(-20., 0.5, 0.5), 1e9).count(), 21);
    assert_eq!(cells.clear_ball(Vec3::ZERO, 1e9).len(), 21);
    assert_eq!(cells.clear_ball(Vec3::ZERO, f32::INFINITY).len(), 2);
    assert!(cells.is_empty());
    // One after the other it would take minutes.
    assert!(started.elapsed().as_secs() < 5);
}

/// A game can make names up, and has to get them back. A stranger can not.
#[test]
fn a_game_gets_back_every_name_that_it_gave() {
    let long = "a".repeat(300);
    let mut cells = Cells::default();
    (0..2000).for_each(|i| cells.set([i, 0, 0], &format!("kind{i}")));
    cells.set([0, 1, 0], &long);
    assert!(load::<Cells>(&save(&cells)).unwrap() == (cells.clone(), Vec::<String>::new()));
    for value in [json!([{ "at": [0, 0, 0], "kind": long }]), cells.to_save()] {
        let mut reader = Reader::strict().finite();
        Cells::from_value(&value, &mut reader);
        assert!(reader.finish().is_err());
    }
}

#[test]
fn names_that_no_block_has_any_more_take_no_place() {
    let mut cells = Cells::default();
    (0..FEW).for_each(|i| cells.set([0, 0, 0], &format!("kind{i}")));
    let mut reader = Reader::strict().finite();
    cells.set_at(&["0,0,0"], &json!("new"), &mut reader);
    reader.finish().unwrap();
    assert_eq!(cells.get([0, 0, 0]), Some("new"));

    cells.set([5, 0, 0], "old");
    (0..LAST + 5).for_each(|i| cells.set([0, 0, 0], &format!("other{i}")));
    let last = format!("other{}", LAST + 4);
    assert_eq!((cells.get([0, 0, 0]), cells.get([5, 0, 0])), (Some(last.as_str()), Some("old")));
    assert!(cells.names.len() < 2 * FEW);
}
