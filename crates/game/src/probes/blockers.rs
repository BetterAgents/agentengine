//! The same oriented solid boxes for the probes and the overlay.
use crate::{
    BlocksLight, Material,
    library::Library,
    places::Places,
    stage::{Stage, hidden},
};
use agentengine_core::{Color, Fault, Result, Transform3D, Vec3};
use agentengine_render::{Blocker, Environment};
use agentengine_world::{Entity, World};
use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "physics")]
const PARTS: usize = 8;

/// Each box has unit axes and half lengths in world metres.
pub(crate) fn boxes(
    world: &World,
    entity: Entity,
    place: Transform3D,
    mark: &BlocksLight,
) -> Result<Vec<(Transform3D, Vec3)>> {
    let sized = |place: Transform3D, size: Vec3| (place.orthonormalized(), place.basis.get_scale().abs() * size * 0.5);
    if let Some(size) = mark.size {
        return Ok(vec![sized(place, size)]);
    }
    let no_box = || {
        Fault::new(format!("{}.blocks_light has no box", world.label(entity)))
            .fix("give it `size = [1, 2, 0.1]`, a box mesh with `solid = {}`, or a box collider")
    };
    #[cfg(feature = "physics")]
    if let Some(collider) = world.get::<crate::physics::Collider>(entity) {
        use crate::physics::Shape;
        // As when the physics fits a compound, leave an orthogonal box and a scale after each turn.
        // A rotation under unequal scale can otherwise shear the next part's offset.
        let local = |parent: Transform3D, rotation: agentengine_core::Quat, offset| {
            let basis = parent.basis.orthonormalized().scaled_local(parent.basis.get_scale().abs());
            Transform3D { basis, ..parent } * Transform3D::new(agentengine_core::Basis::from(rotation), offset)
        };
        let place = local(place, collider.rotation, collider.offset);
        return match &collider.shape {
            Shape::Box { size } => Ok(vec![sized(place, *size)]),
            Shape::Compound { parts } if parts.len() > PARTS => {
                Err(Fault::new(format!("{}.blocks_light has {} parts", world.label(entity), parts.len()))
                    .fix("give `blocks_light` one size or use at most eight box parts"))
            }
            Shape::Compound { parts } if !parts.is_empty() => parts
                .iter()
                .map(|part| {
                    let Shape::Box { size } = part.shape else { return Err(no_box()) };
                    Ok(sized(local(place, part.rotation, part.offset), size))
                })
                .collect(),
            _ => Err(no_box()),
        };
    }
    // Before the first physics step `solid` may not have its collider yet.
    #[cfg(any(feature = "physics", feature = "physics-flat"))]
    if world.has::<crate::Solid>(entity)
        && let Some(crate::Mesh::Box { size } | crate::Mesh::RoundedBox { size, .. }) = world.get::<crate::Mesh>(entity)
    {
        return Ok(vec![sized(place, *size)]);
    }
    Err(no_box())
}

/// Called after automatic placement, so a fault can name the entity outside every grid.
pub(crate) fn add(
    env: &mut Environment,
    world: &World,
    places: &Places,
    weight: f64,
    library: &Library,
    stage: &Stage,
    faults: &mut Vec<Fault>,
) {
    if world.first::<BlocksLight>().is_none() {
        return;
    }
    let mut all = Vec::new();
    let mut panels = std::collections::HashMap::new();
    for (entity, mark) in world.all::<BlocksLight>() {
        if hidden(world, entity) {
            continue;
        }
        let parts = match boxes(world, entity, places.global(world, entity, weight), mark) {
            Ok(parts) => parts,
            Err(fault) => {
                faults.push(fault);
                continue;
            }
        };
        if all.len() + parts.len() > Blocker::MAX {
            faults.push(
                Fault::new(format!("{}.blocks_light exceeds the limit of 64 boxes", world.label(entity)))
                    .fix("combine several boxes into one with `blocks_light.size`, or hide unused blockers"),
            );
            break;
        }
        let material = || world.get::<Material>(entity).map(|own| library.materials().whole(own).color);
        let [r, g, b, _] = mark.color.or_else(material).unwrap_or(Color::WHITE).srgb_to_linear().to_array();
        let panel = stage.light_panel(world, entity);
        for (part, (place, half)) in parts.into_iter().enumerate() {
            let key = entity.to_bits() ^ ((part as u64) << 61);
            let one = Blocker { key, place: place.into(), half: half.to_array(), color: [r, g, b] };
            if let Err(mut fault) = one.check(env.probes.as_deref()) {
                fault.cause = format!("{}.blocks_light, {}", world.label(entity), fault.cause);
                faults.push(fault);
            } else {
                if let Some(node) = panel {
                    panels.insert(key, node);
                }
                all.push(one);
            }
        }
    }
    // Keep the pipelines ready when every marked box is hidden.
    env.blockers = Some(Arc::new(all));
    env.blocker_panels = (!panels.is_empty()).then(|| Arc::new(panels));
}

/// Only the work on moving boxes in the last finished picture. It may contain several views.
pub(crate) fn cost(passes: &[(String, Duration)]) -> Option<f64> {
    passes
        .iter()
        .filter(|(name, _)| {
            matches!(name.as_str(), "measure blockers" | "sort blockers" | "light blockers" | "bounce blockers")
        })
        .map(|(_, time)| *time)
        .reduce(|a, b| a + b)
        .map(|time| time.as_secs_f64() * 1000.)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_world::Transform;

    #[test]
    fn a_frame_report_sums_only_the_live_passes_when_available() {
        let pass = |name: &str, ms| (name.to_owned(), Duration::from_millis(ms));
        let mut passes = vec![pass("whole", 17), pass("solid", 6)];
        assert_eq!(cost(&passes), None);
        passes.extend([pass("measure blockers", 1), pass("light blockers", 2), pass("bounce blockers", 4)]);
        assert_eq!(cost(&passes), Some(7.));
        passes.push(pass("light blockers", 1));
        assert_eq!(cost(&passes), Some(8.));
        passes.push(pass("sort blockers", 2));
        assert_eq!(cost(&passes), Some(10.));
    }

    fn collected(world: &World, places: &Places, weight: f64) -> (Vec<Blocker>, Vec<Fault>) {
        let library = Library::from_origin(Default::default(), crate::library::Origin::Cooked(None));
        let mut faults = Vec::new();
        let mut env =
            Environment { probes: crate::probes::wanted(world, places, weight, &mut faults), ..Default::default() };
        add(&mut env, world, places, weight, &library, &Stage::default(), &mut faults);
        (env.blockers.unwrap().as_ref().clone(), faults)
    }

    #[test]
    fn only_boxes_with_panels_wait_for_the_draw_list() -> Result<()> {
        let library = Library::from_origin(Default::default(), crate::library::Origin::Cooked(None));
        let mut world = World::new();
        let grid = world.spawn("grid");
        world.with(grid, crate::Probes::default());
        let hinge = world.spawn("hinge");
        let panel = world.spawn("panel");
        let bare = world.spawn("box");
        let mark = BlocksLight { size: Some(Vec3::new(1., 2., 0.1)), color: None };
        world.with(hinge, mark).with(bare, mark).with(panel, crate::Mesh::cuboid(1., 2., 0.1));
        world.attach(panel, Some(hinge))?;
        let mut stage = crate::geometry::stage(&world, &library)?;
        let mut ids = Vec::new();
        stage.scene.visit(u32::MAX, |id, _, _| ids.push(id));
        assert_eq!(ids.len(), 1);
        let id = ids[0];
        stage.scene.set_cell(id, Some(agentengine_render::DrawCell { name: "door".into(), door: true }));
        let places = Places::default();
        let mut faults = Vec::new();
        let mut env =
            Environment { probes: crate::probes::wanted(&world, &places, 1., &mut faults), ..Default::default() };
        add(&mut env, &world, &places, 1., &library, &stage, &mut faults);
        assert!(faults.is_empty(), "{faults:?}");
        assert_eq!(env.blockers.unwrap().len(), 2);
        let linked = env.blocker_panels.unwrap();
        assert_eq!(linked.len(), 1);
        assert_eq!(linked[&hinge.to_bits()], id);

        // A nested mark owns its panel. A hidden child supplies none.
        world.with(panel, crate::Hidden);
        assert_eq!(stage.light_panel(&world, hinge), None);
        world.remove::<crate::Hidden>(panel);
        world.with(panel, mark);
        assert_eq!(stage.light_panel(&world, hinge), None);
        assert_eq!(stage.light_panel(&world, panel), Some(id));
        Ok(())
    }

    #[test]
    fn a_box_with_a_surface_function_has_the_plain_color() {
        let mut world = World::new();
        let grid = world.spawn("grid");
        world.with(grid, crate::Probes::default());
        let color = Color::rgb(1., 0., 0.5);
        let own = Material { shader: Some("lava".into()), ..Material::color(color) };
        let mark = BlocksLight { size: Some(Vec3::ONE), color: None };
        let one = world.spawn("one");
        world.with(one, mark).with(one, own);
        let (all, faults) = collected(&world, &Places::default(), 1.);
        assert!(faults.is_empty(), "{faults:?}");
        assert_eq!(all[0].color, color.srgb_to_linear().to_array()[..3]);
    }

    #[test]
    fn invalid_boxes_name_their_entity_and_explain_the_fix() {
        let mut world = World::new();
        let grid = world.spawn("grid");
        world.with(grid, crate::Probes::default());
        for (name, size, position) in [
            ("missing", None, Vec3::ZERO),
            ("flat", Some(Vec3::ZERO), Vec3::ZERO),
            ("distant", Some(Vec3::ONE), Vec3::RIGHT * 30.),
        ] {
            let id = world.spawn(name);
            world.with(id, Transform::at(position)).with(id, BlocksLight { size, color: None });
        }
        let (all, faults) = collected(&world, &Places::default(), 1.);
        assert!(all.is_empty());
        for name in ["missing", "flat", "distant"] {
            assert!(faults.iter().any(|f| f.cause.contains(name) && !f.fix.is_empty()), "{faults:?}");
        }
        assert_eq!(faults.len(), 3);
    }

    #[test]
    fn the_size_in_a_file_has_three_positive_lengths() {
        use agentengine_reflect::{json, parse};
        let fault = parse::<BlocksLight>(&json!({"size": [0.1, 0., 2.]})).unwrap_err();
        assert!(fault.cause.contains("size") && fault.fix.contains("positive"), "{fault}");
        assert_eq!(parse::<BlocksLight>(&json!({})).unwrap(), BlocksLight::default());
    }

    #[test]
    fn the_limit_counts_visible_boxes_and_the_overlay_follows_interpolation() {
        let mut world = World::new();
        let grid = world.spawn("grid");
        world.with(grid, crate::Probes::default());
        let panel = world.spawn("leaf");
        let mark = BlocksLight { size: Some(Vec3::new(1., 2., 0.2)), color: Some(Color::WHITE) };
        world.with(panel, mark).with(panel, Transform::default().scaled(Vec3::new(2., 1., 3.)));
        let mut places = Places::default();
        places.keep(Some(&world));
        world.get_mut::<Transform>(panel).unwrap().position.x = 4.;
        let (all, faults) = collected(&world, &places, 0.5);
        assert!(faults.is_empty(), "{faults:?}");
        assert_eq!(all[0].place.origin, [2., 0., 0.]);
        assert!(Vec3::from(all[0].half).is_equal_approx(Vec3::new(1., 1., 0.3)));
        let mut marks = crate::Marks::default();
        crate::overlays::draw("blockers", &world, &places, 0.5, &crate::stage::Stage::default(), &mut marks);
        assert_eq!((marks.lines.len(), marks.labels.len()), (12, 1));
        assert_eq!(marks.labels[0].0, Vec3::RIGHT * 2.);
        for i in 0..Blocker::MAX {
            let extra = world.spawn(&format!("other{i}"));
            world.with(extra, mark);
        }
        let (all, faults) = collected(&world, &places, 1.);
        assert_eq!(all.len(), Blocker::MAX);
        assert_eq!(faults.len(), 1);
        assert!(faults[0].cause.contains("64"));
        world.with(panel, crate::Hidden);
        let (all, faults) = collected(&world, &places, 1.);
        assert_eq!(all.len(), Blocker::MAX);
        assert!(faults.is_empty());
    }

    #[cfg(feature = "physics")]
    #[test]
    fn a_compound_turns_around_its_own_offset_inside_the_parent() {
        use crate::physics::{Collider, Piece, Shape};
        use agentengine_core::{Basis, Quat};
        let mut world = World::new();
        let (parent, child) = (world.spawn("parent"), world.spawn("leaf"));
        let mark = BlocksLight::default();
        let outer = Transform::at(Vec3::UP).turned(Vec3::UP, 25.);
        world.with(parent, outer).with(child, Transform::at(Vec3::RIGHT)).with(child, mark);
        world.attach(child, Some(parent)).unwrap();
        let piece = Piece {
            shape: Shape::Box { size: Vec3::new(1., 2., 0.25) },
            offset: Vec3::BACK,
            rotation: Quat::from_axis_angle(Vec3::RIGHT, 0.7),
        };
        let collider = Collider {
            shape: Shape::Compound { parts: vec![piece.clone(); 8] },
            offset: Vec3::UP,
            rotation: Quat::from_axis_angle(Vec3::UP, 1.1),
            ..Default::default()
        };
        let local = Transform3D::new(Basis::from(collider.rotation), collider.offset);
        let part = Transform3D::new(Basis::from(piece.rotation), piece.offset);
        world.with(child, collider);
        let global = Places::default().global(&world, child, 1.);
        let parts = boxes(&world, child, global, &mark).unwrap();
        assert_eq!(parts.len(), 8);
        assert!(crate::scenery::is_mover(&world, child));
        let expected = outer.matrix() * Transform::at(Vec3::RIGHT).matrix() * local * part;
        assert!(parts[0].0.is_equal_approx(expected));
        assert!(parts[0].1.is_equal_approx(Vec3::new(0.5, 1., 0.125)));
        world.get_mut::<Collider>(child).unwrap().shape = Shape::Compound { parts: vec![piece; 9] };
        let err = boxes(&world, child, global, &mark).unwrap_err();
        assert!(err.cause.contains("leaf") && err.fix.contains("eight"));
        let explicit = BlocksLight { size: Some(Vec3::ONE), ..mark };
        assert_eq!(boxes(&world, child, global, &explicit).unwrap().len(), 1);
    }

    #[cfg(feature = "physics")]
    #[test]
    fn a_compound_under_unequal_scale_keeps_the_axes_of_the_collider() {
        use crate::physics::{Collider, Piece, Shape};
        use agentengine_core::Quat;
        let mut world = World::new();
        let id = world.spawn("leaf");
        let part = Piece { shape: Shape::Box { size: Vec3::ONE }, offset: Vec3::BACK, rotation: Quat::IDENTITY };
        let body = Collider {
            rotation: Quat::from_axis_angle(Vec3::UP, std::f64::consts::FRAC_PI_4),
            shape: Shape::Compound { parts: vec![part] },
            ..Default::default()
        };
        world.with(id, body);
        let parent = Transform::default().scaled(Vec3::new(2., 1., 1.)).matrix();
        let (pose, half) = boxes(&world, id, parent, &BlocksLight::default()).unwrap()[0];
        let length = 2.5_f32.sqrt();
        assert!(half.is_equal_approx(Vec3::new(length, 1., length) * 0.5));
        assert!(pose.origin.is_equal_approx(pose.basis * Vec3::BACK * f64::from(length)));
    }

    #[cfg(any(feature = "physics", feature = "physics-flat"))]
    #[test]
    fn a_solid_box_works_before_the_first_physics_step() {
        let mut world = World::new();
        let panel = world.spawn("leaf");
        let mark = BlocksLight::default();
        world.with(panel, crate::Mesh::cuboid(1., 2., 0.1)).with(panel, crate::Solid::default()).with(panel, mark);
        let parts = boxes(&world, panel, Transform3D::IDENTITY, &mark).unwrap();
        assert_eq!(parts[0].1, Vec3::new(0.5, 1., 0.05));
        assert!(crate::scenery::is_mover(&world, panel));
    }
}
