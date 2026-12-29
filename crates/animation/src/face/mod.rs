//! Expressions, looks and the movements of the mouth.
mod blink;
mod controls;
mod mouth;
pub(crate) use controls::{Controls, key};
pub use mouth::{Mouth, MouthHead, SHAPES};

use crate::library::Own;
use crate::machine::Machine;
use crate::space::{self, By};
use crate::{Animator, Graph, Library, Overlay, Pose, Rig, ik};
use agentengine_assets::Model;
use agentengine_core::{Color, Fault, Quat, Tick, Vec3, math::real};
use agentengine_reflect::{Component, Reflect};
use agentengine_world::World;
use std::collections::BTreeMap;

/// How the controls of a face act on this model.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Rules {
    pub shapes: BTreeMap<String, String>,
    pub bones: BTreeMap<String, Turn>,
    pub moods: BTreeMap<String, BTreeMap<String, f32>>,
}

/// How a control turns a bone, in degrees.
#[derive(Clone, Debug, PartialEq, Reflect)]
pub struct Turn {
    pub bone: String,
    pub turn: [f32; 3],
}

/// An expression over the clips, and where the eyes look in the world.
#[derive(Clone, Debug, PartialEq, Component, Reflect)]
#[reflect(default)]
pub struct Face {
    pub mood: String,
    #[reflect(min = 0, max = 1)]
    pub strength: f32,
    pub look: Option<Vec3>,
    #[reflect(min = 0)]
    pub blinks: f32,
    pub says: Option<Saying>,
    /// The speaker owns this animated part. Its voice comes from the parent.
    #[reflect(added)]
    pub voice_from_parent: bool,
}

impl Default for Face {
    fn default() -> Self {
        Self { mood: String::new(), strength: 1., look: None, blinks: 1., says: None, voice_from_parent: false }
    }
}

/// The name of the recording and the tick of its first sound.
#[derive(Clone, Debug, PartialEq, Eq, Reflect)]
pub struct Saying {
    pub line: String,
    pub began: u64,
}

impl Library {
    /// Every figure speaking this line follows the same keys.
    pub fn add_mouth(&mut self, name: &str, mouth: Mouth) -> &mut Self {
        self.mouths.insert(name.into(), mouth);
        self
    }

    pub fn mouth(&self, name: &str) -> Option<&Mouth> {
        self.mouths.get(name)
    }
    /// Whether the graph moves this model's mouth with speech keys.
    pub fn can_speak(&self, model: &str, graph: &str) -> bool {
        self.machine(model, graph).ok().is_some_and(|machine| machine.face.as_ref().is_some_and(|c| c.count().1 > 0))
    }
}

impl Mouth {
    /// A key begins at its time and lasts until the next one. Poses blend between ticks.
    fn at(&self, elapsed: u64) -> Option<(u8, f32)> {
        // Rounding 9 * 0.1 and 54 / 60 to f32 can put the same instant one float apart.
        let t = (Tick(elapsed).seconds() as f32).next_up();
        let end = self.keys.partition_point(|&(at, ..)| at <= t);
        let &(_, shape, strength) = self.keys.get(end.checked_sub(1)?)?;
        Some((shape, strength))
    }
}

pub(crate) fn apply(machine: &Machine, own: &Own, pose: &mut Pose) {
    let Some(controls) = &machine.face else { return };
    let above = &own.above;
    let Some(face) = above.world.get::<Face>(above.entity) else { return };
    let look = face.look.map(|target| gaze(machine, controls, own, pose, target));
    let blink = blink::closed(above.entity, above.tick, face.blinks);
    let mouth = face.says.as_ref().and_then(|saying| {
        let elapsed = above.tick.checked_sub(saying.began)?;
        own.library.mouth(&saying.line)?.at(elapsed)
    });
    controls.apply(face, look, blink, mouth, pose);
}

/// In the frame of the moving head, the eyes take the first 25 degrees. The usual look goal
/// takes the rest, without adding anything to the animator or its saved goals.
fn gaze(machine: &Machine, controls: &Controls, own: &Own, pose: &mut Pose, target: Vec3) -> [f32; 2] {
    const LIMIT: f32 = 25.0_f32.to_radians();
    let skeleton = &machine.rig.skeleton;
    let head = machine.parts.head;
    let at = head.map_or(Vec3::ZERO, |bone| pose.position(skeleton, bone));
    let rest = skeleton.rest.heading(skeleton, head);
    // The pose already includes the figure's turn. Express the front in the original file's frame.
    let facing = machine.graph.figure.turn;
    let correction = if facing != 0. && head.is_some() {
        Quat::from_axis_angle(Vec3::UP, -facing.to_radians())
    } else {
        Quat::IDENTITY
    };
    let rotation = pose.heading(skeleton, head) * space::conjugate(rest) * correction;
    let local = space::turn(space::conjugate(rotation), own.place.affine_inverse() * target - at);
    let direction = space::direction(local, Vec3::FORWARD);
    let angle = real::acosf((-direction.z).clamp(-1., 1.));
    let side = space::direction(Vec3::new(direction.x, direction.y, 0.), Vec3::ZERO);
    let request = side.by(angle);
    // A model can have horizontal eye controls alone. The head takes all of the vertical turn then.
    let mut eyes = controls.eyes(request);
    let size = space::length(eyes);
    if size > LIMIT {
        eyes = eyes.by(LIMIT / size);
    }
    let remaining = request - eyes;
    let angle = space::length(remaining);
    if let Some(head) = head.filter(|_| angle > 1e-5) {
        let (s, c) = real::sincosf(angle);
        let way = space::turn(rotation, remaining.by(s / angle) + Vec3::FORWARD.by(c));
        let front = space::turn(correction, Vec3::FORWARD);
        ik::look(skeleton, head, at + way, 1., pose, front);
    }
    [eyes.x / LIMIT, eyes.y / LIMIT]
}

pub(crate) fn tell(_: &Model, rig: &Rig, graph: Option<&Graph>) -> Vec<String> {
    let Some(rules) = graph.and_then(|graph| graph.face.as_ref()) else { return Vec::new() };
    let (outputs, speech) = Controls::new(rules, rig, &mut Vec::new()).count();
    let moods = rules.moods.keys().cloned().collect::<Vec<_>>().join(", ");
    let mut text = format!("face: {outputs} bindings, {speech}/15 mouths");
    if !moods.is_empty() {
        text.push_str(&format!(", moods: {moods}"));
    }
    vec![text]
}

pub(crate) fn overlay(world: &World, library: &Library, out: &mut Overlay) {
    for (entity, face) in world.all::<Face>() {
        let Some(animator) = world.get::<Animator>(entity) else { continue };
        let Ok(machine) = library.machine(&animator.model, &animator.graph) else { continue };
        if machine.face.is_none() {
            continue;
        }
        let place = world.global(entity);
        let mut at = place.origin;
        if let Some(head) = machine.parts.head
            && let Some(pose) = library.physical_pose(world, entity)
        {
            at = place * pose.position(&machine.rig.skeleton, head);
        }
        if let Some(target) = face.look {
            out.lines.push((at, target, Color::rgb(0.4, 1., 0.5)));
        }
        let mut label =
            if face.mood.is_empty() { "rest".into() } else { format!("{} {:.0}%", face.mood, face.strength * 100.) };
        if let Some(saying) = &face.says {
            label.push_str(&format!(", {} from tick {}", saying.line, saying.began));
        }
        out.labels.push((at + Vec3::new(0., 0.32, 0.), label, Color::WHITE));
    }
}

pub(crate) fn check(rules: &Rules, rig: &Rig) -> Vec<Fault> {
    let mut faults = Vec::new();
    Controls::new(rules, rig, &mut faults);
    faults
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Poses, overlay_named};
    use agentengine_assets::{Morph, Node};
    use agentengine_core::Transform3D;
    use agentengine_reflect::{load, save, state_hash};
    use agentengine_world::{Entity, Transform};

    #[test]
    fn a_voice_on_the_figure_keeps_the_old_save() {
        #[derive(Clone, Reflect)]
        struct Earlier {
            mood: String,
            strength: f32,
            look: Option<Vec3>,
            blinks: f32,
            says: Option<Saying>,
        }
        let old = Earlier {
            mood: "glad".into(),
            strength: 0.75,
            look: None,
            blinks: 1.,
            says: Some(Saying { line: "word".into(), began: 5 }),
        };
        let before = save(&old);
        let hash = state_hash(&old);
        let (mut face, notes) = load::<Face>(&before).unwrap();
        assert!(notes.is_empty());
        assert!(!face.voice_from_parent);
        assert_eq!(state_hash(&face), hash);
        assert_eq!(save(&face), before);
        face.voice_from_parent = true;
        assert_ne!(state_hash(&face), hash);
        assert_eq!(load::<Face>(&save(&face)).unwrap().0, face);
    }

    #[test]
    fn the_last_key_on_a_tick_wins_even_with_rounded_tenths() {
        let mouth = Mouth { keys: vec![(0.9, 8, 1.), (9. * 0.1, 9, 1.), (0.901, 10, 1.)] };
        assert_eq!(mouth.at(53), None);
        assert_eq!(mouth.at(54), Some((9, 1.)));
        assert_eq!(mouth.at(55), Some((10, 1.)));
    }

    fn model(shapes: &[&str]) -> Model {
        let mut model = Model::default();
        for (n, name) in ["head", "jaw", "brow.l", "brow.r"].into_iter().enumerate() {
            model.nodes.push(Node {
                name: name.into(),
                parent: (n > 0).then_some(0),
                transform: Transform3D::IDENTITY,
                mesh: None,
                id: None,
                visible: true,
            });
        }
        model.morphs.push(Morph {
            mesh: 0,
            names: shapes.iter().map(|name| (*name).into()).collect(),
            weights: vec![0.; shapes.len()],
            first: vec![],
        });
        model
    }

    fn stage(model: &Model, graph: &str, face: Face) -> (Library, World, Entity) {
        let mut library = Library::new();
        library.add("head", model).add_graph("face", "face.toml", graph).unwrap();
        library.check("head", "face").unwrap();
        let mut world = World::new();
        let actor = world.spawn("actor");
        world.with(actor, Animator::with_graph("head", "face")).with(actor, face);
        (library, world, actor)
    }

    #[test]
    fn the_mouth_takes_the_lips_from_the_mood_but_leaves_the_brows_and_clip() {
        let mut head = model(&["mesh:mouth_Smile_Left", "eyeWideLeft", "eyeBlinkLeft", "viseme_PP", "jawOpen"]);
        head.morphs[0].weights[0] = 0.25;
        let graph = r#"
            [face.bones]
            browDownLeft = { bone = "brow.l", turn = [0, 0, 24] }
            browDownRight = { bone = "brow.r", turn = [0, 0, -24] }
            [face.moods]
            stern = { mouthSmileLeft = 0.8, eyeWideLeft = 0.6, browDownLeft = 1, browDownRight = 1 }
        "#;
        let face = Face { mood: "stern".into(), strength: 0.5, ..Face::default() };
        let (mut library, mut world, actor) = stage(&head, graph, face);
        let tick = (0..240).find(|&t| blink::closed(actor, t, 1.)).unwrap();
        let label = Saying { line: "word".into(), began: tick };
        world.get_mut::<Face>(actor).unwrap().says = Some(label);
        library.add_mouth("word", Mouth::read("word", "keys = '0 PP, .1 aa 0.75, .3 sil'").unwrap());
        let before = state_hash(&world);
        let pose = |at| library.pose_at(&world, actor, at).unwrap();
        let rest = library.physical_pose(&world, actor).unwrap();
        assert_eq!(rest.morphs, [0.25, 0., 0., 0., 0.]);
        assert_eq!(pose(tick - 1).morphs, [0.65, 0.3, 0., 0., 0.]);
        assert_eq!(pose(tick).morphs, [0.25, 0., 1., 1., 0.]);
        assert_eq!(pose(tick + 6).morphs, [0.25, 0., 1., 0., 0.75]);
        assert_eq!(pose(tick + 8).morphs, [0.25, 0.3, 0., 0., 0.75]);
        let closed = pose(tick);
        assert_eq!(closed.bones[2].rotation.z, -closed.bones[3].rotation.z);
        assert!((closed.bones[2].rotation.get_angle().to_degrees() - 12.).abs() < 0.01);
        assert_eq!(rest.bones[2].rotation, Quat::IDENTITY);
        assert_eq!(state_hash(&world), before);
        assert_eq!(
            load::<Face>(&save(world.get::<Face>(actor).unwrap())).unwrap().0,
            *world.get::<Face>(actor).unwrap()
        );
        assert_eq!(Poses::current_at(&world, &library, tick)[0].1.morphs, closed.morphs);
        assert!(overlay_named(&world, &library, "faces").unwrap().labels[0].1.contains("word"));
    }

    #[test]
    fn all_mouths_have_a_jaw_fallback_and_an_authored_shape_wins() {
        let head = model(&["tool|MOUTH_OPEN", "mouthPucker", "mesh.viseme_OH"]);
        let graph = r#"
            [face.shapes]
            JAW_OPEN = "Mouth_Open"
            [face.bones]
            jawOpen = { bone = "jaw", turn = [18, 0, 0] }
        "#;
        let face = Face { says: Some(Saying { line: "all".into(), began: 7 }), ..Face::default() };
        let (mut library, world, actor) = stage(&head, graph, face);
        let keys = (0..15).map(|i| (f32::from(i), i, 1.)).collect();
        library.add_mouth("all", Mouth { keys });
        assert!(library.can_speak("head", "face"));
        for i in 0..15 {
            let pose = library.pose_at(&world, actor, 7 + i * 60).unwrap();
            let angle = pose.bones[1].rotation.get_angle().to_degrees();
            if i == 13 {
                assert_eq!(pose.morphs, [0., 0., 1.]);
                assert_eq!(angle, 0.);
            } else {
                assert_eq!(pose.morphs[0] > 0., i > 1);
                assert!((angle - f64::from(pose.morphs[0]) * 18.).abs() < 0.02);
            }
            if i == 14 {
                assert_eq!(pose.morphs[1], 0.9);
            }
        }
    }

    #[test]
    fn eyes_take_twenty_five_degrees_before_a_head_goal_in_world_space() {
        let head = model(&["eyeLookInLeft", "eyeLookOutRight", "eyeLookUpLeft", "eyeLookUpRight"]);
        let (library, mut world, actor) = stage(&head, "[face]", Face::default());
        let rotation = Quat::from_axis_angle(Vec3::UP, 1.);
        let position = Vec3::new(2., 3., 4.);
        world.insert(actor, Transform { position, rotation, ..Transform::default() });
        let mut look = |way| {
            world.get_mut::<Face>(actor).unwrap().look = Some(position + rotation * way);
            library.pose_at(&world, actor, 33).unwrap()
        };
        let near = look(Vec3::new(0.2, 0., -1.));
        assert_eq!(near.bones[0].rotation, Quat::IDENTITY);
        assert!((0.4..0.5).contains(&near.morphs[0]));
        assert_eq!(near.morphs[0], near.morphs[1]);
        let far = look(Vec3::new(1., 0., -1.));
        assert!(far.morphs[0] > 0.999 && far.morphs[1] > 0.999);
        assert_eq!(far.morphs[2..], [0., 0.]);
        assert!((far.bones[0].rotation.get_angle().to_degrees() - 20.).abs() < 0.01);
        let up = look(Vec3::new(0., 1., -1.));
        assert!(up.morphs[2] > 0.999 && up.morphs[3] > 0.999);
        assert!(world.get::<Animator>(actor).unwrap().goals.is_empty());
        assert_eq!(library.physical_pose(&world, actor).unwrap().bones[0].rotation, Quat::IDENTITY);
    }

    #[test]
    fn a_corrected_front_looks_the_same_with_the_eyes_and_the_head() {
        let head = model(&["eyeLookInLeft", "eyeLookOutRight", "eyeLookUpLeft", "eyeLookUpRight"]);
        let look = |graph, target| {
            let (library, world, actor) = stage(&head, graph, Face { look: Some(target), ..Face::default() });
            library.pose_at(&world, actor, 23).unwrap()
        };
        for target in [Vec3::new(0.2, 0.1, -1.), Vec3::new(1., 0.45, -1.)] {
            let straight = look("[face]", target);
            let turned = look("[figure]\nturn = 180\n[face]", target);
            let expected = straight.bones[0].rotation * Vec3::FORWARD;
            let actual = turned.bones[0].rotation * -Vec3::FORWARD;
            assert!((actual - expected).length() < 1e-5);
            assert!(turned.morphs[0] > 0.4 && turned.morphs[2] > 0.2);
            for (a, b) in straight.morphs.iter().zip(&turned.morphs) {
                assert!((a - b).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn the_head_takes_a_direction_the_eyes_do_not_have() {
        let face = Face { look: Some(Vec3::new(0.2, 0.2, -1.)), ..Face::default() };
        let (library, world, actor) = stage(&model(&["eyeLookInLeft", "eyeLookOutRight"]), "[face]", face);
        let pose = library.pose_at(&world, actor, 23).unwrap();
        assert!(pose.morphs[0] > 0.4);
        let turn = pose.bones[0].rotation;
        assert!(turn.x.abs() > 0.08);
        assert!(turn.y.abs() < 0.001);
    }

    #[test]
    fn no_face_table_or_no_component_keeps_the_pose() {
        let head = model(&["eyeBlinkLeft", "mouthSmileLeft"]);
        let face = Face { mood: "glad".into(), look: Some(Vec3::RIGHT), ..Face::default() };
        let (mut library, mut world, actor) = stage(&head, "", face);
        let rest = library.physical_pose(&world, actor).unwrap();
        let tick = (0..240).find(|&i| blink::closed(actor, i, 1.)).unwrap();
        assert_eq!(library.pose_at(&world, actor, tick).unwrap(), rest);
        assert!(!library.can_speak("head", "face"));
        world.remove::<Face>(actor);
        library.add_graph("face", "face.toml", "[face.moods]\nglad = { mouthSmileLeft = 1 }").unwrap();
        assert_eq!(library.pose_at(&world, actor, tick).unwrap(), rest);
    }

    #[test]
    fn graph_check_names_wrong_controls_bones_shapes_and_weights() {
        let mut library = Library::new();
        let graph = r#"
            [face.shapes]
            jawOpen = "Oepn"
            [face.bones]
            browDownLeft = { bone = "brow.z", turn = [0, 0, 15] }
            [face.moods]
            glad = { jawOpne = 0.5, mouthSmileLeft = 2 }
        "#;
        library.add("head", &model(&["Open"])).add_graph("face", "face.toml", graph).unwrap();
        let faults = library.check("head", "face").unwrap_err();
        for suggestion in ["Open", "brow.l", "jawOpen", "0 and 1"] {
            assert!(faults.iter().any(|fault| fault.fix.contains(suggestion)), "{faults:?}");
        }
        assert!(faults.iter().all(|f| f.file == "face.toml" && f.line > 0 && !f.fix.is_empty()));
    }

    /// A triangle with two weights animated in opposite directions, and no bone channels.
    fn weight_clip() -> Model {
        weight_file(1., false)
    }

    fn weight_file(duration: f32, moves_head: bool) -> Model {
        let values = [0_f32, 0., 0., 1., 0., 0., 0., 1., 0., 0., duration, 0., 1., 1., 0.];
        let bytes: Vec<_> = values.iter().flat_map(|x| x.to_le_bytes()).collect();
        let channel = |sampler, path: &str| serde_json::json!({"sampler":sampler, "target":{"node":0, "path":path}});
        let mut channels = vec![channel(0, "weights")];
        if moves_head {
            channels.push(channel(1, "translation"));
        }
        let file = serde_json::json!({
            "asset": {"version":"2.0"}, "scene": 0, "scenes": [{"nodes":[0]}],
            "nodes": [{"name":"head","mesh":0}],
            "meshes": [{"extras":{"targetNames":["eyeBlinkLeft","jawOpen"]},
                "primitives": [{"attributes":{"POSITION":0},"targets":[{"POSITION":0},{"POSITION":0}]}]}],
            "buffers": [{"uri":"face.bin","byteLength":60}],
            "bufferViews": [{"buffer":0,"byteLength":60}],
            "accessors": [
                {"bufferView":0,"componentType":5126,"type":"VEC3","count":3},
                {"bufferView":0,"componentType":5126,"type":"SCALAR","count":2,"byteOffset":36},
                {"bufferView":0,"componentType":5126,"type":"SCALAR","count":4,"byteOffset":44},
                {"bufferView":0,"componentType":5126,"type":"VEC3","count":2}
            ],
            "animations": [{"name":"talk","channels":channels,
                "samplers":[{"input":1,"output":2},{"input":1,"output":3}]}]
        });
        agentengine_assets::read_gltf("face.gltf", file.to_string().as_bytes(), |_| Some(bytes.clone())).unwrap().model
    }

    #[test]
    fn shared_weights_follow_names_even_on_identical_skeletons_and_mix_with_a_mood() {
        let mut library = Library::new();
        library.share_clips("talk", &weight_clip());
        let one = model(&["jawOpen", "eyeBlinkLeft"]);
        let two = model(&["mesh|Eye_Blink_Left", "JAW_OPEN"]);
        library.add("one", &one).add("two", &two);
        library.add_graph("same", "same.toml", "clips_from = 'talk'\n[face.moods]\nglad = { jawOpen = 0.4 }").unwrap();
        let mut world = World::new();
        for name in ["one", "two", "one"] {
            library.check(name, "same").unwrap();
            let actor = world.spawn_unnamed();
            let animator = Animator { graph: "same".into(), ..Animator::playing(name, "talk") };
            world.with(actor, animator).with(actor, Face { mood: "glad".into(), blinks: 0., ..Face::default() });
            crate::animate(&mut world, &library, 0.25);
            let weights = library.pose_at(&world, actor, 15).unwrap().morphs;
            assert_eq!(weights, if name == "one" { [1., 0.25] } else { [0.25, 1.] });
        }
        let a = library.machine("one", "same").unwrap();
        let b = library.machine("two", "same").unwrap();
        assert!(a.rig.clip("talk").unwrap().shares_keys_with(b.rig.clip("talk").unwrap()));
        let raw = library.add_clips("two", "extra", &weight_clip()).unwrap();
        assert_eq!(raw, ["talk"]);
        let rig = library.rig("two").unwrap();
        assert_eq!(rig.sample(rig.clip("talk").unwrap(), 0.75).morphs, [0.75, 0.25]);
    }

    #[test]
    fn repeated_targets_keep_their_tracks_and_one_track_can_move_several_meshes() {
        let mut source = weight_clip();
        let mut library = Library::new();
        library.add("actor", &model(&["eyeBlinkLeft", "eyeBlinkLeft", "jawOpen"]));
        library.add_clips("actor", "one", &source).unwrap();
        let rig = library.rig("actor").unwrap();
        assert_eq!(rig.sample(rig.clip("talk").unwrap(), 0.25).morphs, [0.25, 0.25, 0.75]);
        source.morphs[0].names[1] = "eyeBlinkLeft".into();
        library.add_clips("actor", "two", &source).unwrap();
        let rig = library.rig("actor").unwrap();
        assert_eq!(rig.sample(rig.clip("talk").unwrap(), 0.25).morphs, [0.25, 0.75, 0.]);
        library.add("other", &model(&["eyeBlnkLeft"]));
        let fault = library.add_clips("other", "missing", &source).unwrap_err();
        assert!(fault.fix.contains("eyeBlnkLeft"));
    }

    #[test]
    fn each_clip_finds_the_mesh_that_it_moves_and_exact_spellings_take_priority() {
        use crate::{Clip, retarget};
        use agentengine_assets::{Interpolation, Path};
        let mut source = model(&["jawOpen"]);
        source.morphs.push(Morph { mesh: 1, ..source.morphs[0].clone() });
        let mut from = Rig::of(&source);
        for (i, name) in ["one", "two"].into_iter().enumerate() {
            let mut clip = Clip::empty(name, 1.);
            clip.push(vec![0.], i, Path::Weights, Interpolation::Step, &[0.25 + i as f32 * 0.5], 1);
            from.add_clip(clip);
        }
        let to = Rig::of(&model(&["jawOpen"]));
        let seat = std::sync::Arc::new(retarget::seat(&from, &to).unwrap());
        let fitted = retarget::clips(&from, &to).unwrap();
        for (i, expected) in [0.25, 0.75].into_iter().enumerate() {
            let shared = retarget::seated(&from.clips[i], &seat, &from, &to);
            assert_eq!(to.sample(&shared, 0.).morphs, [expected]);
            assert_eq!(to.sample(&fitted[i], 0.).morphs, [expected]);
        }
        let mut source = weight_clip();
        source.morphs[0].names = vec!["jawOpen".into(), "Jaw_Open".into()];
        let to = Rig::of(&model(&["mesh|jawOpen", "jawOpen"]));
        let clips = retarget::clips(&Rig::of(&source), &to).unwrap();
        assert_eq!(to.sample(&clips[0], 0.25).morphs, [0.75, 0.25]);
    }

    #[test]
    fn a_head_keeps_the_turn_of_a_missing_parent_with_or_without_another_clip() {
        use crate::{Clip, retarget};
        use agentengine_assets::{Interpolation, Path};
        let mut source = model(&["aa"]);
        source.nodes.truncate(2);
        source.nodes[0].name = "helper".into();
        source.nodes[1].name = "head".into();
        let mut from = Rig::of(&source);
        let mut target = model(&["aa"]);
        target.nodes.truncate(1);
        let to = Rig::of(&target);
        let turn = |name, bone| {
            let mut clip = Clip::empty(name, 1.);
            let q = std::f32::consts::FRAC_1_SQRT_2;
            clip.push(vec![0., 1.], bone, Path::Rotation, Interpolation::Linear, &[0., 0., 0., 1., 0., q, 0., q], 4);
            clip
        };
        let mut parent = turn("parent", 0);
        parent.push(vec![0.], 0, Path::Weights, Interpolation::Step, &[0.75], 1);
        from.add_clip(parent);
        for count in 1..=2 {
            if count == 2 {
                from.add_clip(turn("head", 1));
            }
            assert!(retarget::seat(&from, &to).is_none());
            let clips = retarget::clips(&from, &to).unwrap();
            assert_eq!(clips.len(), count);
            assert_eq!(to.sample(&clips[0], 1.).morphs, [0.75]);
            for clip in clips {
                let angle = to.sample(&clip, 1.).bones[0].rotation.get_angle().to_degrees();
                assert!((angle - 90.).abs() < 0.01, "{} turned {angle} degrees", clip.name);
            }
        }
    }

    #[test]
    fn an_enormous_time_in_a_file_is_safe_when_adding_a_clip() {
        let file = weight_file(1e30, true);
        let mut target = model(&["jawOpen"]);
        target.nodes[0].transform.basis = Quat::from_axis_angle(Vec3::UP, 0.7).into();
        let mut library = Library::new();
        library.add("target", &target);
        let fault = library.add_clips("target", "long.gltf", &file).unwrap_err();
        assert_eq!(fault.file, "long.gltf");
        assert!(fault.cause.contains("talk") && fault.fix.contains("split"));
        target.nodes[0].name = "other".into();
        library.add("target", &target);
        library.add_clips("target", "long.gltf", &file).unwrap();
        let rig = library.rig("target").unwrap();
        assert_eq!(rig.sample(rig.clip("talk").unwrap(), 0.).morphs, [1.]);
    }

    #[test]
    fn long_mouth_tracks_do_not_expand_to_bone_keys_and_excessive_rebakes_are_faults() {
        use crate::{Clip, retarget};
        use agentengine_assets::{Interpolation, Path};
        let mut from = Rig::of(&model(&["jawOpen"]));
        let mut long = Clip::empty("long", f32::MAX);
        long.push(vec![0.], 1, Path::Rotation, Interpolation::Step, &[0., 0., 0., 1.], 4);
        long.push(vec![0., f32::MAX], 0, Path::Weights, Interpolation::Linear, &[0., 1.], 1);
        from.add_clip(long);
        let mut target = model(&["jawOpen"]);
        target.nodes[0].transform.basis = Quat::from_axis_angle(Vec3::UP, 0.7).into();
        target.nodes[1].name = "extra".into();
        let to = Rig::of(&target);
        let clips = retarget::clips(&from, &to).unwrap();
        assert!(clips[0].shares_keys_with(&from.clips[0]));
        assert_eq!(to.sample(&clips[0], f32::MAX).morphs, [1.]);
        // A second clip needs a real rebake. The first still moves only the mouth here.
        let mut nod = Clip::empty("nod", 1.);
        nod.push(vec![0.], 0, Path::Rotation, Interpolation::Step, &[0., 0., 0., 1.], 4);
        from.add_clip(nod);
        let clips = retarget::clips(&from, &to).unwrap();
        assert!(!clips[1].shares_keys_with(&from.clips[1]));
        assert_eq!(to.sample(&clips[0], f32::MAX).morphs, [1.]);
        target.nodes[1].name = "jaw".into();
        let fault = retarget::clips(&from, &Rig::of(&target)).unwrap_err();
        assert!(fault.cause.contains("long") && fault.fix.contains("split"));
    }

    #[test]
    fn rebaking_bones_preserves_cubic_morph_keys_between_samples() {
        use crate::Clip;
        use agentengine_assets::{Interpolation, Path};
        let mut from = Rig::of(&model(&["jawOpen", "eyeBlinkLeft"]));
        let mut to = model(&["EyeBlinkLeft", "extra", "jawOpen"]);
        to.nodes[0].transform.basis = Quat::from_axis_angle(Vec3::UP, 0.7).into();
        let to = Rig::of(&to);
        let mut clip = Clip::empty("talk", 1.);
        clip.push(vec![0.], 0, Path::Rotation, Interpolation::Step, &[0., 0., 0., 1.], 4);
        clip.push(
            vec![0., 1.],
            0,
            Path::Weights,
            Interpolation::Cubic,
            &[0., 0., 0.1, 0.9, 0.25, 0., 0.5, 0., 0.8, 0.2, 0., 0.],
            2,
        );
        from.add_clip(clip);
        let made = crate::retarget::clips(&from, &to).unwrap();
        assert!(!made[0].shares_keys_with(&from.clips[0]));
        for t in [0., 0.005, 0.345, 0.99, 1.] {
            let own = from.sample(&from.clips[0], t);
            assert_eq!(to.sample(&made[0], t).morphs, [own.morphs[1], 0., own.morphs[0]]);
        }
    }
}
