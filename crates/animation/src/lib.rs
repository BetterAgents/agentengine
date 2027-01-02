#![doc = include_str!("../README.md")]
mod animator;
mod attach;
mod body;
mod clip;
mod condition;
pub mod correct;
mod describe;
pub mod doll;
pub mod face;
mod feet;
mod graph;
mod ik;
mod library;
mod machine;
pub mod matching;
mod overlay;
mod pose_order;
mod poses;
mod retarget;
mod review;
mod rig;
mod skeleton;
mod space;
mod steps;
mod traverse;
pub mod twist;
mod value;

pub use animator::{Animator, Goal, GoalKind, Grip, Playing, Track};
pub use attach::{Attached, Spans, attach_to_bone};
pub use body::{Build, Sway};
pub use clip::{Clip, Event};
pub use describe::describe;
pub use doll::{Blow, Doll, DollPhase, DollPlan, Limb, LimbPlan};
pub use face::{Face, Mouth, MouthHead, Saying};
pub use feet::{Feet, Floor, Footing, Sole, footing, plant_feet, plant_feet_on};
pub use graph::{ClipRules, FADE, Figure, Graph, Layer, Root, State, Transition};
pub use library::{Led, Library, Movement, animate, animate_at, animate_led, animate_with, events, play};
pub use matching::{Choice, Cut, Frame, Lead, Motions, Verdict, Why, Wish};
pub use overlay::{OVERLAYS, Overlay, overlay, overlay_at, overlay_named};
pub use poses::Poses;
pub use review::{Finding, Picture, Remedy, Review, review, review_text, solid};
pub use rig::{Rig, Shown};
pub use skeleton::{Bone, Local, Mask, Pose, Skeleton};
pub use traverse::{Moment, Motion, Traversal};
pub use value::{Amount, Beginning, Names, Parameter, Spot, Times};

use agentengine_assets::{Model, read_gltf};
use agentengine_world::Types;
use std::sync::LazyLock;

/// The file of the figure that comes with the engine: a person of 1.8 m with the clips `idle`, `walk`, `run`,
/// `jump`, `fall` and `wave`.
pub const MANNEQUIN: &[u8] = include_bytes!("../assets/mannequin.glb");

/// The figure that comes with the engine.
pub fn mannequin() -> &'static Model {
    static MODEL: LazyLock<Model> =
        LazyLock::new(|| read_gltf("mannequin.glb", MANNEQUIN, |_| None).map(|gltf| gltf.model).unwrap_or_default());
    &MODEL
}

/// Everything here that an entity can carry. A game adds it to the types of its world.
pub fn types(types: &mut Types) {
    types.add::<Animator>().add::<Feet>().add::<Attached>().offer::<Spans>().offer::<Build>();
    types.offer::<Doll>().offer::<Limb>().offer::<Face>();
}

#[test]
fn optional_components_yield_to_a_game_and_cuts_are_absent_until_used() {
    use agentengine_reflect::{Component, Reflect, load, save, state_hash};
    #[derive(Clone, Component, Reflect)]
    #[component(name = "face")]
    struct OwnFace(String);

    for before in [false, true] {
        let mut list = Types::new();
        if before {
            list.add::<OwnFace>();
        }
        types(&mut list);
        if !before {
            list.add::<OwnFace>();
        }
        assert!(["face", "doll", "limb"].into_iter().all(|name| list.contains(name)));
        assert_eq!(list.taken().next().unwrap().1[1], std::any::type_name::<OwnFace>());
    }
    let mut playing = Playing { state: "move".into(), ..Playing::default() };
    assert!(playing.to_save().get("cuts").is_none());
    // Saved before cuts were part of a playing state.
    let before = 0xd2d5_9d73_694c_e7af;
    assert_eq!(state_hash(&playing), before);
    assert_eq!(load::<Playing>(&save(&playing)).unwrap().0, playing);
    playing.cuts.push(Cut { clip: 2, time: 1.5, since: 0.1 });
    assert_ne!(state_hash(&playing), before);
    assert_eq!(load::<Playing>(&save(&playing)).unwrap().0, playing);
}

#[cfg(doctest)]
#[doc = include_str!("../Moving.md")]
struct Moving;
