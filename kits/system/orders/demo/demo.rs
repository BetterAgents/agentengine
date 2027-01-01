//! Knights and archers on one side of a ridge, the dead on the other, and a gate between them.
use crate::kit::health;
#[cfg(test)]
use crate::kit::health::Health;
use crate::kit::orders::{self, Wish};
#[cfg(test)]
use crate::kit::orders::{Choose, Commander, Does, Number, Order, Unit};
use crate::kit::{hit, numbers};
#[cfg(test)]
use agentengine_game::physics::Filter;
use agentengine_game::physics::Physics;
use agentengine_game::prelude::*;

#[derive(Clone, Reflect)]
pub struct Demo {
    pub world: World,
    pub physics: Physics,
    pub navigation: Navigation,
}

#[derive(Clone, Reflect)]
pub enum Command {
    Orders(Wish),
    Look(Gaze),
    /// From the beginning.
    Again,
}

/// Flies from a bow until the arrow lands.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Component)]
pub struct Arrow {
    pub to: Entity,
    pub seconds: f32,
}

impl Game for Demo {
    const NAME: &str = "orders";
    type Command = Command;

    fn types(types: &mut Types) {
        crate::kit::types(types);
        types.add::<Arrow>();
    }
    fn settings(settings: &mut Settings) {
        settings.title = "The gate".into();
        Wish::keys(&mut settings.bindings);
        settings.bindings.action("again", ["enter", "pad start"]);
    }

    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.load("system/orders")?;
        let sides = [
            ("orders/knight", "knight", 24, vec3(-17., 0., -5.), -90.),
            ("orders/archer", "archer", 12, vec3(-22., 0., -5.), -90.),
            ("orders/skeleton", "dead", 20, vec3(21., 0., -5.), 90.),
        ];
        for (prefab, name, count, from, turn) in sides {
            for i in 0..count {
                let at = from + Vec3::new((i / 8) as f32 * 1.5, 0., (i % 8) as f32 * 1.5);
                start.spawn(&mut world, prefab, name, Transform::at(at).turned(Vec3::UP, turn))?;
            }
        }
        Ok(Self { world, physics: Physics::default(), navigation: Navigation::default() })
    }

    fn controls(&self, input: &Controls, send: &mut Vec<Command>) {
        send.extend(Gaze::read(&self.world, input).map(Command::Look));
        send.extend(Wish::read(&self.world, input, &self.physics).map(Command::Orders));
        if input.pressed("again") {
            send.push(Command::Again);
        }
    }

    fn step(&mut self, step: &mut Step<Command>) {
        for command in step.commands {
            match command {
                Command::Orders(wish) => wish.give(&mut self.world),
                Command::Look(gaze) => gaze.turn(&mut self.world),
                Command::Again => {
                    if let Ok(new) = Self::new(&mut step.start(0, None)) {
                        *self = new;
                    }
                    return;
                }
            }
        }
        let told = orders::step(&mut self.world, step, &self.physics, &self.navigation.mesh);
        self.shoot(step, &told.begins);
        if told.chosen || told.order.is_some() {
            step.sound("click", agentengine_game::Place::Everywhere).volume = 0.4;
        }
        let mut hits = told.hits;
        hits.extend(health::step(&mut self.world));
        step.navigate(&mut self.world, &mut self.navigation, &mut self.physics);
        step.physics(&mut self.world, &mut self.physics);
        hit::show(&mut self.world, step, &hits);
        numbers::show(&mut self.world, step.tick, &hits);
    }

    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }

    fn draw(&self, frame: &mut Frame) {
        numbers::draw(&self.world, frame);
        orders::draw(&self.world, frame);
    }
}

impl Demo {
    /// An arrow for each blow from afar. It only shows what the piece has decided.
    fn shoot(&mut self, step: &mut Step<Command>, begins: &[(Entity, Entity)]) {
        let seconds = step.seconds as f32;
        for one in self.world.having::<&Arrow>() {
            let arrow = *self.world.get::<Arrow>(one).unwrap();
            let Some(place) = self.world.get::<Transform>(one).copied() else { continue };
            if arrow.seconds <= seconds || !self.world.contains(arrow.to) {
                self.world.despawn(one);
                continue;
            }
            let to = health::middle(&self.world, arrow.to);
            let at = place.position.lerp(to, f64::from(seconds / arrow.seconds));
            self.world.insert(one, Transform { position: at, ..place.look_at(to) });
            self.world.insert(one, Arrow { seconds: arrow.seconds - seconds, ..arrow });
        }
        for (who, to) in begins {
            let Some(unit) = self.world.get::<orders::Unit>(*who).filter(|unit| unit.reach > 3.) else { continue };
            let seconds = unit.lands;
            let from = health::middle(&self.world, *who) + Vec3::UP * 0.4;
            if let Some(arrow) = step.spawn(&mut self.world, "orders/arrow", "", from) {
                self.world.insert(arrow, Arrow { to: *to, seconds });
            }
        }
    }
}

#[cfg(test)]
impl Demo {
    fn commander(&self) -> &Commander {
        self.world.get(self.world.find("commander").unwrap()).unwrap()
    }
    fn all(&self, team: &str) -> Vec<Entity> {
        let units = self.world.all::<Unit>().map(|(one, _)| one);
        units
            .filter(|one| self.world.get::<Health>(*one).is_some_and(|own| own.team == team && !own.is_down()))
            .collect()
    }
    fn at(&self, one: Entity) -> Vec3 {
        self.world.get::<Transform>(one).unwrap().position
    }
    fn middle(&self, who: &[Entity]) -> Vec3 {
        who.iter().fold(Vec3::ZERO, |sum, one| sum + self.at(*one)) / who.len() as f64
    }
}
/// After a moment, so that the camera has seen the world.
#[cfg(test)]
fn play() -> Result<Play<Demo>> {
    let mut play = Play::<Demo>::new(1)?;
    play.step(20);
    Ok(play)
}
/// The place on the ground there, which has hills.
#[cfg(test)]
fn on(play: &Play<Demo>, x: f32, z: f32) -> Vec3 {
    let (above, down) = (Vec3::new(x, 50., z), Vec3::new(0., -1., 0.));
    play.game().physics.ray(above, down, 100., &Filter::all().still()).unwrap().point
}
/// Drag with a button from one place of the ground to another.
#[cfg(test)]
fn drag(play: &mut Play<Demo>, button: &str, from: [f32; 2], to: [f32; 2]) -> Result<()> {
    let [from, to] = [from, to].map(|[x, z]| on(play, x, z));
    play.point_at(from)?.hold(button).step(2);
    play.point_at(to)?.step(2);
    play.release(button).step(2);
    Ok(())
}
#[cfg(test)]
fn send(play: &mut Play<Demo>, wish: Wish) {
    play.send(Command::Orders(wish)).step(1);
}
#[cfg(test)]
fn choose(play: &mut Play<Demo>, who: Vec<Entity>) {
    send(play, Wish { choose: Some(Choose { who, add: false }), ..Wish::default() });
}

#[test]
fn a_box_a_click_shift_and_numbers_choose() -> Result<()> {
    let mut play = play()?;
    let count = |play: &Play<Demo>| play.game().commander().chosen.len();
    drag(&mut play, "mouse left", [-26., -9.], [-9., 10.])?;
    assert_eq!(count(&play), 36, "the box has all of ours");
    let rings = play.game().world.all::<orders::Ring>().count();
    assert_eq!(rings, 36);

    // One of them leaves with Shift, and comes back.
    let one = play.game().world.find("knight").unwrap();
    for left in [35, 36] {
        let at = play.game().at(one) + Vec3::UP * 0.8;
        play.hold("shift").point_at(at)?.press("mouse left").step(2);
        play.release("shift").step(1);
        assert_eq!(count(&play), left);
    }
    let at = play.game().at(one) + Vec3::UP * 0.8;
    play.point_at(at)?.press("mouse left").step(2);
    assert_eq!(play.game().commander().chosen, [one]);

    play.hold("ctrl").press("3").step(2).release("ctrl").step(1);
    let empty = on(&play, -8., 9.);
    play.point_at(empty)?.press("mouse left").step(2);
    assert_eq!((count(&play), play.game().world.all::<orders::Ring>().count()), (0, 0));
    play.press("3").step(2);
    assert_eq!(play.game().commander().chosen, [one]);
    Ok(())
}

#[test]
fn nobody_gives_orders_to_the_others() -> Result<()> {
    let mut play = play()?;
    let foes = play.game().all("foes");
    choose(&mut play, foes);
    assert!(play.game().commander().chosen.is_empty());
    Ok(())
}

#[test]
fn a_drag_gives_the_front_and_shows_it_before() -> Result<()> {
    let mut play = play()?;
    let ours = play.game().all("us");
    choose(&mut play, ours.clone());
    let (from, to) = (on(&play, -6., -6.), on(&play, -6., 7.));
    play.point_at(from)?.hold("mouse right").step(2);
    play.point_at(to)?.step(2);
    let marks: Vec<Vec3> = {
        let world = &play.game().world;
        world.all::<orders::Spot>().map(|(mark, _)| world.global(mark).origin).collect()
    };
    assert_eq!(marks.len(), 36);
    play.release("mouse right").step(2);
    assert_eq!(play.game().world.all::<orders::Spot>().count(), 0, "they fade after the order");
    play.step(900);
    // Everybody stands on a mark, the archers behind, and they look to the gate.
    for one in &ours {
        let at = play.game().at(*one);
        let near = marks.iter().map(|mark| orders::flat(*mark, at)).fold(f64::MAX, f64::min);
        assert!(near < 0.6, "{at:?} is {near} from a mark");
    }
    let of = |play: &Play<Demo>, rank: i32| -> Vec<Entity> {
        ours.iter().copied().filter(|one| play.game().world.get::<Walker>(*one).unwrap().rank == rank).collect()
    };
    let (swords, bows) = (of(&play, 0), of(&play, 1));
    assert!(play.game().middle(&swords).x > play.game().middle(&bows).x + 1.);
    Ok(())
}

#[test]
fn whoever_goes_fights_only_when_told() -> Result<()> {
    for fight in [false, true] {
        let mut play = play()?;
        // The dead stand still, in the way.
        let foes = play.game().all("foes");
        for one in &foes {
            let unit = play.game_mut().world.get_mut::<Unit>(*one).unwrap();
            (unit.sight, unit.harm) = (0., 0.);
        }
        let ours = play.game().all("us");
        choose(&mut play, ours.clone());
        let to = on(&play, 12., 0.);
        let order = Order::Go { to, facing: None, wide: None, fight };
        send(&mut play, Wish { order: Some(order), ..Wish::default() });
        play.step(360);
        let begun = ours.iter().any(|one| play.game().world.get::<Unit>(*one).unwrap().now.foe.is_some());
        assert!(fight || !begun, "they fight on the way");
        play.step(1500);
        assert!(play.game().all("foes").len() < 20, "nobody was fought at the end of the way");
        assert!(play.game().middle(&ours).x > 8.);
    }
    Ok(())
}

#[test]
fn an_attack_ends_with_the_foe_and_they_stand_there() -> Result<()> {
    let mut play = play()?;
    let ours: Vec<Entity> = play.game().all("us").into_iter().take(12).collect();
    let foes = play.game().all("foes");
    for one in &foes[1..] {
        play.game_mut().world.despawn(*one);
    }
    choose(&mut play, ours.clone());
    send(&mut play, Wish { order: Some(Order::Attack(foes[0])), ..Wish::default() });
    play.until(2400, |game| game.all("foes").is_empty())?;
    play.step(120);
    let world = &play.game().world;
    assert!(ours.iter().all(|one| world.get::<Unit>(*one).unwrap().now.does == Does::Stand));
    for one in ours {
        let (walker, unit) = (world.get::<Walker>(one).unwrap(), world.get::<Unit>(one).unwrap());
        assert!(walker.goal.is_none() || walker.has_arrived(), "{:?} {:?} {:?}", walker.goal, walker.state, unit.now);
    }
    Ok(())
}

#[test]
fn the_view_moves_with_keys_and_edges_and_twice_a_number() -> Result<()> {
    let mut play = play()?;
    let at = |play: &Play<Demo>| play.game().at(play.game().world.find("commander").unwrap());
    let first = at(&play);
    play.step(30);
    assert_eq!(at(&play), first, "a mouse that was never there pushes nothing");
    play.hold("d").step(30).release("d").step(2);
    assert!(at(&play).x > first.x + 8.);
    play.point(1., 450.).step(60);
    assert!(at(&play).x < first.x);
    play.step(600);
    assert!(at(&play).x >= -36.01, "it stays within the limits of the rig");
    play.point(800., 450.).step(2);
    let foe = play.game().all("us")[0];
    choose(&mut play, vec![foe]);
    send(&mut play, Wish { number: Some(Number::Keep(1)), ..Wish::default() });
    play.press("1").step(3).press("1").step(3);
    let (view, one) = (at(&play), play.game().at(foe));
    assert!(orders::flat(view, one) < 0.5);
    Ok(())
}

/// The whole battle, and it is the same each time and after a save in its middle.
#[test]
fn a_battle_has_an_end() -> Result<()> {
    let begin = || -> Result<Play<Demo>> {
        let mut play = play()?;
        let ours = play.game().all("us");
        choose(&mut play, ours);
        let to = on(&play, 20., 0.);
        let order = Order::Go { to, facing: Some(Vec3::RIGHT), wide: Some(12.), fight: true };
        send(&mut play, Wish { order: Some(order), ..Wish::default() });
        play.step(700);
        Ok(play)
    };
    let (mut one, mut other) = (begin()?, play()?);
    other.load_bytes(&one.save_bytes())?;
    for play in [&mut one, &mut other] {
        play.until(6000, |game| game.all("foes").is_empty())?;
        play.step(900);
        let left = play.game().all("us");
        assert!(left.len() > 8, "{} of ours are left", left.len());
        let world = &play.game().world;
        let wide = left.iter().map(|one| (play.game().at(*one).x - 20.).abs()).fold(0., f32::max);
        assert!(wide < 6., "they do not stand together: {wide}");
        for one in left {
            let (walker, unit) = (world.get::<Walker>(one).unwrap(), world.get::<Unit>(one).unwrap());
            let group = unit.now.group.and_then(|group| world.get::<Group>(group)).map(|group| group.state);
            assert!(unit.now.does == Does::Stand, "{:?} {:?} {group:?}", walker.state, unit.now);
        }
    }
    assert_eq!(one.hash(), other.hash());
    Ok(())
}

#[test]
fn whoever_is_down_is_in_nobodys_way_and_walks_again_when_revived() -> Result<()> {
    let mut play = play()?;
    let one = play.game().world.find("knight").unwrap();
    choose(&mut play, vec![one]);
    play.game_mut().world.get_mut::<Health>(one).unwrap().lost = 1000.;
    play.step(2);
    assert!(!play.game().world.has::<Walker>(one) && play.game().commander().chosen.is_empty());
    play.game_mut().world.get_mut::<Health>(one).unwrap().revive(1.);
    play.step(2);
    choose(&mut play, vec![one]);
    let to = on(&play, -8., 2.);
    let order = Order::Go { to, facing: None, wide: None, fight: false };
    send(&mut play, Wish { order: Some(order), ..Wish::default() });
    play.step(600);
    assert!(orders::flat(play.game().at(one), to) < 0.5);
    Ok(())
}

/// Only so many knights and dead, at these places of the field. The dead hurt nobody and go nowhere.
#[cfg(test)]
fn few(ours: &[[f32; 2]], foes: &[[f32; 2]]) -> Result<(Play<Demo>, Vec<Entity>, Vec<Entity>)> {
    let mut play = play()?;
    let mut sides = [("us", ours), ("foes", foes)].map(|(team, places)| {
        let all = play.game().all(team);
        for one in &all[places.len()..] {
            play.game_mut().world.despawn(*one);
        }
        for (one, [x, z]) in all.iter().zip(places) {
            put(&mut play, *one, *x, *z);
        }
        all[..places.len()].to_vec()
    });
    for one in &sides[1] {
        let unit = play.game_mut().world.get_mut::<Unit>(*one).unwrap();
        (unit.sight, unit.harm) = (0., 0.);
    }
    let ours = std::mem::take(&mut sides[0]);
    choose(&mut play, ours.clone());
    Ok((play, ours, std::mem::take(&mut sides[1])))
}
#[cfg(test)]
fn put(play: &mut Play<Demo>, one: Entity, x: f32, z: f32) {
    let at = on(play, x, z);
    let world = &mut play.game_mut().world;
    world.get_mut::<Transform>(one).unwrap().position = at;
}
#[cfg(test)]
fn go(play: &mut Play<Demo>, x: f32, z: f32, fight: bool) {
    let order = Order::Go { to: on(play, x, z), facing: None, wide: None, fight };
    send(play, Wish { order: Some(order), ..Wish::default() });
}
#[cfg(test)]
fn lost(play: &Play<Demo>, one: Entity) -> f32 {
    play.game().world.get::<Health>(one).unwrap().lost
}
#[cfg(test)]
fn block(play: &mut Play<Demo>, at: Vec3, size: Vec3) {
    let world = &mut play.game_mut().world;
    let new = world.spawn("block");
    let form = Collider::cuboid(size);
    world.with(new, Transform::at(at)).with(new, form);
}
#[cfg(test)]
const SQUAD: [[f32; 2]; 4] = [[-20., 5.], [-20., 7.], [-22., 5.], [-22., 7.]];

/// What a walker says in the tick of an order is of the one before.
#[test]
fn the_second_order_is_followed_like_the_first() -> Result<()> {
    let (mut play, ours, foes) = few(&SQUAD, &[[20., -10.]])?;
    go(&mut play, -18., 6., false);
    play.step(300);
    assert!(play.game().world.get::<Unit>(ours[0]).unwrap().now.does == Does::Stand);
    put(&mut play, foes[0], -11., 7.);
    go(&mut play, 1.5, 6., false);
    assert!(play.game().world.get::<Unit>(ours[0]).unwrap().now.does == Does::Go);
    play.step(700);
    assert_eq!(lost(&play, foes[0]), 0., "they passed it");
    assert!(ours.iter().all(|one| play.game().at(*one).x > -1.5));
    // They defend the place where they are now.
    put(&mut play, foes[0], -5., 6.);
    play.step(300);
    assert!(lost(&play, foes[0]) > 0.);
    Ok(())
}

#[test]
fn a_still_pointer_clicks_while_the_view_moves() -> Result<()> {
    let (mut play, ours, _) = few(&SQUAD, &[[20., -10.]])?;
    let order = |play: &Play<Demo>| {
        let group = play.game().world.get::<Unit>(ours[0]).unwrap().now.group;
        group.map(|group| play.game().world.get::<Group>(group).unwrap().wide)
    };
    play.point(800., 450.).hold("d").step(20).hold("mouse right").step(5);
    assert!(play.game().commander().drag.is_some() && play.game().world.all::<orders::Spot>().next().is_none());
    play.release("mouse right").step(1);
    assert_eq!(order(&play), Some(None), "no front");
    // Held for longer, it is a drag over the ground.
    play.hold("mouse right").step(30).release("mouse right").step(1);
    assert!(order(&play).flatten().is_some_and(|wide| wide > 5.));
    Ok(())
}

/// As after a menu in which the button was let go.
#[test]
fn a_drag_ends_with_its_button_and_not_later() -> Result<()> {
    let (mut play, ours, _) = few(&SQUAD, &[[20., -10.]])?;
    let from = on(&play, -14., 2.);
    play.point_at(from)?.hold("mouse right").step(2);
    let to = on(&play, -14., 10.);
    play.point_at(to)?.step(2);
    let mut other = play_again(&play)?;
    assert!(other.game().commander().drag.is_some());
    other.step(5);
    assert!(other.game().commander().drag.is_none());
    assert!(other.game().world.get::<Unit>(ours[0]).unwrap().now.group.is_none(), "nobody gave an order");
    assert_eq!(other.game().world.all::<orders::Spot>().count(), 0);
    Ok(())
}
#[cfg(test)]
fn play_again(play: &Play<Demo>) -> Result<Play<Demo>> {
    let mut other = Play::<Demo>::new(1)?;
    other.load_bytes(&play.save_bytes())?;
    Ok(other)
}

#[test]
fn a_box_can_begin_behind_the_view() -> Result<()> {
    let (mut play, ours, _) = few(&[[-15., -24.], [-13., -24.]], &[[20., 10.]])?;
    choose(&mut play, Vec::new());
    let me = play.game().world.find("commander").unwrap();
    put(&mut play, me, -14., 29.);
    play.step(60).point(200., 850.).hold("mouse left").step(2).point(1400., 60.).hold("w").step(150);
    play.release("w").step(30).release("mouse left").step(1);
    assert_eq!(play.game().commander().chosen, ours);
    Ok(())
}

#[test]
fn an_opponent_leaves_the_marks_of_the_player_alone() -> Result<()> {
    let (mut play, _, foes) = few(&SQUAD, &[[10., -10.], [12., -10.]])?;
    let world = &mut play.game_mut().world;
    let king = world.spawn("king");
    world.insert(king, Commander { team: "foes".into(), chosen: foes.clone(), ..Commander::default() });
    let from = on(&play, -14., 2.);
    play.point_at(from)?.hold("mouse right").step(2);
    let to = on(&play, -14., 10.);
    play.point_at(to)?.step(4);
    let marks = |play: &Play<Demo>| play.game().world.all::<Decal>().count();
    let before = marks(&play);
    assert_eq!(play.game().world.all::<orders::Spot>().count(), 4);
    let order = Order::Go { to: on(&play, 14., 10.), facing: None, wide: None, fight: false };
    let king = play.game_mut().world.get_mut::<Commander>(king).unwrap();
    king.wish.order = Some(order);
    play.step(2);
    assert_eq!((play.game().world.all::<orders::Spot>().count(), marks(&play)), (4, before));
    assert!(play.game().world.get::<Unit>(foes[0]).unwrap().now.does == Does::Go);
    // And without a player there is nothing to show.
    let me = play.game().world.find("commander").unwrap();
    play.game_mut().world.remove::<Commander>(me);
    play.step(1);
    assert_eq!(play.game().world.all::<orders::Ring>().count(), 0);
    Ok(())
}

#[test]
fn nobody_waits_for_a_foe_on_a_roof_or_strikes_through_it() -> Result<()> {
    let (mut play, ours, foes) = few(&SQUAD, &[[20., -10.]])?;
    let at = on(&play, -12., 6.);
    block(&mut play, at, Vec3::new(3., 6., 3.));
    play.step(5);
    put(&mut play, foes[0], -12., 6.);
    play.step(60);
    assert!(play.game().at(foes[0]).y > at.y + 2.5);
    go(&mut play, 0., 6., true);
    play.step(1100);
    for one in ours {
        assert!(play.game().at(one).x > -4., "{:?}", play.game().world.get::<Unit>(one).unwrap().now);
    }
    assert_eq!(lost(&play, foes[0]), 0.);
    Ok(())
}

#[test]
fn a_wall_is_gone_around() -> Result<()> {
    let (mut play, ours, foes) = few(&[[-14., 2.]], &[[-12.6, 2.]])?;
    play.game_mut().world.get_mut::<Unit>(ours[0]).unwrap().sight = 0.;
    let at = on(&play, -13.3, 2.);
    block(&mut play, at, Vec3::new(0.3, 5., 5.));
    play.step(30);
    send(&mut play, Wish { order: Some(Order::Attack(foes[0])), ..Wish::default() });
    play.step(50);
    assert_eq!(lost(&play, foes[0]), 0., "the wall is between them");
    play.step(600);
    assert!(lost(&play, foes[0]) > 0., "{:?}", play.game().at(ours[0]));
    Ok(())
}

#[test]
fn the_same_attack_again_stops_no_blow() -> Result<()> {
    let (mut play, ours, foes) = few(&SQUAD, &[[-15., 6.]])?;
    play.game_mut().world.get_mut::<Health>(foes[0]).unwrap().most = 10000.;
    for one in &ours {
        // All of them come near, also those who look around for nobody.
        play.game_mut().world.get_mut::<Unit>(*one).unwrap().sight = 0.;
    }
    let attack = Wish { order: Some(Order::Attack(foes[0])), ..Wish::default() };
    send(&mut play, attack.clone());
    play.step(400);
    let begun = lost(&play, foes[0]);
    for _ in 0..40 {
        send(&mut play, attack.clone());
        play.step(14);
    }
    let harm = lost(&play, foes[0]) - begun;
    // Four with a blow of 12 in each 1.3 seconds, for ten seconds.
    assert!(harm > 4. * 12. * 6., "{harm}");
    // Whoever comes over to us is left alone.
    play.game_mut().world.get_mut::<Health>(foes[0]).unwrap().team = "us".into();
    play.step(30);
    assert!(ours.iter().all(|one| play.game().world.get::<Unit>(*one).unwrap().now.does == Does::Stand));
    Ok(())
}

/// The others can get an order while all of a group fight.
#[test]
fn a_group_finds_its_formation_after_a_fight() -> Result<()> {
    let places = [[-20., 4.], [-20., 6.], [-20., 8.], [-22., -9.]];
    let (mut play, ours, foes) = few(&places, &[[-12., 6.]])?;
    play.game_mut().world.get_mut::<Health>(foes[0]).unwrap().most = 200.;
    let (squad, other) = ours.split_at(3);
    choose(&mut play, squad.to_vec());
    let order = Order::Go { to: on(&play, 0., 6.), facing: Some(Vec3::RIGHT), wide: Some(8.), fight: true };
    send(&mut play, Wish { order: Some(order), ..Wish::default() });
    play.until(900, |game| squad.iter().all(|one| game.world.get::<Unit>(*one).unwrap().now.away))?;
    choose(&mut play, other.to_vec());
    go(&mut play, -24., -9., false);
    play.step(1300);
    let deep = squad.iter().map(|one| play.game().at(*one).z);
    let (low, high) = deep.fold((f32::MAX, f32::MIN), |(low, high), z| (low.min(z), high.max(z)));
    assert!(high - low > 1.5, "{low} {high}");
    Ok(())
}

#[test]
fn whoever_is_revived_still_has_its_number() -> Result<()> {
    let (mut play, ours, _) = few(&SQUAD, &[[20., -10.]])?;
    send(&mut play, Wish { number: Some(Number::Keep(2)), ..Wish::default() });
    play.game_mut().world.get_mut::<Health>(ours[0]).unwrap().lost = 1000.;
    play.step(2);
    send(&mut play, Wish { number: Some(Number::Take(2)), ..Wish::default() });
    assert_eq!(play.game().commander().chosen.len(), 3);
    play.game_mut().world.get_mut::<Health>(ours[0]).unwrap().revive(1.);
    play.step(2);
    send(&mut play, Wish { number: Some(Number::Take(2)), ..Wish::default() });
    assert_eq!(play.game().commander().chosen.len(), 4);
    Ok(())
}

/// What is pressed while the world stands still after a blow counts once.
#[test]
fn a_click_during_a_hit_stop_chooses_once() -> Result<()> {
    let (mut play, ours, _) = few(&SQUAD, &[[20., -10.]])?;
    choose(&mut play, Vec::new());
    let at = play.game().at(ours[0]) + Vec3::UP * 0.8;
    play.point_at(at)?.hold("shift").step(1);
    let world = &mut play.game_mut().world;
    let stop = world.spawn("stop");
    world.insert(stop, agentengine_game::Freeze { ticks: 12 });
    play.hold("mouse left").step(3).release("mouse left").step(3);
    assert!(play.game().commander().chosen.is_empty(), "it stands still");
    play.step(30);
    assert_eq!(play.game().commander().chosen, [ours[0]]);
    Ok(())
}
