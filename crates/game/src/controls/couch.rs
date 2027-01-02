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
    /// `closes`: nobody comes in after the lobby. `waits`: and it has no button before somebody is in. `full`: and it
    /// ends by itself when both are.
    door: String,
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
        Ok(Self { at: vec![0.; 2], jumps: vec![0; 2], here: vec![false; 2], lobby: true, door: String::new() })
    }
    fn controls(&self, input: &Controls, send: &mut Vec<Command>) {
        if self.lobby || self.door.is_empty() {
            input.join("jump", 2);
        }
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
        self.lobby &= self.door != "full" || self.here.contains(&false);
    }
    fn ui(&self, ui: &mut Ui, send: &mut Vec<Command>) {
        if self.lobby && (self.door != "waits" || self.here[0]) {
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
fn the_critic_plays_for_two() {
    let alone = |door: &str| {
        let mut play = Play::<Couch>::new(1).unwrap();
        play.set("door", door).unwrap();
        let told = play.host.other("critic", &json!({"alone": 400})).unwrap().unwrap();
        let script = told["script"].as_array().unwrap().iter().map(|line| line.as_str().unwrap());
        let script: Vec<&str> = script.collect();
        let game = play.game();
        assert!(game.here == [true, true] && !game.lobby && game.at[1] != 0., "{door}: {script:?}");
        let at = |line: &str| script.iter().position(|one| *one == line);
        let came = ["press \"jump\"", "press \"player 2 jump\""].map(|line| at(line).expect(line));
        (came, at("act lobby/start click"), script.len())
    };
    // One plays alone for a while, and then there are two.
    let ([first, second], start, all) = alone("");
    assert!(start.unwrap() < first && first + 8 < second && second + 8 < all, "{first} {second} {start:?} {all}");
    // Or both come in before the door closes.
    for door in ["closes", "waits"] {
        let ([first, second], start, _) = alone(door);
        assert!(first < second && second < start.unwrap(), "{door}: {first} {second} {start:?}");
    }
    assert_eq!(alone("full").1, None, "the button has gone");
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

/// A pause that belongs to whoever has pressed it, and a colour for each.
#[derive(Clone, Reflect)]
struct Lounge {
    pause: usize,
    colors: Vec<usize>,
    hits: Vec<String>,
}
#[derive(Clone, Reflect)]
enum Say {
    Pause(usize),
    Color(usize, usize),
    Hit(String),
}
impl Game for Lounge {
    const NAME: &str = "lounge";
    type Command = Say;
    fn settings(settings: &mut Settings) {
        settings.bindings.action("jump", ["space", "pad south"]).action("menu", ["escape", "pad start"]);
    }
    fn new(_: &mut Start) -> Result<Self> {
        Ok(Self { pause: 0, colors: vec![0; 3], hits: Vec::new() })
    }
    fn controls(&self, input: &Controls, send: &mut Vec<Say>) {
        input.join("jump", 3);
        for who in 1..=3 {
            let own = input.player(who);
            send.extend((self.pause == 0 && own.pressed("menu")).then_some(Say::Pause(who)));
            send.extend(own.pressed("jump").then(|| Say::Hit(format!("{who} jumps"))));
        }
    }
    fn step(&mut self, step: &mut Step<Say>) {
        for command in step.commands {
            match command {
                Say::Pause(who) => self.pause = *who,
                Say::Color(who, color) => self.colors[who - 1] = *color,
                Say::Hit(what) => self.hits.push(what.clone()),
            }
        }
    }
    fn ui(&self, ui: &mut Ui, send: &mut Vec<Say>) {
        if self.pause > 0 {
            ui.for_player(self.pause, |ui| {
                ui.id("pause").panel(|ui| {
                    ui.label(format!("{:?}", ui.grip().device));
                    if ui.button("Resume").clicked() || ui.back() {
                        send.push(Say::Pause(0));
                    }
                    if ui.button("Leave").clicked() {
                        send.push(Say::Hit("left".into()));
                    }
                });
            });
            return;
        }
        for who in 1..=3 {
            ui.for_player(who, |ui| {
                let mut color = self.colors[who - 1];
                ui.scope(format!("seat-{who}"), |ui| ui.stepper("Colour", &mut color, 0..=7));
                send.extend((color != self.colors[who - 1]).then_some(Say::Color(who, color)));
            });
        }
    }
}

#[test]
fn a_script_moves_only_in_the_page_of_its_player() {
    let mut play = Play::<Lounge>::new(1).unwrap();
    play.step(1).press("player 1 pad south").step(1).press("player 2 pad south").step(1);
    play.press("player 2 pad right").step(1).press("player 2 pad right").press("player 1 pad right").step(1);
    assert_eq!(play.game().colors, [1, 2, 0], "two choose at the same time");
    play.press("player 2 pad start").step(1);
    assert_eq!(play.game().pause, 2);
    play.press("player 1 pad down").press("player 1 pad east").press("player 1 pad south").step(1);
    assert_eq!((play.game().pause, &play.game().hits[2..]), (2, &["1 jumps".to_string()][..]), "the game hears them");
    let tree = play.host.other("ui", &json!({})).unwrap().unwrap().to_string();
    assert!(tree.contains("of player 2 focused") && tree.contains("Pad"), "{tree}");
    let fault = play.host.act("player 1 pause/leave", agentengine_ui::Act::Click).unwrap_err();
    assert!(fault.cause.contains("belongs to player 2"), "{fault}");
    assert!(play.host.act("player 3 pause/leave", agentengine_ui::Act::Click).unwrap_err().cause.contains("nobody"));
    play.host.act("player 2 pause/leave", agentengine_ui::Act::Click).unwrap();
    // The click has left the focus there.
    play.press("player 2 pad south").step(1);
    assert_eq!((play.game().pause, &play.game().hits[3..]), (2, &["left".to_string(), "left".to_string()][..]));
    // The battery dies, and the other one goes on.
    play.release("player 2").step(1).press("player 1 pad east").step(1);
    assert_eq!(play.game().pause, 0);
}

#[test]
fn a_new_gamepad_gets_the_place_of_whoever_is_away() {
    let mut play = Play::<Lounge>::new(1).unwrap();
    play.step(1).press("new pad south").step(1).press("new pad south").step(1).release("player 2").step(1);
    let here = |play: &Play<Lounge>| [1, 2, 3].map(|who| play.host.session.controls.player(who).here());
    assert_eq!(here(&play), [true, false, false]);
    assert!(play.host.key("new pad east", true, Some(1)).unwrap_err().fix.contains("`jump`"));
    play.press("new pad south").step(1);
    assert_eq!(here(&play), [true, true, false]);
    play.press("new pad south").step(1);
    assert_eq!(here(&play), [true, true, true]);
    assert_eq!(play.game().hits, ["1 jumps", "2 jumps", "2 jumps", "3 jumps"]);
    assert!(play.host.key("new pad south", true, Some(1)).unwrap_err().fix.contains("release 'player 2'"));
}

#[test]
fn a_script_lets_go_of_the_button_with_which_somebody_came() {
    // `press 'new pad south'` of a script is this: down, a tick, up.
    let mut play = Play::<Lounge>::new(1).unwrap();
    play.step(1).hold("new pad south").step(1).hold("new pad south").step(1);
    for who in [2, 1] {
        let holds = |play: &Play<Lounge>| play.host.session.controls.player(who).held("jump");
        assert!(holds(&play));
        play.release("new pad south").step(1);
        assert!(!holds(&play));
    }
    assert!(play.host.key("new pad south", false, None).is_err(), "nobody holds it any more");
    assert_eq!(play.game().hits, ["1 jumps", "2 jumps"]);
}

#[test]
fn a_key_with_a_player_says_who_has_the_keyboard() {
    let mut play = Play::<Lounge>::new(1).unwrap();
    let fault = |play: &mut Play<Lounge>, name| play.host.key(name, true, Some(1)).unwrap_err().to_string();
    play.step(1);
    assert!(fault(&mut play, "player 1 f7").contains("nobody is player 1 yet"));
    play.press("space").step(1).press("player 2 pad south").step(1);
    let said = fault(&mut play, "player 1 f7");
    assert!(said.contains("player 1 has the keyboard") && said.contains("say `f7`"), "{said}");
    assert!(fault(&mut play, "player 2 f7").contains("not on the gamepad of player 2"));
}

#[test]
fn in_a_window_each_gamepad_has_its_page() {
    let play = Play::<Lounge>::new(1).unwrap();
    let args = crate::args::Args { mute: true, ..Default::default() };
    let mut screen = Screen::new(play.host, &args).unwrap();
    let mut tick = |events: &[Input]| {
        let size = screen.host.size;
        screen.host.describe_ui(size, false).unwrap();
        events.iter().for_each(|event| screen.input(event.clone()));
        screen.host.describe_ui(size, false).unwrap();
        screen.host.step();
        let game = &screen.host.session.state.game;
        (game.colors.clone(), game.pause)
    };
    let press = |pad, button| [true, false].map(|down| Input::PadButton { pad, button, down });
    let push = |pad, value| Input::PadAxis { pad, axis: 0, value };
    tick(&[]);
    tick(&press(4, 0));
    tick(&press(7, 0));
    assert_eq!(tick(&[push(4, 1.), push(7, -1.)]).0, [1, 0, 0]);
    assert_eq!(tick(&[push(4, 0.), push(7, 0.), push(7, 1.)]).0, [1, 1, 0]);
    tick(&[push(7, 0.)]);
    assert_eq!(tick(&press(4, 6)).1, 1);
    assert_eq!(tick(&press(7, 1)).1, 1, "not theirs");
    assert_eq!(tick(&press(4, 1)).1, 0);
}
