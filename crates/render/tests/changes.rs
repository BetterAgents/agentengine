//! A renderer keeps its list of draws and changes it in place. After any row of changes it has to draw what one does that
//! makes the list anew for each picture.
use agentengine_core::{Basis, Color, Result, Transform3D, Vec3};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{
    library::{Glass, Standard, Unshaded, cuboid, sphere},
    *,
};

/// The same numbers in every run.
struct Dice(u64);
impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
        ((self.0 >> 33) % n as u64) as usize
    }
    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.below(1000) as f32 / 1000.
    }
    fn place(&mut self) -> Transform3D {
        let turn = Basis::from_axis_angle(Vec3::UP, f64::from(self.between(0., 6.)));
        let size = self.between(0.3, 0.9);
        let origin = Vec3::new(self.between(-4., 4.), self.between(-3., 3.), self.between(-12., -3.));
        Transform3D { basis: turn.scaled(Vec3::new(size, size, size)), origin }
    }
    fn copy(&mut self) -> Instance {
        let color = Color::rgb(self.between(0.2, 1.).into(), 0.6, 0.4);
        Instance { transform: self.place(), color, ..Default::default() }
    }
    fn of<T: Copy>(&mut self, all: &[T]) -> Option<T> {
        (!all.is_empty()).then(|| all[self.below(all.len())])
    }
}

struct Play {
    dice: Dice,
    scene: Scene,
    meshes: Vec<Mesh>,
    materials: Vec<Material>,
    groups: Vec<NodeId>,
    things: Vec<NodeId>,
    view: View,
}
impl Play {
    fn new(seed: u64) -> Result<Self> {
        let solid = |r, g, b| Standard { albedo: Color::rgb(r, g, b), ..Default::default() };
        let glass = |r, g, b| Glass { albedo: Color::from([r, g, b, 0.5]), ..Default::default() };
        let mut materials = vec![
            Material::new(solid(0.8, 0.3, 0.2)),
            Material::new(solid(0.3, 0.8, 0.2)),
            Material::new(glass(0.2, 0.3, 0.9)),
            Material::new(glass(0.9, 0.8, 0.1)),
            Material::new(Unshaded { albedo: Color::rgb(0.9, 0.1, 0.7) }),
        ];
        let mut two = materials[1].clone();
        two.next_pass = Some(std::sync::Arc::new(materials[2].clone()));
        materials.push(two);
        let mut view = View { layers: 3, ..View::default() };
        view.environment.sun = Some(Directional { layers: 1, ..Directional::default() });
        view.environment.shadows = Some(Shadows { distance: 30., ..Default::default() });
        let mut play = Self {
            dice: Dice(seed),
            scene: Scene::new(),
            meshes: vec![cuboid(Vec3::ONE)?, sphere(0.6, 8)?],
            materials,
            groups: Vec::new(),
            things: Vec::new(),
            view,
        };
        for _ in 0..3 {
            let group = play.scene.add(Node::default());
            play.groups.push(group);
        }
        for _ in 0..300 {
            play.add()?;
        }
        Ok(play)
    }
    fn add(&mut self) -> Result<()> {
        let dice = &mut self.dice;
        let mesh = self.meshes[dice.below(2)].clone();
        let mut node = match dice.below(8) {
            0 => {
                let light = Light { range: 5., energy: 2., ..Default::default() };
                let spot = Spot { shadow: false, angle: 40., attenuation: 1. };
                let light = Light { spot: (dice.below(2) == 0).then_some(spot), ..light };
                Node::from(light)
            }
            1 => Node::from(MultiMesh::new(mesh, (0..dice.below(5)).map(|_| dice.copy()).collect())),
            2 => {
                let parts = (0..1 + dice.below(3)).map(|_| Part { mesh: mesh.clone(), instance: dice.copy() });
                Node::from(Assembly::new(parts.collect())?)
            }
            _ => Node::from(mesh),
        };
        node.transform = dice.place();
        if !matches!(node.content, Content::Light(_)) {
            node.material_override = Some(self.materials[dice.below(self.materials.len())].clone());
        }
        if dice.below(6) == 0 {
            let (begin, end) = (f64::from(dice.between(0., 6.)), f64::from(dice.between(6., 14.)));
            let margin = f64::from(dice.between(0., 2.));
            node.range = Some(Visibility { begin, end, begin_margin: margin, end_margin: margin });
        }
        let id = match dice.below(3) {
            0 => self.scene.add(node),
            _ => self.scene.child(self.groups[dice.below(3)], node)?,
        };
        self.things.push(id);
        Ok(())
    }
    /// One change, of all that a game can do with a scene.
    fn change(&mut self) -> Result<()> {
        let what = self.dice.below(17);
        let Some(one) = self.dice.of(&self.things) else { return self.add() };
        let dice = &mut self.dice;
        match what {
            0 | 1 => self.add()?,
            2 | 3 => {
                self.scene.remove(one);
                self.things.retain(|id| *id != one);
            }
            4 => self.scene[one].visible ^= true,
            5 => self.scene[one].layers = [1, 2, 3][dice.below(3)],
            6 => self.scene[one].shadow = [Shadow::On, Shadow::Off, Shadow::Only][dice.below(3)],
            7 => self.scene[one].priority = dice.below(3) as i32,
            8 => self.scene.reparent(one, [None, Some(self.groups[0]), Some(self.groups[1])][dice.below(3)])?,
            9 => {
                let group = self.groups[dice.below(3)];
                let axis = [Vec3::RIGHT, Vec3::UP, Vec3::BACK][dice.below(3)];
                self.scene[group].transform.origin = axis * f64::from(dice.between(-1., 1.));
            }
            10 => {
                let color = Color::rgb(dice.between(0., 1.).into(), 0.5, 0.5);
                self.materials[dice.below(2)].set(Standard { albedo: color, ..Default::default() })?;
            }
            11 => self.view.camera = Transform3D { origin: dice.place().origin * 0.1, ..Default::default() }.into(),
            12 | 13 => match &mut self.scene[one].content {
                Content::MultiMesh(m) if dice.below(2) == 0 => m.instances.push(dice.copy()),
                Content::MultiMesh(m) => m.instances.iter_mut().take(2).for_each(|one| *one = dice.copy()),
                Content::Assembly(a) => a.set(0, None)?,
                Content::Light(light) => light.range = f64::from(dice.between(1., 9.)),
                _ => self.scene[one].sorting_offset = f64::from(dice.between(-3., 3.)),
            },
            14 => {
                let layers = [1, 2, 3][dice.below(3)];
                self.view.environment.sun = Some(Directional { layers, ..Directional::default() });
            }
            _ => {
                // Some far from each other in the list, so that it is not written in one piece.
                self.scene[one].transform = dice.place();
                for _ in 0..3 {
                    let other = self.things[dice.below(self.things.len())];
                    self.scene[other].transform = dice.place();
                }
            }
        }
        Ok(())
    }
}

#[test]
fn a_list_that_was_changed_draws_what_a_new_one_does() -> Result<()> {
    /// Only the second renderer sees it, somewhere behind the camera. It is there in every other picture.
    const MARK: u32 = 1 << 8;
    let gpu = Gpu::headless()?;
    let quality = Quality { size: [96, 96], shadow_size: 128, samples: 1, ..Default::default() };
    let renderer = || Renderer::new(&gpu, "no folder: the engine has its own shaders", quality);
    let mut graph = Graph::new(&gpu, 0)?;
    let (mut kept, mut made, mut pictures) = (0, 0, Vec::new());
    for seed in 0..8 {
        let mut play = Play::new(seed)?;
        let (mut r, mut always) = (renderer()?, renderer()?);
        let mut mark = None;
        for step in 0..40 {
            // Often only little changes, so that the list is kept.
            for _ in 0..[0, 1, 1, 2, 6][play.dice.below(5)] {
                play.change()?;
            }
            mark = match mark {
                Some(mark) => (play.scene.remove(mark), None).1,
                None => {
                    let mut node = Node::from(play.meshes[0].clone());
                    (node.layers, node.shadow, node.transform.origin.z) = (MARK, Shadow::Off, 500.);
                    Some(play.scene.add(node))
                }
            };
            let lists = [r.rebuilds(), always.rebuilds()];
            r.draw(&gpu, &mut graph, &play.scene, &play.view)?.0.wait(&gpu)?;
            let picture = r.read_back(&gpu)?;
            let view = View { layers: play.view.layers | MARK, ..play.view.clone() };
            always.draw(&gpu, &mut graph, &play.scene, &view)?.0.wait(&gpu)?;
            assert_eq!(always.rebuilds(), lists[1] + 1);
            let new = always.read_back(&gpu)?;
            // Now and then a pixel is one step off, which nobody sees.
            let far = picture.iter().zip(&new).filter(|(a, b)| a.abs_diff(**b) > 1).count();
            assert_eq!(far, 0, "seed {seed}, step {step}: another picture");
            *(if r.rebuilds() == lists[0] { &mut kept } else { &mut made }) += 1;
            pictures.push(picture);
        }
    }
    pictures.dedup();
    let seen = pictures.len();
    println!("{kept} lists kept, {made} made, {seen} pictures");
    assert!(kept > 50 && made > 50 && seen > 100, "too little happens: {kept} kept, {made} made, {seen} pictures");
    Ok(())
}

#[test]
fn things_far_apart_in_the_list_move_at_once() -> Result<()> {
    let gpu = Gpu::headless()?;
    let quality = Quality { size: [96, 96], shadow_size: 128, samples: 1, ..Default::default() };
    let mut r = Renderer::new(&gpu, "no folder: the engine has its own shaders", quality)?;
    let mut graph = Graph::new(&gpu, 0)?;
    let (mut scene, view, mesh) = (Scene::new(), View::default(), cuboid(Vec3::ONE)?);
    // Behind the camera, and more between two of them than `World::upload` writes along.
    let red = Material::new(Unshaded { albedo: Color::rgb(0.9, 0.1, 0.1) });
    let node = || {
        let mut node = Node::from(mesh.clone());
        node.transform.origin.z = 50.;
        node.material_override = Some(red.clone());
        node
    };
    let things: Vec<_> = (0..2000).map(|_| scene.add(node())).collect();
    let mut picture = |scene: &Scene| -> Result<(Vec<u8>, u64)> {
        r.draw(&gpu, &mut graph, scene, &view)?.0.wait(&gpu)?;
        Ok((r.read_back(&gpu)?, r.rebuilds()))
    };
    let (nothing, lists) = picture(&scene)?;
    let mut last = nothing;
    for (thing, x) in [(0, -2.), (999, 0.), (1999, 2.)] {
        scene[things[thing]].transform.origin = Vec3::new(x, 0., -6.);
    }
    let (moved, same) = picture(&scene)?;
    assert_eq!(same, lists, "the list was kept");
    scene.add(node());
    let (new, more) = picture(&scene)?;
    assert_eq!(more, lists + 1);
    assert!(moved != last, "nothing is seen");
    assert!(moved == new, "another picture than with a new list");
    // One alone does not take the others along.
    for thing in [0, 999, 1999] {
        last = picture(&scene)?.0;
        scene[things[thing]].transform.origin.z = 50.;
        assert!(picture(&scene)?.0 != last, "{thing} is still there");
    }
    Ok(())
}
