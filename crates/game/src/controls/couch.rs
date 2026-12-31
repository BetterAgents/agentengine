//! A whole game for two people before one picture: what its scripts, its menu, its bots and its window make of them.
use crate::prelude::*;
use crate::run::Screen;
use agentengine_platform::Input;
use agentengine_reflect::json;

#[derive(Clone, Reflect)]
struct Couch {
    at: Vec<f32>,
    jumps: Vec<u32>,
    here: Vec<bool>,
    /// The page on which people come in, with a button that has the focus.
    lobby: bool,
}
#[derive(Clone, Reflect)]
enum Command {
    Walk { who: u32, x: f32 },
    Jump { who: u32 },
    Here { who: u32, here: bool },
    Start,
}
impl Game for Couch {
    const NAME: &str = "couch";
    type Command = Command;
    fn settings(settings: &mut Settings) {
        settings.bindings.axis("right", ["a/d", "pad left x"]).action("jump", ["space", "pad south"]);
    }
    fn new(_: &mut Start) -> Result<Self> {
        Ok(Self { at: vec![0.; 2], jumps: vec![0; 2], here: vec![false; 2], lobby: true })
    }
    fn controls(&self, input: &Controls, send: &mut Vec<Command>) {
        input.join("jump", 2);
        for who in 0..2u32 {
            let own = input.player(who as usize + 1);
            if own.here() != self.here[who as usize] {
                send.push(Command::Here { who, here: own.here() });
            }
            let x = own.axis("right");
            send.extend((x != 0.).then_some(Command::Walk { who, x }));
            send.extend(own.pressed("jump").then_some(Command::Jump { who }));
        }
    }
    fn playtest(&self, bot: &mut Bot) {
        bot.won(self.here == [true, true]);
    }
    fn step(&mut self, step: &mut Step<Command>) {
        for command in step.commands {
            match command {
                Command::Walk { who, x } => self.at[*who as usize] += x,
                Command::Jump { who } => {
                    self.jumps[*who as usize] += 1;
                    step.rumble(1., 0.1).player = Some(*who as usize + 1);
                }
                Command::Here { who, here } => self.here[*who as usize] = *here,
                Command::Start => self.lobby = false,
            }
        }
    }
    fn ui(&self, ui: &mut Ui, send: &mut Vec<Command>) {
        if self.lobby {
            ui.anchor(Anchor::Center).id("lobby").panel(|ui| {
                if ui.autofocus().button("Start").clicked() {
                    send.push(Command::Start);
                }
            });
        }
    }
}

#[test]
fn a_script_plays_for_two_and_a_newcomer_starts_nothing() {
    let mut play = Play::<Couch>::new(1).unwrap();
    play.step(2).press("player 1 pad south").step(1).press("player 2 pad south").step(1);
    assert_eq!(
        (&play.game().jumps[..], &play.game().here[..], play.game().lobby),
        (&[1, 1][..], &[true, true][..], true)
    );
    assert_eq!(play.rumbles().iter().map(|(_, rumble)| rumble.player).collect::<Vec<_>>(), [Some(1), Some(2)]);
    // Now it is a button like any other.
    play.press("player 2 pad south").step(2);
    assert_eq!((play.game().jumps[1], play.game().lobby), (1, false));
    play.axis("player 1 right", 1.).axis("player 2 right", -0.5).step(4);
    assert_eq!(play.game().at, [4., -2.]);
    play.release("player 2").step(3);
    assert_eq!((&play.game().at[..], &play.game().here[..]), (&[7., -2.][..], &[true, false][..]));
    play.hold("player 2").step(1);
    assert!(play.game().here[1]);
    play.check().unwrap();
    let said = play.host.other("controls", &json!({})).unwrap().unwrap();
    assert_eq!(said["players"]["2"], json!({"with": "gamepad", "here": true}), "{said}");
    // Whoever begins anew finds an empty couch.
    play.restart().unwrap().step(1);
    assert_eq!((play.game().here[0], play.game().here[1]), (false, false));
    let said = play.host.other("controls", &json!({})).unwrap().unwrap();
    assert_eq!(said["join"], "player 1 jump", "{said}");
}

#[test]
fn a_trace_says_which_player_it_was() {
    let mut play = Play::<Couch>::new(1).unwrap();
    play.step(2);
    let trace = play
        .trace(|play| {
            play.press("player 1 jump").step(10);
        })
        .unwrap();
    let text = trace.to_string();
    assert!(text.contains("tick 3: here/0 false -> true") && text.contains("still so"), "it brings them in: {text}");
    let mut play = Play::<Couch>::new(1).unwrap();
    play.set("lobby", false).unwrap();
    play.press("player 1 jump").step(1).press("player 2 jump").step(5);
    let trace = play
        .trace(|play| {
            play.press("player 2 pad south").step(10);
        })
        .unwrap();
    let text = trace.to_string();
    assert!(text.contains("player 2 pad south, tick") && text.contains("asked for -> command jump {who: 1}"), "{text}");
    let trace = play
        .trace(|play| {
            play.press("player 1 jump").step(10);
        })
        .unwrap();
    assert!(trace.to_string().contains("command jump {who: 0}"), "{trace}");
}

#[test]
fn in_a_window_two_gamepads_are_two_people() {
    let play = Play::<Couch>::new(1).unwrap();
    let args = crate::args::Args { mute: true, ..Default::default() };
    let mut screen = Screen::new(play.host, &args).unwrap();
    let mut tick = |events: &[Input]| {
        let size = screen.host.size;
        screen.host.describe_ui(size, false).unwrap();
        events.iter().for_each(|event| screen.input(event.clone()));
        let sent = screen.host.describe_ui(size, false).unwrap();
        screen.host.step();
        let game = &screen.host.session.state.game;
        (game.jumps.clone(), game.here.clone(), sent.len())
    };
    let south = |pad, down| Input::PadButton { pad, button: 0, down };
    let pad = |pad, there| Input::Pad { pad, there, maker: Some(1) };
    tick(&[pad(1, true), pad(2, true)]);
    assert_eq!(tick(&[south(2, true)]), (vec![1, 0], vec![true, false], 0), "the first who presses, past the button");
    assert_eq!(tick(&[south(2, false), south(1, true)]), (vec![1, 1], vec![true, true], 0));
    tick(&[south(1, false), pad(2, false)]);
    assert_eq!(tick(&[]).1, [false, true]);
    tick(&[pad(2, true)]);
    assert_eq!(tick(&[]).1, [true, true]);
    assert_eq!(tick(&[south(1, true), south(1, false)]).2, 1, "whoever is in can press the button");
}

#[test]
fn bots_find_both_players() {
    let play = Play::<Couch>::new(1).unwrap();
    let mut controls = play.host.session.controls.clone();
    let mut names = std::collections::BTreeSet::new();
    for _ in 0..3 {
        controls.asks.get().heard = Some(Default::default());
        play.game().controls(&controls, &mut Vec::new());
        let heard = controls.asks.get().heard.take().unwrap();
        heard.actions.iter().for_each(|name| controls.hold(name, None).unwrap());
        names.extend(heard.actions.into_iter().chain(heard.axes));
    }
    let all = ["player 1 jump", "player 1 right", "player 2 jump", "player 2 right"];
    assert_eq!(names.into_iter().collect::<Vec<_>>(), all);
    assert_eq!(controls.players(), [1, 2]);

    let mut play = play;
    let mut ask = json!({"ticks": 600});
    let told = loop {
        let told = play.host.other("bot", &ask).unwrap().unwrap();
        if told["unfinished"] != true {
            break told;
        }
        ask = json!({});
    };
    assert_eq!((&told["end"], play.game().here[1]), (&json!("won"), true), "{told}");
}

#[test]
fn an_agent_finds_the_methods_for_several_people() {
    let told = crate::api::one("Controls", false).unwrap();
    for method in ["pub fn pressed(", "pub fn join(", "pub fn player(", "pub fn here("] {
        assert!(told.contains(method.trim_start_matches("pub fn ")), "{told}");
    }
}
