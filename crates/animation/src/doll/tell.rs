//! The same limits in the model report, in the picture and in a recording of a fall.
use super::{Doll, DollPlan, Graph, Library, LimbPlan, Model, Overlay, Rig};
use crate::retarget::part;
use crate::space::{By, unit};
use crate::{Animator, Clip};
use agentengine_core::{Color, Quat, Vec3, math::real};
use agentengine_world::{Entity, Transform, World};

impl LimbPlan {
    /// Degrees outside the cone, below the low twist and above the high twist, respectively.
    /// Keep the two ends separate. A pose that starts beyond one cannot excuse going past the other.
    pub fn excess(&self, relative: Quat) -> [f32; 3] {
        let (swing, twist) = self.angles(relative);
        [swing - self.swing, self.twist[0] - twist, twist - self.twist[1]].map(|angle| angle.max(0.))
    }
}

fn widest(scale: Vec3) -> f32 {
    scale.x.abs().max(scale.y.abs()).max(scale.z.abs())
}

pub(crate) fn tell(model: &Model, rig: &Rig, graph: Option<&Graph>) -> Vec<String> {
    let rules = graph.and_then(|g| g.doll.as_ref());
    if rules.is_none() && model.skins.is_empty() && rig.clips.is_empty() {
        return Vec::new();
    }
    let plan = match DollPlan::of(model, rig, rules.unwrap_or(&Default::default())) {
        Ok(plan) => plan,
        Err(fault) => return vec![format!("doll, {fault}")],
    };
    if plan.limbs.is_empty() {
        return Vec::new();
    }
    let skeleton = &rig.skeleton;
    let rest = skeleton.rest.places(skeleton);
    let name = |limb: &LimbPlan| skeleton.bones[limb.bone].name.as_str();
    let basis = if graph.is_some() { "" } else { " (embedded clips and default rules)" };
    let mut lines = vec![
        format!("doll, {} limbs, limits from {} clips{basis}", plan.limbs.len(), rig.clips.len()),
        format!(
            "  {:<16} {:<16} {:>8} {:>8} {:>8} {:>14}",
            "bone", "parent", "length m", "mass kg", "swing °", "twist °"
        ),
    ];
    for limb in &plan.limbs {
        // End to end, including both round caps. The points of a capsule live in bone space.
        let place = rest[limb.bone];
        let radius = limb.radius * widest(place.basis.get_scale());
        let length = ((place * limb.a).distance_to(place * limb.b) + 2. * f64::from(radius))
            * graph.map_or(1., |g| g.figure.scale);
        let parent = limb.parent.map(|i| &plan.limbs[usize::from(i)]);
        let [low, high] = limb.twist;
        let (swing, twist) = if parent.is_some() {
            (format!("{:.1}", limb.swing), format!("{low:.1}..{high:.1}"))
        } else {
            ("-".into(), "-".into())
        };
        lines.push(format!(
            "  {:<16} {:<16} {length:>8.3} {:>8.2} {swing:>8} {twist:>14}",
            name(limb),
            parent.map_or("-", name),
            limb.mass
        ));
    }
    lines.extend(plan.notes.into_iter().map(|note| format!("  {note}")));
    lines.extend(no_way_up(rig, plan.limbs[0].bone).map(|advice| format!("  {advice}")));
    lines
}

/// What is missing for getting up. Who falls can come to rest on either side, but a clip to stand up with begins on one,
/// or does not begin lying at all.
fn no_way_up(rig: &Rig, hip: usize) -> Option<String> {
    let skeleton = &rig.skeleton;
    let turned = |pose: &crate::Pose| unit(pose.places(skeleton)[hip].basis.get_rotation_quaternion());
    let front = turned(&skeleton.rest).inverse() * skeleton.facing()?;
    let clips = rig.clips.iter().filter(|clip| clip.name.starts_with("rise") && clip.length > 0.);
    let top = ["head", "neck", "chest"].into_iter().find_map(|name| part(skeleton, name, None))?;
    // Degrees between its trunk and the vertical.
    let leans = |clip: &Clip| {
        let places = rig.sample(clip, 0.).places(skeleton);
        let trunk = places[top].origin - places[hip].origin;
        real::atan2(real::hypot(trunk.x(), trunk.z()), trunk.y()).to_degrees()
    };
    let (lying, others): (Vec<_>, Vec<_>) = clips.partition(|clip| leans(clip) > 45.);
    if let (true, Some(clip)) = (lying.is_empty(), others.first()) {
        return Some(format!(
            "no clip to stand up with begins lying. `{}` begins with the trunk {:.0} degrees from upright, so whoever \
             fell is pulled up to there before it plays. fix: add one whose first pose lies on the ground, named \
             `rise_front` or `rise_back`",
            clip.name,
            leans(clip)
        ));
    }
    let backs: Vec<_> = lying.into_iter().map(|clip| (turned(&rig.sample(clip, 0.)) * front).y > 0.).collect();
    let (here, there) = match (backs.contains(&true), backs.contains(&false)) {
        (true, false) => ("back", "front"),
        (false, true) => ("front", "back"),
        _ => return None,
    };
    Some(format!(
        "every clip to stand up with begins on its {here}. \
         fix: add one that begins on its {there}, named `rise_{there}`"
    ))
}

const SHELL: Color = Color::rgb(0.12, 0.94, 1.);
const CONE: Color = Color::rgb(1., 0.75, 0.12);
const OUT: Color = Color::rgb(1., 0.12, 0.1);

/// Half a circle for a cap or a whole one for a rim.
fn arc(out: &mut Overlay, at: Vec3, x: Vec3, y: Vec3, halves: u32, color: Color) {
    let mut previous = at + x;
    for i in 1..=halves * 8 {
        let (s, c) = real::sincosf(i as f32 * std::f32::consts::FRAC_PI_8);
        let next = at + x.by(c) + y.by(s);
        out.lines.push((previous, next, color));
        previous = next;
    }
}

fn capsule(out: &mut Overlay, a: Vec3, b: Vec3, radius: f32, color: Color) {
    let axis = if a == b { Vec3::UP } else { (b - a).normalized() };
    let x = axis.get_any_perpendicular().by(radius);
    let y = axis.cross(x);
    for v in [x, -x, y, -y] {
        out.lines.push((a + v, b + v, color));
    }
    for (at, tip) in [(a, -axis.by(radius)), (b, axis.by(radius))] {
        arc(out, at, x, y, 2, color);
        arc(out, at, x, tip, 1, color);
        arc(out, at, y, tip, 1, color);
    }
}

fn cone(out: &mut Overlay, at: Vec3, axis: Vec3, angle: f32, reach: f32, color: Color) {
    let (s, c) = real::sincosf(angle.to_radians());
    let center = at + axis.by(reach * c);
    let x = axis.get_any_perpendicular().by(reach * s);
    let y = axis.cross(x);
    arc(out, center, x, y, 2, color);
    for v in [x, -x, y, -y] {
        out.lines.push((at, center + v, color));
    }
}

pub(crate) fn overlay(world: &World, library: &Library, out: &mut Overlay) {
    overlay_with(world, library, out, |_, _| None);
}

/// Draw the fitted limbs, using live capsules for bodies that have taken over.
/// Supply the two cap centres in world space and the radius, or `None` to use the fit.
pub fn overlay_with(
    world: &World,
    library: &Library,
    out: &mut Overlay,
    live: impl Fn(Entity, &Transform) -> Option<(Vec3, Vec3, f32)>,
) {
    for (figure, animator) in world.all::<Animator>() {
        let Some(plan) = library.doll_plan(&animator.model, &animator.graph) else { continue };
        let Some(rig) = library.rig(&animator.model) else { continue };
        let doll = world.get::<Doll>(figure).filter(|d| !d.limbs.is_empty());
        if doll.is_some_and(|d| !d.intact(world, figure, plan)) {
            continue;
        }
        let preview = doll.is_none().then(|| (world.global(figure), library.limb_places(world, figure)));
        let place = |i: usize| {
            if let Some(doll) = doll {
                return world.get::<Transform>(*doll.limbs.get(i)?).copied();
            }
            let (whole, pose) = preview.as_ref()?;
            let shown = *whole * pose.as_ref()?.get(i)?.matrix();
            let scale = shown.basis.get_scale();
            let rotation = shown.basis.get_rotation_quaternion().normalized();
            Some(Transform { position: shown.origin, rotation, scale })
        };
        let mut worst = 0.;
        let mut label = None;
        for (i, limb) in plan.limbs.iter().enumerate() {
            let Some(here) = place(i) else { continue };
            let shape = doll.and_then(|d| live(*d.limbs.get(i)?, &here));
            let (a, b, radius) = shape
                .unwrap_or_else(|| (here.matrix() * limb.a, here.matrix() * limb.b, limb.radius * widest(here.scale)));
            let mut color = SHELL;
            if let Some(parent) = limb.parent.and_then(|up| place(usize::from(up))) {
                let [swing, low, high] = limb.excess(parent.rotation.inverse() * here.rotation);
                let over = swing.max(low).max(high);
                if over > 0. {
                    color = OUT;
                    if over > worst
                        && let Some(bone) = rig.skeleton.bones.get(limb.bone)
                    {
                        worst = over;
                        let kind = if swing == over { "swing" } else { "twist" };
                        label = Some((here.position, format!("{} {kind} +{over:.1}°", bone.name), OUT));
                    }
                }
                let reach = (a.distance_to(b) as f32 * 0.4).max(radius);
                let axis = (parent.rotation * limb.middle) * limb.axis;
                let ink = if over > 0. { OUT } else { CONE };
                cone(out, here.position, axis, limb.swing, reach, ink);
                out.lines.push((here.position, here.position + here.rotation * limb.axis.by(reach), color));
            }
            capsule(out, a, b, radius, color);
        }
        out.labels.extend(label);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DollPhase, Limb, mannequin, overlay_named, review_text};

    #[test]
    fn the_review_lists_the_fit_and_respects_the_graph() {
        let model = mannequin();
        let graph = Graph::parse("test.toml", "[doll.limits]\nhead = { swing = 33, twist = [-8, 17] }").unwrap();
        let text = review_text("figure.glb", model, &Default::default(), Some(&graph));
        let rig = Rig::of(model);
        let plan = DollPlan::of(model, &rig, graph.doll.as_ref().unwrap()).unwrap();
        let table = text.split_once("doll, ").unwrap().1;
        assert!(table.starts_with(&format!("{} limbs, limits from {} clips", plan.limbs.len(), rig.clips.len())));
        let rows: Vec<_> = table
            .lines()
            .skip(2)
            .take(plan.limbs.len())
            .map(|line| line.split_whitespace().collect::<Vec<_>>())
            .collect();
        assert_eq!(rows[0][1], "-");
        let head = rows.iter().find(|row| row[0] == "head").unwrap();
        assert_eq!(&head[4..], &["33.0", "-8.0..17.0"]);
        let mut mass = 0.;
        for (row, limb) in rows.iter().zip(&plan.limbs) {
            assert_eq!(row[0], rig.skeleton.bones[limb.bone].name);
            if let Some(up) = limb.parent {
                assert_eq!(row[1], rows[usize::from(up)][0]);
            }
            assert!(row[2].parse::<f32>().unwrap() > 0.);
            mass += row[3].parse::<f32>().unwrap();
        }
        assert!((mass - 70_f32).abs() < 0.15);
        assert!(crate::describe(model).contains("doll, "));
        let empty = Model::default();
        assert!(tell(&empty, &Rig::of(&empty), None).is_empty());
    }

    #[test]
    fn the_table_scales_the_whole_capsule_and_keeps_the_mass() {
        let model = mannequin();
        let rig = Rig::of(model);
        let graph = Graph::parse("test.toml", "[figure]\nscale = 2").unwrap();
        let measures = |graph| {
            tell(model, &rig, graph)
                .into_iter()
                .skip(2)
                .take_while(|line| line.split_whitespace().count() == 6)
                .map(|line| {
                    let mut row = line.split_whitespace().skip(2);
                    (row.next().unwrap().parse::<f32>().unwrap(), row.next().unwrap().parse::<f32>().unwrap())
                })
                .collect::<Vec<_>>()
        };
        let plain = measures(None);
        let tall = measures(Some(&graph));
        assert!(!plain.is_empty());
        assert_eq!(plain.len(), tall.len());
        for ((length, mass), (twice, kg)) in plain.into_iter().zip(tall) {
            assert!((twice - 2. * length).abs() < 0.002);
            assert_eq!(mass, kg);
        }
    }

    #[test]
    fn the_review_gives_the_fault_and_a_close_name_for_a_bad_limit() {
        let graph = Graph::parse("test.toml", "[doll.limits]\nhaed = { swing = 40 }").unwrap();
        let model = mannequin();
        let text = tell(model, &Rig::of(model), Some(&graph)).join("\n");
        assert!(text.contains("haed") && text.contains("head") && text.contains("fix"), "{text}");
    }

    #[test]
    fn a_figure_that_stands_up_from_one_side_only_is_told_which_clip_is_missing() {
        use agentengine_assets::{Interpolation, Path};
        let model = mannequin();
        let report = |signs: &[f64]| {
            let mut rig = Rig::of(model);
            let hip = DollPlan::of(model, &rig, &Default::default()).unwrap().limbs[0].bone;
            let rest = rig.skeleton.rest.places(&rig.skeleton);
            let turned = |bone: usize| unit(rest[bone].basis.get_rotation_quaternion());
            let above = rig.skeleton.bones[hip].parent.map_or(Quat::IDENTITY, turned);
            let whole = turned(hip);
            for (i, sign) in signs.iter().enumerate() {
                let lying = Quat::from_axis_angle(Vec3::RIGHT, sign * std::f64::consts::FRAC_PI_2);
                let q = unit(above.inverse() * lying * whole);
                let mut clip = crate::Clip::empty(&format!("rise{i}"), 0.5);
                clip.push(vec![0.], hip, Path::Rotation, Interpolation::Step, &[q.x, q.y, q.z, q.w], 4);
                rig.add_clip(clip);
            }
            tell(model, &rig, None).join("\n")
        };
        // Leaning back by a quarter turn, whichever way it looks.
        let back = f64::from(-Rig::of(model).skeleton.facing().unwrap().z.signum());
        assert!(report(&[back]).contains("named `rise_front`"), "{}", report(&[back]));
        assert!(report(&[-back, -back]).contains("named `rise_back`"));
        assert!(!report(&[back, -back]).contains("stand up"));
        assert!(!report(&[]).contains("stand up"));
        let upright = report(&[0.]);
        assert!(
            upright.contains("`rise0` begins with the trunk") && upright.contains("whose first pose lies"),
            "{upright}"
        );
        // One that lies is enough, and its side is what counts then.
        assert!(report(&[0., back]).contains("named `rise_front`"));
    }

    #[test]
    fn the_preview_and_the_fall_use_the_same_capsules_and_cones() {
        let mut library = Library::with_mannequin();
        let mut world = World::new();
        let figure = world.spawn("figure");
        world.with(figure, Animator::with_graph("mannequin", "move"));
        let draw =
            |world: &World, library: &Library| overlay_named(world, library, &Default::default(), "dolls").unwrap();
        assert!(draw(&world, &library).lines.is_empty());
        library.add_graph("move", "move.toml", "[states.rest]\nclip = 'idle'\n[doll]").unwrap();
        let mut plan = library.make_doll_plan("mannequin", "move", mannequin()).unwrap();
        plan.limbs.truncate(2);
        let child = &mut plan.limbs[1];
        let bone = library.rig("mannequin").unwrap().skeleton.bones[child.bone].name.clone();
        child.middle = Quat::IDENTITY;
        child.axis = Vec3::UP;
        child.swing = 30.;
        child.twist = [-5., 12.];
        library.add_doll_plan("mannequin", "move", plan);
        let preview = draw(&world, &library);
        assert!(!preview.lines.is_empty());
        let id = library.doll_plan("mannequin", "move").unwrap().id;
        let mut doll = Doll { phase: DollPhase::Falling, plan: id, ..Doll::default() };
        for part in 0..2 {
            let entity = world.spawn_unnamed();
            world.with(entity, Limb { of: figure, part }).with(entity, Transform::at(Vec3::RIGHT * 10.));
            doll.limbs.push(entity);
        }
        let child = doll.limbs[1];
        world.with(figure, doll);
        let flat = draw(&world, &library);
        assert_eq!(preview.lines.len(), flat.lines.len());
        assert!(flat.lines.iter().all(|(a, b, color)| a.x > 8. && b.x > 8. && *color != OUT));
        assert!(flat.lines.iter().any(|line| line.2 == CONE));
        for (axis, angle, label) in
            [(Vec3::RIGHT, 60., "swing +30.0°"), (Vec3::UP, -20., "twist +15.0°"), (Vec3::UP, 30., "twist +18.0°")]
        {
            world.insert(child, Transform::default().turned(axis, angle));
            let shown = draw(&world, &library);
            assert!(shown.lines.iter().any(|line| line.2 == OUT));
            assert_eq!(shown.labels[0].1, format!("{bone} {label}"));
        }
        world.get_mut::<Doll>(figure).unwrap().plan = 0;
        assert!(draw(&world, &library).lines.is_empty());
        world.get_mut::<Doll>(figure).unwrap().plan = id;
        world.despawn(child);
        assert!(draw(&world, &library).lines.is_empty());
    }
}
