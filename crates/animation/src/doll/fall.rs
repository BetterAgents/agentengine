//! The two sides of the handover, including the figure's travel through the world.
use super::{Doll, DollPlan, DollStart};
use crate::library::Own;
use crate::space::{join, unit};
use crate::{Animator, Library, Pose, Skeleton, Wish};
use agentengine_assets::Model;
use agentengine_core::{Basis, Fault, Result, Tick, Transform3D, Vec3};
use agentengine_world::{Entity, Transform, World};
use std::collections::BTreeMap;

impl Library {
    /// As [`crate::animate_with`], returning the figures that crossed a handover time this step. Where a recording
    /// leads one with a wish, its body has to follow with the speed of [`Library::led`].
    #[doc(hidden)]
    pub fn animate_collect(
        &self,
        world: &mut World,
        seconds: f64,
        tick: u64,
        wishes: &BTreeMap<Entity, (Wish, Entity)>,
    ) -> Vec<Entity> {
        let wish = |entity| wishes.get(&entity).map(|(wish, body)| (wish, Some(*body)));
        self.with_handovers(world, |_| true, |world| crate::library::advance(world, self, seconds, tick, wish, None))
    }

    /// Keep adjacent samples only for the figures this animation pass advances.
    pub(crate) fn with_handovers<T>(
        &self,
        world: &mut World,
        advances: impl Fn(Entity) -> bool,
        advance: impl FnOnce(&mut World) -> T,
    ) -> T {
        let mut pending = Vec::new();
        if self.has_doll_plans() {
            for (figure, doll) in world.all::<Doll>() {
                let Some(start) = doll.start.as_ref().filter(|_| advances(figure)) else { continue };
                let frame = world.global(figure);
                // A game can animate after physics one tick and before it the
                // next. The two samples must still be one interval apart.
                let before = start.advanced.then(|| self.places_in(world, figure, Some(frame)).unwrap_or_default());
                pending.push((figure, frame.origin, before));
            }
        }
        let ready = advance(world);
        for (figure, origin, before) in pending {
            let travel = world.global(figure).origin - origin;
            if let Some(start) = world.get_mut::<Doll>(figure).and_then(|d| d.start.as_mut()) {
                if let Some(before) = before {
                    start.before = before;
                    start.origin = origin;
                }
                start.origin += travel;
                start.advanced = true;
            }
        }
        ready
    }

    /// Put carried things at the solved limbs without advancing animation
    /// or moving the belongings of figures still under game control.
    /// Returns whether a carried transform changed.
    pub fn follow_limbs(&self, world: &mut World) -> bool {
        let moved = crate::attach::follow_for(world, self, super::on_ground);
        let stretched =
            crate::attach::span_for(world, self, |world, figure| figure.is_some_and(|e| super::on_ground(world, e)));
        moved || stretched
    }

    /// Fit the model with the clips of this graph, including shared clips.
    pub fn make_doll_plan(&self, model: &str, graph: &str, mesh: &Model) -> Result<DollPlan> {
        let machine = self.machine(model, graph)?;
        let rules = machine.graph.doll.clone().unwrap_or_default();
        let plan = DollPlan::of(mesh, &machine.rig, &rules)?;
        if plan.limbs.is_empty() {
            return Err(Fault::new(format!("no part of {model} can become a limb"))
                .fix("give the model a mesh with a skeleton and leave some bones in the doll"));
        }
        Ok(plan)
    }

    /// The origins and rotations of the limbs in model space before physics.
    pub fn limb_places(&self, world: &World, figure: Entity) -> Option<Vec<Transform>> {
        self.places_in(world, figure, None)
    }

    fn places_in(&self, world: &World, figure: Entity, frame: Option<Transform3D>) -> Option<Vec<Transform>> {
        let animator = world.get::<Animator>(figure)?;
        let plan = self.doll_plan(&animator.model, &animator.graph)?;
        let machine = self.machine(&animator.model, &animator.graph).ok()?;
        let own = Own::of(world, figure, self, 0);
        let mut pose = machine.body_pose(animator, &own);
        // A new blow starts on the displayed pose. Motor targets still
        // sample just the body in model space, before the doll stage.
        if frame.is_some() {
            super::rise::at_blow(&machine, &own, plan, animator, &mut pose);
        }
        plan.places(&pose, &machine.rig.skeleton, frame.unwrap_or(Transform3D::IDENTITY))
    }
}

impl DollStart {
    /// The world pose just before handing over.
    pub fn capture(library: &Library, world: &World, figure: Entity, blow: super::Blow) -> Option<Self> {
        let frame = world.global(figure);
        let before = library.places_in(world, figure, Some(frame))?;
        (!before.is_empty()).then_some(Self { before, blow, advanced: false, origin: frame.origin })
    }

    /// The second pose for the handover. When physics comes before animation,
    /// sample the next tick privately so a moving limb keeps its speed. Other
    /// figures, clip events and root motion still advance only in `animate`.
    pub fn next(&self, library: &Library, world: &World, figure: Entity, tick: u64) -> Option<Vec<Transform>> {
        self.next_with(library, world, figure, tick, |_| {})
    }

    /// As [Self::next], supplying the inputs of the upcoming animation pass.
    pub fn next_with(
        &self,
        library: &Library,
        world: &World,
        figure: Entity,
        tick: u64,
        inputs: impl FnOnce(&mut Animator),
    ) -> Option<Vec<Transform>> {
        self.handover(library, world, figure, tick, None, inputs).map(|(places, _)| places)
    }

    /// Also keep the playback that supplied the places. Bones without a body
    /// still use the clip, layers and grips when the figure stops advancing.
    /// `wish` is what [`Library::animate_collect`] would get for this figure.
    #[doc(hidden)]
    pub fn handover(
        &self,
        library: &Library,
        world: &World,
        figure: Entity,
        tick: u64,
        wish: Option<&(Wish, Entity)>,
        inputs: impl FnOnce(&mut Animator),
    ) -> Option<(Vec<Transform>, Option<Animator>)> {
        if self.advanced {
            return Some((library.places_in(world, figure, Some(world.global(figure)))?, None));
        }
        let animator = world.get::<Animator>(figure)?;
        let machine = library.machine(&animator.model, &animator.graph).ok()?;
        let mut own = Own::of(world, figure, library, tick);
        let mut next = animator.clone();
        if next.paused == 0 {
            inputs(&mut next);
        }
        // Even during a pause an attachment can move. As in animate, update
        // its target before step decides whether the weight and time advance.
        crate::attach::hold_for(world, library, figure, &mut next);
        let size = own.build.map_or(1., crate::Build::stride);
        let time = crate::animator::Passed::new(
            &next,
            Tick::DT,
            size,
            figure,
            tick,
            wish.map(|(wish, _)| wish),
            wish.is_some(),
        );
        let (mut travel, _) = next.step(&machine, time, None);
        let body = wish.filter(|_| crate::matching::leads(&machine, &next)).map(|(_, body)| *body);
        if body.is_some() {
            travel.distance = Vec3::ZERO;
        }
        if travel.distance != Vec3::ZERO || travel.turn != 0. {
            let (mut place, mut up) = (None, Some(figure));
            while let Some(one) = up {
                if let Some(mut transform) = world.get::<Transform>(one).copied() {
                    if one == body.unwrap_or(figure) {
                        travel.apply(Some(&mut transform), size);
                    }
                    // Keep the same order of multiplication as World::global.
                    let above = transform.matrix();
                    place = Some(place.map_or(above, |below| above * below));
                }
                up = world.parent(one);
            }
            own.place = place.unwrap_or(own.place);
        }
        let plan = library.doll_plan(&animator.model, &animator.graph)?;
        let mut pose = machine.body_pose(&next, &own);
        super::rise::at_blow(&machine, &own, plan, &next, &mut pose);
        let places = plan.places(&pose, &machine.rig.skeleton, own.place)?;
        Some((places, Some(next)))
    }
}

impl DollPlan {
    pub(super) fn places(&self, pose: &Pose, skeleton: &Skeleton, frame: Transform3D) -> Option<Vec<Transform>> {
        let places = pose.places(skeleton);
        self.limbs
            .iter()
            .map(|limb| {
                let place = frame * *places.get(limb.bone)?;
                Some(Transform {
                    position: place.origin,
                    rotation: unit(place.basis.get_rotation_quaternion()),
                    scale: place.basis.get_scale(),
                })
            })
            .collect()
    }
}

pub(super) fn apply(skeleton: &Skeleton, own: &Own, pose: &mut Pose, doll: &Doll, plan: &DollPlan) {
    let world = own.above.world;
    let mut places: Vec<Transform3D> = Vec::with_capacity(pose.bones.len());
    let mut limbs = plan.limbs.iter().zip(&doll.limbs).peekable();
    for (i, (bone, local)) in skeleton.bones.iter().zip(&mut pose.bones).enumerate() {
        let above = bone.parent.map_or(own.place, |up| places[up]);
        if let Some((_, &entity)) = limbs.next_if(|(limb, _)| limb.bone == i)
            && let Some(place) = world.get::<Transform>(entity)
        {
            // Take out the full parent scale before straightening the axes.
            let inverse = above.affine_inverse();
            local.position = inverse * place.position;
            local.rotation = unit((inverse.basis * Basis::from(place.rotation)).get_rotation_quaternion());
        }
        places.push(join(&above, &local.matrix()));
    }
}

impl super::LimbPlan {
    /// Velocity of the centre of mass and spin in degrees per second.
    pub fn motion(&self, previous: &Transform, current: &Transform, speed: Vec3) -> (Vec3, Vec3) {
        let spin = super::plan::angular(unit(current.rotation * previous.rotation.inverse())) * 60.;
        let centre = |p: &Transform| p.position + p.rotation * ((self.a * p.scale + self.b * p.scale) * 0.5);
        let velocity = (centre(current) - centre(previous)) * 60. + speed;
        (velocity, spin * 1f64.to_degrees())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DollPhase, Feet, Limb, mannequin, plant_feet};
    use agentengine_core::Quat;
    use agentengine_world::World;

    #[test]
    fn physics_changes_the_shown_pose_but_never_the_one_it_aims_at() {
        let mut lib = Library::with_mannequin();
        lib.add_graph("move", "move.toml", "[states.rest]\nclip = 'idle'\n[doll]").unwrap();
        let plan = lib.make_doll_plan("mannequin", "move", mannequin()).unwrap();
        lib.add_doll_plan("mannequin", "move", plan);
        let plan = lib.doll_plan("mannequin", "move").unwrap();
        for scale in [Vec3::splat(1.25), Vec3::new(2., 1., 1.)] {
            let mut world = World::new();
            let parent = world.spawn("platform");
            world.with(parent, Transform::at(Vec3::RIGHT * 1.75).turned(Vec3::UP, 35.).scaled(scale));
            let figure = world.spawn("figure");
            world.with(figure, Animator::with_graph("mannequin", "move")).with(figure, Transform::at(Vec3::FORWARD));
            world.attach(figure, Some(parent)).unwrap();
            let before = lib.body_pose(&world, figure).unwrap();
            let mut doll = Doll { phase: DollPhase::Falling, plan: plan.id, ..Doll::default() };
            for i in 0..plan.limbs.len() {
                let limb = world.spawn_unnamed();
                let place = Transform::at(Vec3::new(i as f32 * 0.16, 0.2, 0.1))
                    .turned(Vec3::BACK, 45.)
                    .turned(Vec3::RIGHT, i as f32 * 7.);
                world.with(limb, Limb { of: figure, part: i as u16 }).with(limb, place);
                doll.limbs.push(limb);
            }
            world.with(figure, doll.clone());
            assert_eq!(lib.body_pose(&world, figure).unwrap(), before);
            let skeleton = &lib.rig("mannequin").unwrap().skeleton;
            let shown = lib.pose(&world, figure).unwrap().places(skeleton);
            for (&entity, limb) in doll.limbs.iter().zip(&plan.limbs) {
                let place = world.global(figure) * shown[limb.bone];
                let wanted = world.get::<Transform>(entity).unwrap();
                assert!(place.origin.distance_to(wanted.position) < 1e-4);
                let angle = place.basis.get_rotation_quaternion().angle_to(wanted.rotation);
                assert!(angle < 0.002, "{scale:?}: {angle}");
            }
        }
    }

    #[test]
    fn feet_are_not_planted_from_the_fall_until_it_has_risen() {
        let mut world = World::new();
        let lib = Library::with_mannequin();
        let figure = world.spawn("figure");
        let hip = world.spawn("hip");
        world.with(figure, Animator::playing("mannequin", "idle")).with(figure, Feet::default());
        for (phase, plant) in [
            (DollPhase::Held, true),
            (DollPhase::Falling, false),
            (DollPhase::Lying, false),
            (DollPhase::Rising, false),
        ] {
            world.insert(figure, Doll { phase, limbs: vec![hip], ..Doll::default() });
            let mut asked = false;
            plant_feet(&mut world, &lib, 1. / 60., |_, _, _| {
                asked = true;
                None
            });
            assert_eq!(asked, plant, "{phase:?}");
        }
    }

    #[test]
    fn spin_moves_the_centre_of_mass() {
        let mut limb =
            DollPlan::of(mannequin(), &crate::Rig::of(mannequin()), &Default::default()).unwrap().limbs.remove(0);
        limb.a = Vec3::RIGHT;
        limb.b = Vec3::RIGHT * 2.;
        let previous = Transform { rotation: Quat::from_axis_angle(Vec3::UP, -1. / 60.), ..Transform::default() };
        let (velocity, spin) = limb.motion(&previous, &Transform::default(), Vec3::UP * 2.);
        let centre = Vec3::RIGHT * 1.5;
        assert!(velocity.distance_to(Vec3::UP * 2. + (centre - previous.rotation * centre) * 60.) < 1e-4);
        let mut next = Transform::default().turned(Vec3::UP, 30.);
        next.position = centre - next.rotation * centre;
        let (still, _) = limb.motion(&Transform::default(), &next, Vec3::ZERO);
        assert!(still.length() < 1e-5, "{still:?}");
        assert!(spin.distance_to(Vec3::UP * 1f64.to_degrees()) < 1e-3);
    }

    #[test]
    fn the_same_two_poses_in_either_order_of_animation_and_physics() {
        let mut lib = Library::with_mannequin();
        lib.add_graph("move", "move.toml", "[states.run]\nclip = 'run'\n[doll]").unwrap();
        let plan = lib.make_doll_plan("mannequin", "move", mannequin()).unwrap();
        lib.add_doll_plan("mannequin", "move", plan);
        let mut world = World::new();
        let figure = world.spawn("figure");
        world.with(figure, Animator::with_graph("mannequin", "move"));
        crate::animate(&mut world, &lib, Tick::DT);
        let mut start = DollStart::capture(&lib, &world, figure, Default::default()).unwrap();
        let next = start.next(&lib, &world, figure, 2).unwrap();
        assert_ne!(next, start.before);
        assert_eq!(lib.limb_places(&world, figure).unwrap(), start.before);
        crate::animate(&mut world, &lib, Tick::DT);
        assert_eq!(lib.limb_places(&world, figure).unwrap(), next);
        start.advanced = true;
        assert_eq!(start.next(&lib, &world, figure, 2).unwrap(), next);
    }

    #[test]
    fn a_paused_tick_does_not_predict_past_the_pause() {
        let mut lib = Library::with_mannequin();
        lib.add_graph("move", "move.toml", "[states.run]\nclip = 'run'\n[doll]").unwrap();
        let plan = lib.make_doll_plan("mannequin", "move", mannequin()).unwrap();
        lib.add_doll_plan("mannequin", "move", plan);
        let mut world = World::new();
        let figure = world.spawn("figure");
        world.with(figure, Animator::with_graph("mannequin", "move"));
        crate::animate(&mut world, &lib, Tick::DT);
        world.get_mut::<Animator>(figure).unwrap().pause(1);
        let mut start = DollStart::capture(&lib, &world, figure, Default::default()).unwrap();
        assert_eq!(start.next(&lib, &world, figure, 2).unwrap(), start.before);
        crate::animate(&mut world, &lib, Tick::DT);
        assert_eq!(world.get::<Animator>(figure).unwrap().paused, 0);
        start.advanced = true;
        assert_eq!(start.next(&lib, &world, figure, 2).unwrap(), start.before);
    }

    fn turn_mesh(seconds: f32) -> Model {
        let angle = |degrees: f64| Quat::from_axis_angle(Vec3::UP, degrees.to_radians());
        let [a, b] = [90., 120.].map(angle);
        let keys: Vec<_> =
            [0., seconds, a.x, a.y, a.z, a.w, b.x, b.y, b.z, b.w].into_iter().flat_map(f32::to_le_bytes).collect();
        let file = serde_json::json!({
            "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "root", "children": [1]}, {"name": "tip", "translation": [0,1,0],
                "rotation": [a.x,a.y,a.z,a.w]}],
            "buffers": [{"uri": "turn.bin", "byteLength": 40}],
            "bufferViews": [{"buffer": 0, "byteLength": 8}, {"buffer": 0, "byteOffset": 8, "byteLength": 32}],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "type": "SCALAR", "count": 2},
                {"bufferView": 1, "componentType": 5126, "type": "VEC4", "count": 2}
            ],
            "animations": [{"name": "turn", "channels": [{"sampler": 0, "target": {"node": 1, "path": "rotation"}}],
                "samplers": [{"input": 0, "output": 1, "interpolation": "LINEAR"}]}]
        });
        agentengine_assets::read_gltf("turn.gltf", file.to_string().as_bytes(), |_| Some(keys.clone())).unwrap().model
    }

    #[test]
    fn only_the_doll_graph_needs_a_distinct_fit_for_a_one_degree_difference() {
        let source = turn_mesh(1.);
        let mut mesh = source.clone();
        mesh.animations.clear();
        let graph = "clips_from = 'set'\n[states.go]\nclip = 'turn'";
        for order in [["plain", "doll"], ["doll", "plain"]] {
            let mut lib = Library::new();
            lib.share_clips("set", &source);
            lib.add_graph("plain", "plain.toml", graph).unwrap();
            lib.add_graph("doll", "doll.toml", &format!("{graph}\n[doll]")).unwrap();
            mesh.nodes[1].transform.basis = Basis::IDENTITY;
            lib.add("straight", &mesh);
            mesh.nodes[1].transform.basis = Quat::from_axis_angle(Vec3::UP, 1f64.to_radians()).into();
            lib.add("tilted", &mesh);
            for graph in order {
                let a = lib.machine("straight", graph).unwrap();
                let b = lib.machine("tilted", graph).unwrap();
                let shared = a.rig.clip("turn").unwrap().shares_keys_with(b.rig.clip("turn").unwrap());
                assert_eq!(shared, graph == "plain", "{order:?} {graph}");
            }
        }
    }

    #[test]
    fn a_long_shared_clip_is_rejected_before_it_is_resampled() {
        let source = turn_mesh(10_000_000.);
        let mut mesh = source.clone();
        mesh.animations.clear();
        mesh.nodes[1].transform.basis = Basis::IDENTITY;
        let mut lib = Library::new();
        lib.share_clips("set", &source);
        lib.add("straight", &mesh);
        lib.add_graph("move", "move.toml", "clips_from = 'set'\n[states.go]\nclip = 'turn'\n[doll]").unwrap();
        // Loading first makes the plan from whatever was fitted, then reports graph faults.
        let _ = lib.make_doll_plan("straight", "move", &mesh);
        let faults = lib.check("straight", "move").unwrap_err();
        assert!(
            faults
                .iter()
                .any(|f| f.cause.contains("turn") && f.cause.contains("too many samples") && f.fix.contains("split")),
            "{faults:?}"
        );
    }

    #[test]
    fn a_shared_clip_does_not_depend_on_which_figure_loaded_first() {
        let source = turn_mesh(1.);
        let mut mesh = source.clone();
        mesh.animations.clear();
        let library = |warm: bool| {
            let mut lib = Library::new();
            lib.share_clips("set", &source);
            lib.add_graph("move", "move.toml", "clips_from = 'set'\n[states.go]\nclip = 'turn'\n[doll]").unwrap();
            let mut mesh = mesh.clone();
            if warm {
                mesh.nodes[1].transform.basis = Basis::IDENTITY;
                lib.add("straight", &mesh);
                lib.machine("straight", "move").unwrap();
            }
            mesh.nodes[1].transform.basis = Quat::from_axis_angle(Vec3::UP, 1f64.to_radians()).into();
            lib.add("tilted", &mesh);
            let mut part =
                DollPlan::of(mannequin(), &crate::Rig::of(mannequin()), &Default::default()).unwrap().limbs.remove(0);
            part.bone = 1;
            lib.add_doll_plan("tilted", "move", DollPlan { limbs: vec![part], ..DollPlan::default() });
            lib
        };
        let (warm, cold) = (library(true), library(false));
        let mut world = World::new();
        let figure = world.spawn("figure");
        world.with(figure, Animator::with_graph("tilted", "move"));
        crate::animate(&mut world, &warm, Tick::DT);
        let start = DollStart::capture(&warm, &world, figure, Default::default()).unwrap();
        assert_eq!(start.before, cold.limb_places(&world, figure).unwrap());
        let next = start.next(&warm, &world, figure, 2).unwrap();
        assert_ne!(next, start.before);
        assert_eq!(next, start.next(&cold, &world, figure, 2).unwrap());
    }

    #[test]
    fn a_handover_needs_a_time_in_the_clip_even_when_a_step_covers_entire_loops() {
        let mut lib = Library::new();
        lib.add("rod", &turn_mesh(0.125));
        for (speed, at, valid) in [(1., 2., false), (7.5, 0.06, true), (15., 0.06, true)] {
            let graph = format!("[states.go]\nclip = 'turn'\nspeed = {speed}\nlimp = {at}");
            lib.add_graph("go", "go.toml", &graph).unwrap();
            assert_eq!(lib.check("rod", "go").is_ok(), valid);
            let mut world = World::new();
            let figure = world.spawn("rod");
            world.with(figure, Animator::with_graph("rod", "go"));
            for tick in 1..=20 {
                let ready = lib.animate_collect(&mut world, Tick::DT, tick, &Default::default());
                assert_eq!(ready.contains(&figure), valid, "speed {speed}, tick {tick}");
            }
        }
    }

    #[test]
    fn root_travel_is_part_of_both_handover_orders() {
        let keys: Vec<_> = [0_f32, 1., 0., 0., 0., 0., 0., -1.].into_iter().flat_map(f32::to_le_bytes).collect();
        let file = serde_json::json!({
            "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "root"}],
            "buffers": [{"uri": "move.bin", "byteLength": 32}],
            "bufferViews": [{"buffer": 0, "byteLength": 8}, {"buffer": 0, "byteOffset": 8, "byteLength": 24}],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "type": "SCALAR", "count": 2},
                {"bufferView": 1, "componentType": 5126, "type": "VEC3", "count": 2}
            ],
            "animations": [{"name": "slide", "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}],
                "samplers": [{"input": 0, "output": 1, "interpolation": "LINEAR"}]}]
        });
        let mesh = agentengine_assets::read_gltf("move.gltf", file.to_string().as_bytes(), |_| Some(keys.clone()))
            .unwrap()
            .model;
        let mut lib = Library::new();
        lib.add("rod", &mesh);
        lib.add_graph("move", "move.toml", "[states.go]\nclip = 'slide'\n[clips.slide]\nroot = 'move'\n[doll]")
            .unwrap();
        let mut root =
            DollPlan::of(mannequin(), &crate::Rig::of(mannequin()), &Default::default()).unwrap().limbs.remove(0);
        root.bone = 0;
        lib.add_doll_plan("rod", "move", DollPlan { limbs: vec![root.clone()], ..DollPlan::default() });
        let mut world = World::new();
        let parent = world.spawn("platform");
        let figure = world.spawn("rod");
        let platform = Transform::at(Vec3::RIGHT * 2.).turned(Vec3::UP, 45.);
        world.with(parent, platform);
        world.with(figure, Animator::with_graph("rod", "move")).with(figure, Transform::default());
        world.attach(figure, Some(parent)).unwrap();
        crate::animate(&mut world, &lib, Tick::DT);
        let start = DollStart::capture(&lib, &world, figure, Default::default()).unwrap();
        let predicted = start.next(&lib, &world, figure, 2).unwrap();
        let (velocity, _) = root.motion(&start.before[0], &predicted[0], Vec3::UP);
        assert!(velocity.distance_to(platform.forward() + Vec3::UP) < 1e-4, "{velocity:?}");
        world.insert(figure, Doll { start: Some(start), ..Doll::default() });
        lib.animate_collect(&mut world, Tick::DT, 2, &Default::default());
        let pending = |world: &World| world.get::<Doll>(figure).unwrap().start.clone().unwrap();
        assert_eq!(pending(&world).next(&lib, &world, figure, 2).unwrap(), predicted);
        // Physics ran first on the preceding tick and will run last on this one.
        lib.animate_collect(&mut world, Tick::DT, 3, &Default::default());
        let start = pending(&world);
        assert_eq!(start.before, predicted);
        let now = start.next(&lib, &world, figure, 3).unwrap();
        let (velocity, _) = root.motion(&start.before[0], &now[0], Vec3::ZERO);
        assert!(velocity.distance_to(platform.forward()) < 1e-4, "{velocity:?}");
        assert_eq!(start.origin, world.global(figure).origin);
    }

    #[test]
    fn timed_handover_follows_the_same_gait_intervals_as_clip_events() {
        for (pace, parameters) in [("'speed'", "speed = 2.0"), ("['side', 'ahead']", "side = 0.0\nahead = 2.0")] {
            let mut lib = Library::with_mannequin();
            let graph = format!(
                "[parameters]\n{parameters}\n[states.go]\nclip = 'walk'\npace = {pace}\nlimp = 0.25\n[clips.walk]\npace = 1.0\nevents = {{ mark = [0.25] }}"
            );
            lib.add_graph("go", "go.toml", &graph).unwrap();
            let mut world = World::new();
            let figure = world.spawn("figure");
            world.with(figure, Animator::with_graph("mannequin", "go"));
            let mut times = Vec::new();
            for tick in 1..=70 {
                let ready = lib.animate_collect(&mut world, Tick::DT, tick, &Default::default());
                let animator = world.get::<Animator>(figure).unwrap();
                assert_eq!(ready.contains(&figure), animator.has_fired("mark"), "tick {tick}");
                if !ready.is_empty() {
                    times.push(tick);
                }
            }
            assert!(times.len() >= 2, "{times:?}");
            if pace == "'speed'" {
                assert_eq!(times[0], 8);
            }
        }
    }
}
