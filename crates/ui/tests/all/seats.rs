//! Pages that belong to one of several players.
use crate::common::*;
use agentengine_core::{Rect2, Vec2};
use agentengine_ui::*;

const PADS: [(usize, Device); 2] = [(1, Device::Gamepad), (2, Device::Gamepad)];

impl Stage {
    fn pad_of(&mut self, player: usize, button: Pad) -> bool {
        let used = self.ui.input_by(player, Event::Pad { button, down: true });
        self.ui.input_by(player, Event::Pad { button, down: false });
        used
    }
    /// The widgets with a focus, one for each page that has one.
    fn focused(&self) -> Vec<String> {
        let tree = self.ui.tree();
        tree.0.iter().filter(|widget| widget.is(State::Focused)).map(|widget| widget.path.clone()).collect()
    }
}

/// A page for each of these players side by side, with what they did, and one below for anybody.
#[derive(Default)]
struct Table {
    seats: Vec<usize>,
    shared: bool,
    did: Vec<String>,
}
impl Table {
    fn of(seats: &[usize]) -> Self {
        Self { seats: seats.to_vec(), ..Self::default() }
    }
    fn describe(&mut self, ui: &mut Ui) {
        let Self { seats, shared, did } = self;
        ui.row(|ui| {
            for who in seats.iter() {
                ui.for_player(*who, |ui| {
                    ui.id(format!("p{who}")).panel(|ui| {
                        for name in ["Red", "Blue", "Green"] {
                            if ui.button(name).clicked() {
                                did.push(format!("{who} {name}"));
                            }
                        }
                    });
                    if ui.back() {
                        did.push(format!("{who} back"));
                    }
                });
            }
        });
        if *shared && ui.button("Start").clicked() {
            did.push("start".into());
        }
    }
    fn take(&mut self) -> Vec<String> {
        std::mem::take(&mut self.did)
    }
}

#[test]
fn two_pages_are_open_at_once_and_each_has_its_own_focus() {
    let (mut stage, mut table) = (stage(), Table::of(&[1, 2]));
    stage.ui.players(&PADS);
    stage.frame(|ui| table.describe(ui));
    assert_eq!(stage.focused(), ["p1/red", "p2/red"]);
    assert!(stage.pad_of(2, Pad::Down));
    stage.frame(|ui| table.describe(ui));
    assert_eq!(stage.focused(), ["p1/red", "p2/blue"]);
    // Side by side, but nobody gets into the page of the other one.
    stage.pad_of(1, Pad::Right);
    stage.pad_of(1, Pad::A);
    stage.pad_of(2, Pad::A);
    stage.pad_of(2, Pad::B);
    stage.frame(|ui| table.describe(ui));
    assert_eq!(table.take(), ["1 Red", "2 Blue", "2 back"]);
    assert!(stage.ui.problems().is_empty(), "{:?}", stage.ui.problems());
    let tree = stage.ui.tree().to_string();
    assert!(tree.contains("blue button \"Blue\" of player 2 focused"), "{tree}");
    // Somebody who only looks on.
    assert!(!stage.ui.input(Event::key(Key::Down)) && !stage.ui.input(Event::key(Key::Escape)));
    stage.frame(|ui| table.describe(ui));
    assert_eq!((stage.focused(), table.take().len()), (vec!["p1/red".into(), "p2/blue".into()], 0));
}

#[test]
fn a_stick_moves_only_in_the_page_of_its_player() {
    let (mut stage, mut table) = (stage(), Table::of(&[2]));
    table.shared = true;
    stage.ui.players(&PADS);
    let push = |y: f32| Event::Stick(Vec2::new(0., y));
    // It was pushed before the page came, for a menu or a walk, so it does not count yet.
    stage.ui.input_by(2, push(1.));
    stage.frame(|ui| table.describe(ui));
    stage.wait(1., |ui| table.describe(ui));
    assert_eq!(stage.focused()[0], "p2/red");
    stage.ui.input_by(2, push(0.));
    stage.ui.input_by(2, push(1.));
    stage.ui.input_by(1, push(-1.));
    stage.frame(|ui| table.describe(ui));
    assert_eq!(stage.focused(), ["p2/blue", "start"]);
    stage.wait(1., |ui| table.describe(ui));
    assert_eq!(stage.focused(), ["p2/green", "start"], "held, it goes on");
    stage.ui.input_by(2, push(0.));
    stage.pad_of(1, Pad::A);
    stage.frame(|ui| table.describe(ui));
    assert_eq!(table.take(), ["start"], "what is for anybody is for whoever has no page");
    // Their page goes while they push: they move nothing in what comes next.
    stage.ui.input_by(2, push(-1.));
    table.seats.clear();
    stage.wait(1., |ui| table.describe(ui));
    assert_eq!(stage.focused(), ["start"]);
}

#[test]
fn a_page_whose_player_goes_is_for_anybody_until_they_come_back() {
    let (mut stage, mut table) = (stage(), Table::of(&[2]));
    stage.ui.players(&PADS);
    stage.frame(|ui| table.describe(ui));
    stage.pad_of(2, Pad::Down);
    stage.ui.input_by(2, Event::Pad { button: Pad::Down, down: true });
    assert!(!stage.pad_of(1, Pad::A), "so the game hears it");
    stage.frame(|ui| table.describe(ui));
    assert_eq!((stage.focused(), table.take().len()), (vec!["p2/green".into()], 0));
    // The battery dies, and the button that was down never comes up.
    stage.ui.players(&PADS[..1]);
    stage.wait(1., |ui| table.describe(ui));
    assert_eq!(stage.focused(), ["p2/green"], "where it was");
    assert!(stage.pad_of(1, Pad::Up) && stage.pad_of(1, Pad::A) && stage.ui.input(Event::key(Key::Enter)));
    stage.frame(|ui| table.describe(ui));
    assert_eq!(table.take(), ["2 Blue", "2 Blue"]);
    assert!(!stage.ui.tree().to_string().contains("player"));
    stage.ui.players(&PADS);
    stage.frame(|ui| table.describe(ui));
    assert_eq!(stage.focused(), ["p2/blue"]);
    assert!(!stage.pad_of(1, Pad::A) && stage.pad_of(2, Pad::A));
    // Nobody has a place at all, as in a game for one.
    stage.ui.players(&[]);
    stage.frame(|ui| table.describe(ui));
    assert!(stage.pad(Pad::A));
}

#[test]
fn the_mouse_is_in_the_hands_of_whoever_has_the_keyboard() {
    let (mut stage, mut table) = (stage(), Table::of(&[1, 2]));
    table.shared = true;
    stage.ui.players(&[(1, Device::Keyboard), (2, Device::Gamepad)]);
    stage.frame(|ui| table.describe(ui));
    let mut click = |path: &str, table: &mut Table| {
        let at = stage.center(path);
        stage.ui.input_by(1, Event::Pointer(at));
        stage.frame(|ui| table.describe(ui));
        let hovered = stage.ui.tree().0.into_iter().find(|widget| widget.is(State::Hovered)).map(|one| one.path);
        let taker = stage.ui.taker_by(1, &Event::Button { button: Button::Left, down: true }).map(|taker| taker.why);
        let used = stage.ui.input_by(1, Event::Button { button: Button::Left, down: true });
        stage.ui.input_by(1, Event::Button { button: Button::Left, down: false });
        stage.frame(|ui| table.describe(ui));
        (hovered, taker, used, table.take())
    };
    assert_eq!(click("p1/blue", &mut table), (Some("p1/blue".into()), Some(Why::Pointer), true, vec!["1 Blue".into()]));
    let (_, taker, used, did) = click("p2/blue", &mut table);
    assert_eq!((taker, used, did.len()), (Some(Why::Theirs), true, 0), "the game does not get it either");
    assert_eq!(click("start", &mut table).3, ["start"]);
    assert_eq!(stage.focused(), ["p1/blue", "p2/red", "start"], "the other focus is where it was");
}

#[test]
fn an_agent_acts_for_whoever_has_the_page() {
    let (mut stage, mut table) = (stage(), Table::of(&[1, 2]));
    stage.ui.players(&PADS);
    stage.frame(|ui| table.describe(ui));
    stage.ui.act("p2/blue", Act::Click).unwrap();
    stage.ui.act_by(1, "p1/green", Act::Click).unwrap();
    stage.ui.act("p2/green", Act::Focus).unwrap();
    stage.frame(|ui| table.describe(ui));
    assert_eq!(table.take(), ["2 Blue", "1 Green"]);
    assert_eq!(stage.focused(), ["p1/green", "p2/green"]);
    let fault = refused(stage.ui.act_by(1, "p2/blue", Act::Click));
    assert_eq!(
        fault,
        "`p2/blue` belongs to player 2, and player 1 cannot use it | say `player 2 p2/blue`, or only `p2/blue`"
    );
}

#[test]
fn a_dialog_of_one_player_does_not_stop_another() {
    let mut stage = stage();
    stage.ui.players(&PADS);
    let (mut open, mut did) = ([true, true, false], Vec::new());
    let mut page = |ui: &mut Ui, open: &mut [bool; 3]| {
        if ui.button("Shared").clicked() {
            did.push("shared");
        }
        for who in 1..=2 {
            ui.for_player(who, |ui| {
                ui.modal(format!("Bag {who}"), &mut open[who - 1], |ui| {
                    _ = ui.button("Sword");
                    _ = ui.button("Bow");
                });
            });
        }
        ui.modal("Quit?", &mut open[2], |ui| ui.button("Stay"));
        did.len()
    };
    stage.frame(|ui| _ = page(ui, &mut open));
    stage.pad_of(2, Pad::Down);
    assert!(!stage.ui.input(Event::key(Key::Enter)), "what is for anybody lies below");
    stage.frame(|ui| _ = page(ui, &mut open));
    assert_eq!(stage.focused(), ["bag-1/sword", "bag-2/bow"]);
    stage.pad_of(1, Pad::B);
    stage.frame(|ui| _ = page(ui, &mut open));
    assert_eq!(open, [false, true, false]);
    // One for anybody is above the bag, and everybody hears it.
    open[2] = true;
    stage.frame(|ui| _ = page(ui, &mut open));
    stage.pad_of(2, Pad::B);
    stage.frame(|ui| _ = page(ui, &mut open));
    assert_eq!(open, [false, true, false]);
    stage.pad_of(2, Pad::B);
    let mut count = 0;
    stage.frame(|ui| count = page(ui, &mut open));
    assert_eq!((open, count), ([false; 3], 0));
}

fn push(x: f32, y: f32) -> Event {
    Event::Stick(Vec2::new(x, y))
}

#[test]
fn nothing_below_a_dialog_hears_anything() {
    let mut stage = stage();
    stage.ui.players(&PADS);
    let (mut open, mut did, mut value, mut name) = (false, 0, 5, String::from("a"));
    let mut page = |ui: &mut Ui, open: &mut bool, shared: bool| {
        did += usize::from(ui.button("Delete").clicked() || ui.hold(1.).button("Erase").clicked());
        ui.for_player(1, |ui| ui.id("own").slider("Speed", &mut value, 0..=100));
        ui.text_field("Name", &mut name);
        ui.for_player(if shared { 0 } else { 1 }, |ui| ui.modal("Sure?", open, |ui| _ = ui.button("Yes")));
        (did, value, name.clone())
    };
    stage.frame(|ui| _ = page(ui, &mut open, false));
    assert_eq!(stage.focused(), ["delete", "own"]);
    open = true;
    stage.frame(|ui| _ = page(ui, &mut open, false));
    assert!(!stage.pad_of(2, Pad::A) && !stage.ui.input(Event::key(Key::Enter)));
    assert!(!stage.ui.input_by(2, push(0., 1.)) && !stage.ui.input(Event::Text("x".into())));
    stage.wait(1., |ui| _ = page(ui, &mut open, false));
    assert_eq!(stage.focused(), ["delete", "sure/yes"]);
    // What is held does not go on below it, and not after it.
    open = false;
    stage.frame(|ui| _ = page(ui, &mut open, false));
    stage.ui.input_by(2, push(0., 0.));
    stage.ui.input_by(1, push(1., 0.));
    stage.ui.act("erase", Act::Focus).unwrap();
    stage.ui.input_by(2, Event::Pad { button: Pad::A, down: true });
    open = true;
    stage.frame(|ui| _ = page(ui, &mut open, true));
    stage.wait(2., |ui| _ = page(ui, &mut open, true));
    stage.ui.input_by(1, push(0., 0.));
    open = false;
    let mut told = Default::default();
    stage.wait(1., |ui| told = page(ui, &mut open, true));
    assert_eq!(told, (0, 6, "a".into()));
}

#[test]
fn a_dialog_for_anybody_can_have_a_page_for_each() {
    let (mut stage, mut table, mut open) = (stage(), Table::of(&[1, 2]), true);
    stage.ui.players(&PADS);
    let page = |ui: &mut Ui, table: &mut Table, open: &mut bool| {
        ui.for_player(1, |ui| _ = ui.button("Below"));
        ui.modal("Choose", open, |ui| table.describe(ui));
    };
    stage.frame(|ui| page(ui, &mut table, &mut open));
    assert_eq!(stage.focused(), ["choose/p1/red", "choose/p2/red"]);
    assert!(stage.ui.problems().is_empty(), "{:?}", stage.ui.problems());
    stage.pad_of(1, Pad::A);
    stage.pad_of(2, Pad::Down);
    stage.pad_of(2, Pad::A);
    stage.frame(|ui| page(ui, &mut table, &mut open));
    assert_eq!(table.take(), ["1 Red", "2 Blue"]);
    stage.pad_of(2, Pad::B);
    stage.frame(|ui| page(ui, &mut table, &mut open));
    stage.frame(|ui| page(ui, &mut table, &mut open));
    assert_eq!((open, stage.focused()), (false, vec!["below".to_string()]));
}

#[test]
fn whoever_comes_in_or_goes_takes_what_they_hold_along() {
    let mut stage = stage();
    let (mut did, mut value) = (0, 50);
    let mut page = |ui: &mut Ui| {
        did += usize::from(ui.hold(1.).button("Start").clicked());
        ui.for_player(2, |ui| {
            ui.id("own").slider("Speed", &mut value, 0..=1000);
            did += 10 * usize::from(ui.back());
        });
        (did, value)
    };
    stage.frame(|ui| _ = page(ui));
    stage.ui.act("start", Act::Focus).unwrap();
    // They hold a button, and get a place meanwhile.
    stage.ui.input(Event::Pad { button: Pad::A, down: true });
    stage.wait(0.5, |ui| _ = page(ui));
    stage.ui.players(&PADS[..1]);
    let mut told = (0, 0);
    stage.wait(1., |ui| told = page(ui));
    assert_eq!(told, (1, 50));
    assert!(stage.ui.input_by(1, Event::Pad { button: Pad::A, down: false }), "the press was not for the game");
    // A stick that is pushed for a walk moves nothing in the page that comes with the place.
    stage.ui.input(push(1., 0.));
    stage.ui.players(&PADS);
    stage.frame(|ui| _ = page(ui));
    stage.ui.input_by(2, push(0.98, 0.));
    stage.wait(1., |ui| told = page(ui));
    assert_eq!(told, (1, 50));
    stage.ui.input_by(2, push(0., 0.));
    // A tap, and then the battery dies while they hold it.
    stage.pad_of(2, Pad::Right);
    stage.ui.input_by(2, Event::Pad { button: Pad::Right, down: true });
    stage.ui.players(&PADS[..1]);
    stage.wait(1., |ui| told = page(ui));
    assert_eq!(told, (1, 52));
    stage.ui.players(&PADS);
    stage.frame(|ui| _ = page(ui));
    stage.pad_of(2, Pad::B);
    stage.ui.players(&PADS[..1]);
    stage.frame(|ui| told = page(ui));
    assert_eq!(told, (11, 52), "a press of the same moment counts");
}

#[test]
fn the_mouse_changes_nothing_on_the_page_of_another_player() {
    let mut stage = stage();
    let (mut names, mut dropped) = ([String::new(), String::new()], Vec::new());
    let mut page = |ui: &mut Ui| {
        ui.row(|ui| {
            for who in 1..=2 {
                ui.for_player(who, |ui| {
                    ui.id(format!("p{who}")).width(300).column(|ui| {
                        let slot = ui.id("slot").drag(who as u64).slot(who as u64, |ui| ui.label("x"));
                        dropped.extend(slot.dropped().map(|it| (who, it)));
                        ui.text_field("Name", &mut names[who - 1]);
                        ui.id("rows").height(100).scroll(|ui| {
                            for row in 0..20 {
                                _ = ui.button(format!("Row {row}"));
                            }
                        });
                    });
                });
            }
        });
        _ = ui.tip("What it is").button("Shared");
        dropped.clone()
    };
    stage.ui.players(&[(1, Device::Keyboard), (2, Device::Gamepad)]);
    stage.frame(|ui| _ = page(ui));
    let fault = refused(stage.ui.act_by(1, "p1/slot", Act::DragTo("p2/slot".into())));
    assert!(fault.contains("belongs to player 2"), "{fault}");
    let (from, to) = (stage.center("p1/slot"), stage.center("p2/slot"));
    for event in [
        Event::Pointer(from),
        Event::Button { button: Button::Left, down: true },
        Event::Pointer(to),
        Event::Button { button: Button::Left, down: false },
        Event::Pointer(stage.center("p2/rows")),
        Event::Wheel(Vec2::new(0., -2.)),
    ] {
        stage.ui.input_by(1, event);
        stage.frame(|ui| _ = page(ui));
    }
    let before = stage.center("p2/rows/row-0");
    let mut did = Vec::new();
    stage.wait(1., |ui| did = page(ui));
    assert_eq!((stage.center("p2/rows/row-0"), did.len()), (before, 0));
    // One tip, also when the mouse was on the own page before.
    for path in ["p1/name", "shared"] {
        let at = stage.center(path);
        stage.ui.input_by(1, Event::Pointer(at));
        stage.wait(2., |ui| _ = page(ui));
    }
    assert_eq!(stage.ui.tree().0.iter().filter(|widget| widget.role == Role::Tooltip).count(), 1);
    // Both are in a field. The window writes where the keyboard is.
    stage.ui.act("p1/name", Act::Focus).unwrap();
    stage.ui.act("p2/name", Act::Focus).unwrap();
    for _ in 0..3 {
        stage.ui.input_by(1, Event::Text("a".into()));
        stage.frame(|ui| _ = page(ui));
        let caret = stage.ui.caret().unwrap().position;
        assert!(caret.x < stage.center("p2").x - 150., "{caret:?}");
    }
    // Without a player at the keyboard the mouse is for all.
    stage.ui.players(&PADS);
    stage.frame(|ui| _ = page(ui));
    let at = stage.center("p2/rows");
    stage.ui.input(Event::Pointer(at));
    assert!(stage.ui.input(Event::Wheel(Vec2::new(0., -2.))));
    stage.wait(1., |ui| _ = page(ui));
    assert!(stage.center("p2/rows/row-0") != before);
}

/// What a player has on the screen: at the edges, over a thing of the world, and a dialog.
fn hud(ui: &mut Ui, open: bool, seen: &mut Vec<(Vec2, Option<Vec2>)>) {
    seen.push((ui.size(), ui.pointer()));
    ui.anchor(Anchor::TopRight).panel(|ui| ui.label("Health"));
    ui.anchor(Anchor::BottomRight).panel(|ui| {
        let mut color = 1;
        ui.width(200).tip("Of the coat").dropdown("Colour", &mut color, &["Red", "Blue", "Green"]);
    });
    ui.at(40, 90).panel(|ui| ui.label("here"));
    ui.panel(|ui| ui.label("In the corner"));
    ui.modal("Bag", &mut { open }, |ui| {
        ui.paragraph("A long line, that has to be broken where the view ends and not where the window ends.");
        let _ = ui.button("Drop");
    });
}

#[test]
fn a_view_is_a_window_of_its_own() {
    // Beside each other, and the second one reaches the edges of the screen that are not safe.
    let parts = [[0., 0., 635., 720.], [645., 0., 635., 720.]]
        .map(|[x, y, w, h]| Rect2 { position: Vec2::new(x, y), size: Vec2::new(w, h) });
    let rects = |stage: &Stage, start: &str| -> Vec<_> {
        let tree = stage.ui.tree();
        tree.0.iter().filter_map(|w| Some((w.path.strip_prefix(start)?.to_owned(), w.rect))).collect()
    };
    for open in [false, true] {
        let mut both = stage();
        both.screen.safe = [0., 10., 50., 30.];
        both.ui.views(&[(1, parts[0]), (2, parts[1])]);
        both.ui.players(&PADS);
        let mut seen = Vec::new();
        both.ui.input(Event::Pointer(Vec2::new(700., 300.)));
        both.frame(|ui| {
            seen.clear();
            for who in [1, 2] {
                ui.in_view(who, |ui| hud(ui, open, &mut seen));
            }
            assert_eq!(ui.in_view(3, |_| ()), None, "there is no part for a third one");
            assert_eq!(ui.size(), Vec2::new(1280., 720.));
        });
        assert_eq!(seen, [(parts[0].size, None), (parts[1].size, Some(Vec2::new(55., 300.)))]);
        assert!(both.ui.problems().is_empty(), "{:?}", both.ui.problems());
        for (at, safe) in [[0., 10., 0., 30.], [0., 10., 50., 30.]].into_iter().enumerate() {
            let mut alone = stage();
            (alone.screen.size, alone.screen.safe) = (parts[at].size, safe);
            alone.frame(|ui| hud(ui, open, &mut Vec::new()));
            let mut wanted = rects(&alone, "");
            wanted.iter_mut().for_each(|(_, rect)| rect.position += parts[at].position);
            assert_eq!(rects(&both, &format!("view-{}/", at + 1)), wanted);
            assert!(wanted.len() >= 4 && wanted.iter().any(|(path, _)| path.contains("drop")) == open, "{wanted:?}");
        }
    }
}

#[test]
fn what_opens_in_a_view_stays_in_it() {
    let parts = [[0., 0., 640., 355.], [0., 365., 640., 355.]]
        .map(|[x, y, w, h]| Rect2 { position: Vec2::new(x, y), size: Vec2::new(w, h) });
    let mut stage = stage();
    stage.ui.views(&[(1, parts[0]), (2, parts[1])]);
    stage.ui.players(&PADS);
    let mut page = |ui: &mut Ui| {
        for who in [1, 2] {
            ui.in_view(who, |ui| hud(ui, false, &mut Vec::new()));
        }
    };
    stage.frame(&mut page);
    stage.wait(2., &mut page);
    // An explanation and a menu at the lower edge of the upper view have no room below.
    let tree = stage.ui.tree();
    let tip = tree.0.iter().find(|w| w.role == Role::Tooltip && w.player == 1).unwrap();
    assert!(tip.rect.end().y < 269., "{tree}");
    stage.pad_of(1, Pad::A);
    stage.wait(1., &mut page);
    let tree = stage.ui.tree();
    let rect = |name: &str| tree.0.iter().find(|w| w.path == format!("view-1/colour{name}")).map(|w| w.rect);
    let (field, red, green) = (rect("").unwrap(), rect("/red").unwrap(), rect("/green").unwrap());
    assert!(red.position.y > 0. && green.end().y <= field.position.y, "{tree}");
    assert!(stage.ui.problems().is_empty(), "{:?}", stage.ui.problems());

    // What sticks out of it is found, although it lies in the window.
    stage.frame(|ui| {
        ui.in_view(1, |ui| ui.at(500, 100).width(300).button("Too wide").clicked());
    });
    let problems = stage.ui.problems();
    assert!(problems.iter().any(|p| p.cause.contains("outside of the view by 160 pixels")), "{problems:?}");

    // And without views it has the whole window, under the same name.
    stage.ui.views(&[]);
    stage.frame(&mut page);
    let view = stage.ui.tree().0.iter().find(|w| w.path == "view-2").map(|w| w.rect.size);
    assert_eq!(view, Some(Vec2::new(1280., 720.)));
}

#[test]
fn a_player_can_have_two_pages_in_their_view() {
    let part = Rect2 { position: Vec2::ZERO, size: Vec2::new(640., 720.) };
    let mut stage = stage();
    stage.ui.views(&[(1, part), (2, Rect2 { position: Vec2::new(640., 0.), ..part })]);
    let mut show = |name: Option<&str>| {
        stage.frame(|ui| {
            ui.in_view(1, |ui| ui.at(20, 20).button("Go").clicked());
            if let Some(name) = name {
                ui.id(name);
            }
            ui.in_view(1, |ui| ui.at(20, 90).button("Go").clicked());
        });
        let names: Vec<_> = stage.ui.tree().0.iter().map(|w| w.path.clone()).collect();
        (names, stage.ui.problems())
    };
    let (names, problems) = show(Some("bag"));
    assert!(names.contains(&"view-1/go".into()) && names.contains(&"bag/go".into()), "{names:?}");
    assert!(problems.is_empty(), "{problems:?}");
    assert!(show(None).1.iter().any(|one| one.fix.contains("`id`")), "one name for both is told");
}
