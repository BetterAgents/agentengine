//! Only geometry that the camera really draws can hide something else.
use super::{Aabb, Entity, Form, Key, Kind, Library, NodeId, Stage, World, render, scenery};

pub(super) fn interior(key: &Key, mesh: &render::Mesh, library: &Library) -> Option<Aabb> {
    key.cell.as_ref()?;
    if key.unseen
        || key.apart != 0
        || key.skin.finish.transparent()
        || key.skin.rich.is_some()
        || key.skin.band.is_some()
        || key.skin.bank.is_some()
        || key.skin.has_holes()
        || key.skin.moves()
    {
        return None;
    }
    match &key.form {
        Form::Unit(Kind::Box, _) | Form::Exact(Kind::Box, _) => Some(mesh.bounds()),
        Form::Whole(file, index, 0) | Form::Piece(file, index, 0) => {
            // A surface may be absent, hidden or faded independently of its
            // neighbours. Use only shells drawn as a single surface.
            let model = library.model(file)?;
            if model.meshes.get(*index as usize)?.surfaces.len() != 1 {
                return None;
            }
            model.blockers.get(index).copied()
        }
        _ => None,
    }
}

impl Stage {
    /// A marked collider can carry its mesh on a child. Look up just the
    /// marked subtree, without walking the other copies in a mesh group.
    pub(crate) fn light_panel(&self, world: &World, root: Entity) -> Option<NodeId> {
        if !self.scene.has_cells() {
            return None;
        }
        let mut children = Vec::new();
        let mut next = Some(root);
        while let Some(entity) = next {
            if let Some(node) = self.figures.get(&entity).and_then(|one| one.node) {
                return Some(node);
            }
            if crate::made::has_mesh(world, entity)
                && let Some(Some(seen)) = self.seen.get(entity.index())
                && seen.entity == entity
                && let Some(node) = seen.parts.iter().find_map(|part| self.groups.get(part.group)?.node)
            {
                return Some(node);
            }
            children.extend(
                world
                    .children(entity)
                    .iter()
                    .rev()
                    .copied()
                    .filter(|&child| !world.has::<crate::Hidden>(child) && !world.has::<crate::BlocksLight>(child)),
            );
            next = children.pop();
        }
        None
    }

    pub(super) fn blockers(&self, world: &World) -> render::Blockers {
        let mut result = render::Blockers::default();
        for group in &self.groups {
            let (Some(id), Some(bounds)) = (group.node, group.blocker) else { continue };
            if group.unseen || group.glass {
                continue;
            }
            let inset = matches!(group.key.form, Form::Piece(..) | Form::Whole(..));
            let size = bounds.size.to_array().map(f64::from);
            let center = bounds.get_center();
            for (&owner, instance) in group.owners.iter().zip(&group.next) {
                // Opaque instances store blue emission in the alpha channel.
                // Check opacity on the source material below.
                let transform = instance.transform;
                let [x, y, z] = (transform.basis.get_scale().abs() * bounds.size).to_array();
                if (x * y).max(y * z).max(z * x) < 2. {
                    continue;
                }
                let entity = self.items[owner].entity;
                let Some(seen) = &self.seen[entity.index()] else { continue };
                if seen.fades
                    || seen.sway.is_some()
                    || seen.look.is_some()
                    || seen.weather.is_some()
                    || seen.material.as_ref().is_some_and(|m| m.cut != 0. || m.color.a != 1. || m.finish.transparent())
                    || if inset { !seen.stationary } else { scenery::is_mover(world, entity) }
                {
                    continue;
                }
                let mut pose = render::Pose::from(transform);
                pose.origin = pose.apply(center.to_array().map(f64::from));
                result.boxes.entry(id).or_default().push(render::BlockerBox { pose, size, inset });
            }
        }
        result.ground.extend(self.scenery.opaque_ground(&self.scene));
        result
    }
}
