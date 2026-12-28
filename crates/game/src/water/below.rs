//! A finite layer below a sheet. The extra triangle only reaches the fragment
//! shader when an eye is inside. Every view supplies its own camera.
use super::{Look, WaterOptics, WaterView};
use agentengine_core::{Aabb, Color, Transform3D, Vec2, Vec3, Vec4};
use agentengine_render::{Material, Mesh, Node, NodeId, Scene, Shadow, Surface, params};

params! {
    struct Volume("submerged") {
        waves: [Vec4; 5] = [Vec4::ZERO; 5],
        heights: [Vec4; 2] = [Vec4::ZERO; 2],
        color: Color = Color::WHITE,
        shallow: Color = Color::WHITE,
        extent: Vec2 = Vec2::ONE,
        clear: f32 = 1.,
        round: bool = false,
        half_distance: Vec3 = Vec3::ONE,
        depth: f32 = 1.,
        scatter: Color = Color::ZERO,
        transmission: bool = false,
        cell: f32 = 0.25,
    }
}

impl Volume {
    fn new(m: &Look, optics: &WaterOptics) -> Self {
        Self {
            waves: m.waves,
            heights: m.heights,
            color: m.color,
            shallow: m.shallow,
            extent: m.extent,
            clear: m.clear,
            round: m.round,
            half_distance: optics.half_distance.unwrap_or_else(|| Vec3::splat(m.clear)),
            depth: optics.depth,
            scatter: optics.scatter.map_or(Color::ZERO, |c| c.with_alpha(1.)),
            transmission: optics.view == WaterView::Transmission,
            cell: m.cell,
        }
    }

    fn bounds(&self, crest: f32) -> Aabb {
        let half = self.extent;
        Aabb::new(
            Vec3::new(-half.x, -self.depth, -half.y),
            Vec3::new(half.x * 2., self.depth + crest.max(0.02), half.y * 2.),
        )
    }
}

pub(super) struct Below {
    pub node: NodeId,
    material: Material,
}

impl Below {
    pub fn add(scene: &mut Scene, place: Transform3D, water: &Look, optics: WaterOptics) -> Self {
        let volume = Volume::new(water, &optics);
        let bounds = volume.bounds(water.crest);
        let material = Material::new(volume);
        let triangle = Mesh::single(Surface {
            positions: vec![Vec3::new(-1., -1., 0.), Vec3::new(3., -1., 0.), Vec3::new(-1., 3., 0.)],
            indices: vec![0, 1, 2],
            ..Surface::default()
        })
        .expect("a screen triangle is a mesh");
        let node = scene.add(Node {
            priority: -901,
            shadow: Shadow::Off,
            bounds: Some(bounds),
            transform: place,
            ..Node::from(triangle).material(material.clone())
        });
        Self { node, material }
    }

    pub fn update(&self, scene: &mut Scene, water: &Look, optics: WaterOptics) {
        let volume = Volume::new(water, &optics);
        scene[self.node].bounds = Some(volume.bounds(water.crest));
        let _ = self.material.set(volume);
    }
}
