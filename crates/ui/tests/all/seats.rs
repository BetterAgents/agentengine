//! Pages that belong to one of several players.
use crate::common::*;
use agentengine_core::Vec2;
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
