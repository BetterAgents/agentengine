//! Skins of small models made here. Copies of a vertex name its joints in different orders, as files do at a seam.
use super::*;
use agentengine_core::Quat;

/// A corner with the joints of its skin and their weights, at most twelve.
type Corner = (Vec3, Vec<(u8, f32)>);

/// Triangles that hang on bones 0 to `count`, of which the first is the parent of the others. Each mesh has a skin
/// of its own that lists its bones in the order given.
pub(crate) fn model(count: usize, meshes: &[(&[usize], Vec<Corner>)]) -> Result<Model> {
    let list = |parts: Vec<String>| parts.join(",");
    let mut data: Vec<u8> = Vec::new();
    let (mut nodes, mut skins, mut own, mut accessors) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    nodes.push(format!(r#"{{"children":{:?}}}"#, (1..count).collect::<Vec<_>>()));
    nodes.resize(count, "{}".into());
    for (i, (bones, corners)) in meshes.iter().enumerate() {
        nodes.push(format!(r#"{{"mesh":{i},"skin":{i}}}"#));
        skins.push(format!(r#"{{"joints":{bones:?}}}"#));
        let (start, first) = (data.len(), accessors.len());
        let mut accessor = |kind: &str, component: u32, at: usize| {
            accessors.push(format!(
                r#"{{"bufferView":0,"componentType":{component},"type":"{kind}","byteOffset":{},"count":{}}}"#,
                start + at,
                corners.len()
            ));
        };
        accessor("VEC3", 5126, 0);
        let mut fields = format!(r#""POSITION":{first}"#);
        for set in 0..3 {
            accessor("VEC4", 5121, 12 + 20 * set);
            accessor("VEC4", 5126, 16 + 20 * set);
            let at = first + 1 + 2 * set;
            fields += &format!(r#","JOINTS_{set}":{at},"WEIGHTS_{set}":{}"#, at + 1);
        }
        own.push(format!(r#"{{"primitives":[{{"attributes":{{{fields}}}}}]}}"#));
        for (point, parts) in corners {
            data.extend(point.to_array().into_iter().flat_map(f32::to_le_bytes));
            for set in 0..3 {
                let part = |i: usize| parts.get(4 * set + i).copied().unwrap_or_default();
                data.extend((0..4).map(|i| part(i).0));
                data.extend((0..4).flat_map(|i| part(i).1.to_le_bytes()));
            }
        }
    }
    let bytes = data.len();
    let text = format!(
        r#"{{"asset":{{"version":"2.0"}},"nodes":[{}],"skins":[{}],"meshes":[{}],"accessors":[{}],
        "buffers":[{{"uri":"points.bin","byteLength":{bytes}}}],
        "bufferViews":[{{"buffer":0,"byteLength":{bytes},"byteStride":72}}]}}"#,
        list(nodes),
        list(skins),
        list(own),
        list(accessors)
    );
    Ok(agentengine_assets::read_gltf("points.gltf", text.as_bytes(), |_| Some(data.clone()))?.model)
}

/// Two triangles that share the edge from the origin upwards, each with its own row of joints.
fn split(rows: [&[(u8, f32)]; 2]) -> Vec<Corner> {
    let triangle = |(row, side): (&[(u8, f32)], Vec3)| [Vec3::UP, Vec3::ZERO, side].map(|p| (p, row.to_vec()));
    rows.into_iter().zip([Vec3::LEFT, Vec3::RIGHT]).flat_map(triangle).collect()
}

/// Four joints of nearly equal weight at two points a millimetre apart. `exact` ties them in another order.
/// Otherwise the first is stronger, by so little at one point that rounding hides it.
pub(crate) fn pivot_corners(exact: bool) -> Vec<Corner> {
    [Vec3::UP, Vec3::ZERO, Vec3::new(0.001, 1., 0.)]
        .map(|p| {
            let delta = if p.x == 0. { 1. / 1_048_576. } else { 1. / 32768. };
            let mut row = if !exact {
                vec![(1, 0.25), (2, 0.25), (3, 0.25 - delta), (0, 0.25 + delta)]
            } else if p.x == 0. {
                vec![(0, 0.25), (3, 0.25), (1, 0.25), (2, 0.25)]
            } else {
                vec![(1, 0.25), (3, 0.25), (0, 0.25), (2, 0.25)]
            };
            // Only one corner needs a fifth joint, so that both layouts see the same edge.
            if p == Vec3::ZERO {
                row.push((4, 0.01));
            }
            (p, row)
        })
        .into()
}

fn posed(suit: &Skin, model: &Model, place: impl Fn(u32) -> Transform3D) -> Result<Mesh> {
    let figure = suit.figure();
    figure.pose(&model.joints().iter().map(|joint| place(joint.node)).collect::<Vec<_>>(), &[])?;
    Ok(figure.mesh())
}

/// The widest gap that a pose opens between corners that lie together at rest.
fn gap(suit: &Skin, model: &Model, place: impl Fn(u32) -> Transform3D) -> Result<f64> {
    let mesh = posed(suit, model, place)?;
    let points = |mesh: &Mesh| (0..mesh.surfaces().len()).flat_map(|s| mesh.points(s).to_vec()).collect::<Vec<_>>();
    let (still, moved) = (points(suit.mesh()), points(&mesh));
    let mut widest = 0_f64;
    let mut pairs = 0;
    for a in 0..still.len() {
        for b in (0..a).filter(|b| still[a] == still[*b]) {
            widest = widest.max((moved[a] - moved[b]).length());
            pairs += 1;
        }
    }
    assert!(pairs > 0);
    Ok(widest)
}

fn moved(node: u32) -> impl Fn(u32) -> Transform3D {
    move |n| Transform3D { origin: if n == node { Vec3::RIGHT } else { Vec3::ZERO }, ..Transform3D::IDENTITY }
}

/// Two bones turned far apart, where the side of a dual blend depends on the joint that decides it.
pub(crate) fn turned(node: u32) -> Transform3D {
    let degrees: f64 = [0., 120., -120.].get(node as usize).copied().unwrap_or(0.);
    Transform3D { basis: Quat::from_axis_angle(Vec3::RIGHT, degrees.to_radians()).into(), origin: Vec3::ZERO }
}

const ALL: [Skinning; 3] = [Skinning::Linear, Skinning::Dual, Skinning::Mixed];

#[test]
fn skin_uses_eight_weights_only_when_asked() -> Result<()> {
    let weights = [40., 40., 40., 40., 25., 25., 25., 20.].map(|w| w / 255.);
    let row: Vec<_> = (0..8).zip(weights).collect();
    let model = model(8, &[(&[0, 1, 2, 3, 4, 5, 6, 7], split([&row; 2]))])?;
    assert!(skin(&model, &[])?.surfaces()[0].more.is_empty());
    assert!(skin_with(&model, &[], Skinning::Linear, 6).is_err());
    let suit = skin_with(&model, &[], Skinning::Mixed, 8)?;
    let own = &suit.surfaces()[0];
    assert_eq!((own.joints[0], own.more[0].0), ([0, 1, 2, 3], [4, 5, 6, 7]));
    // The bones branch.
    assert_eq!(own.dual, [0; 6]);
    let mesh = posed(&suit, &model, moved(7))?;
    assert!(
        mesh.points(0).iter().zip(suit.mesh().points(0).iter()).all(|(a, b)| ((*a - *b).x - 20. / 255.).abs() < 1e-4)
    );
    Ok(())
}

#[test]
fn skin_keeps_a_stronger_fourth_joint_even_one_unit_above_the_fifth() -> Result<()> {
    let weights = [20000., 16000., 12000., 8768., 8767.].map(|w| w / 65535.);
    let row: Vec<_> = [0, 1, 2, 4, 3].into_iter().zip(weights).collect();
    let made = |row: &[(u8, f32)]| model(5, &[(&[0, 1, 2, 3, 4], split([row; 2]))]);
    let (five, four) = (made(&row)?, made(&row[..4])?);
    assert_eq!(five.influence_data(), four.influence_data());
    for method in ALL {
        assert_eq!(skin_with(&five, &[], method, 4)?.surfaces()[0].joints, [[0, 1, 2, 4]; 6]);
    }
    Ok(())
}

#[test]
fn skin_drops_the_same_bone_of_a_tie_on_both_sides_of_a_seam() -> Result<()> {
    let four = [110., 80., 45., 10., 10.].map(|w| w / 255.);
    let eight = [31., 31., 31., 31., 31., 31., 31., 19., 19.].map(|w| w / 236.);
    let order = |ids: [u8; 9], weights: &[f32]| ids.into_iter().zip(weights.iter().copied()).collect::<Vec<_>>();
    let (a, b) = ([0, 1, 2, 3, 4, 5, 6, 7, 8], [0, 1, 2, 4, 3, 5, 6, 8, 7]);
    // Bones by the numbers of the second skin.
    let swapped = [0, 1, 2, 4, 3, 5, 6, 8, 7];
    for (limit, weights, last) in [(4, &four[..], 3), (8, &eight[..], 7)] {
        let one = model(9, &[(&a.map(usize::from), split([&order(a, weights), &order(b, weights)]))])?;
        // The same again, but the other half is another mesh whose skin numbers the bones in its own way.
        let halves = split([&order(a, weights), &order(a, weights)]);
        let two = [(&a.map(usize::from)[..], halves[..3].to_vec()), (&swapped[..], halves[3..].to_vec())];
        let two = model(9, &two)?;
        for model in [one, two] {
            for method in ALL {
                let suit = skin_with(&model, &[], method, limit)?;
                let distance = gap(&suit, &model, moved(last))?;
                // A linear skin of four joints keeps the first in the file, as it always has.
                let open = method == Skinning::Linear && limit == 4;
                assert_eq!(distance > 0.03, open, "{method:?} with {limit}: {distance} m");
                assert!(open || distance == 0., "{method:?} with {limit}: {distance} m");
            }
            let plain = skin(&model, &[])?;
            let dual = skin_with(&model, &[], Skinning::Dual, 4)?;
            assert_eq!(plain.surfaces()[0].weights, dual.surfaces()[0].weights);
        }
    }
    Ok(())
}

#[test]
fn skin_bounds_follow_the_joints_that_a_tie_keeps() -> Result<()> {
    let row: Vec<_> = [8, 7, 6, 5, 4, 3, 2, 1, 0].map(|j| (j, 1. / 9.)).into();
    let model = model(9, &[(&[0, 1, 2, 3, 4, 5, 6, 7, 8], split([&row; 2]))])?;
    let far = |n: u32| Transform3D { origin: Vec3::RIGHT * if n < 4 { 8. } else { 0. }, ..Transform3D::IDENTITY };
    for (method, joints, left) in [(Skinning::Linear, [8, 7, 6, 5], -1.), (Skinning::Dual, [0, 1, 2, 3], 7.)] {
        let suit = skin_with(&model, &[], method, 4)?;
        assert_eq!(suit.surfaces()[0].joints, [joints; 6]);
        let figure = suit.figure();
        figure.pose(&model.joints().iter().map(|joint| far(joint.node)).collect::<Vec<_>>(), &[])?;
        assert_eq!(figure.bounds().position.x, left);
    }
    Ok(())
}

#[test]
fn skin_copies_with_equal_or_nearly_equal_weights_stay_together() -> Result<()> {
    let tiny = 1. / 1_048_576.;
    let quarter: Vec<_> = [1, 3, 0, 2].map(|j| (j, 0.25)).into();
    let rounded = [(1, 0.25 + tiny), (3, 0.25), (0, 0.25), (2, 0.25 - tiny)];
    let reversed: Vec<_> = [2, 0, 3, 1].map(|j| (j, 0.25)).into();
    let third = |order: [u8; 3]| order.map(|j| (j, 1. / 3.));
    let half = |order: [u8; 2]| order.map(|j| (j, 0.5));
    let (a, b) = (
        [(0, 0.25), (1, 0.25), (2, 0.2), (3, 0.150001), (4, 0.149999)],
        [(0, 0.25), (1, 0.25), (2, 0.2), (4, 0.150001), (3, 0.149999)],
    );
    let cases: [([&[(u8, f32)]; 2], u8); 5] = [
        ([&quarter, &rounded], 4),
        ([&quarter, &reversed], 4),
        ([&third([0, 1, 2]), &third([1, 0, 2])], 4),
        ([&half([0, 1]), &half([1, 0])], 4),
        ([&a, &b], 8),
    ];
    for (rows, limit) in cases {
        let model = model(5, &[(&[0, 1, 2, 3, 4], split(rows))])?;
        for method in [Skinning::Dual, Skinning::Mixed] {
            let suit = skin_with(&model, &[], method, limit)?;
            let own = &suit.surfaces()[0];
            for place in [&turned as &dyn Fn(u32) -> Transform3D, &moved(4)] {
                let distance = gap(&suit, &model, place)?;
                assert_eq!(distance, 0., "{method:?} {rows:?}: {distance} m");
            }
            let at =
                |k: usize| suit.mesh().surfaces()[0].positions.iter().enumerate().filter(|p| *p.1 == Vec3::UP).nth(k);
            let [a, b] = [0, 1].map(|k| at(k).unwrap().0);
            assert_eq!((own.joints[a], own.share(a)), (own.joints[b], own.share(b)));
        }
    }
    // Left in the order of the file, the first of these cases tears.
    let model = model(5, &[(&[0, 1, 2, 3, 4], split([&third([0, 1, 2]), &third([1, 0, 2])]))])?;
    let plain = skin(&model, &[])?;
    let torn = Skin::blended(plain.mesh().clone(), plain.surfaces().to_vec(), plain.joints(), Blend::Dual)?;
    assert!(gap(&torn, &model, turned)? > 1.);
    Ok(())
}

#[test]
fn skin_keeps_a_three_way_tie_closed_across_materials() -> Result<()> {
    let mut model =
        model(3, &[(&[0, 1, 2], split([&[0, 1, 2].map(|j| (j, 1. / 3.)), &[1, 0, 2].map(|j| (j, 1. / 3.))]))])?;
    // One surface for each triangle, with a material of its own.
    let plain = agentengine_assets::Material {
        name: String::new(),
        shader: None,
        color: Color::WHITE,
        metallic: 0.,
        roughness: 1.,
        glow: 0.,
        lens: None,
        image: None,
        normal_map: None,
    };
    model.materials = vec![plain; 2];
    let whole = model.meshes[0].surfaces[0].clone();
    let half = |i: u32| agentengine_assets::Surface {
        material: Some(i),
        first_vertex: whole.first_vertex + 3 * i,
        vertices: 3,
        first_index: whole.first_index,
        indices: 3,
        ..whole.clone()
    };
    model.meshes[0].surfaces = vec![half(0), half(1)];
    let materials = materials(&model, |_| Ok(Texture::WHITE))?;
    let suit = skin_with(&model, &materials, Skinning::Dual, 4)?;
    assert_eq!(suit.surfaces().len(), 2);
    assert!(suit.surfaces().iter().all(|own| own.dual.is_empty() && own.pivot(0) == 0));
    assert_eq!(gap(&suit, &model, turned)?, 0.);
    Ok(())
}

#[test]
fn skin_branches_stay_linear_and_their_neighbours_fade_over_three_rounds() -> Result<()> {
    // The last two are children of the first.
    let model = model(3, &[(&[0, 1, 2], split([&[(0, 1.)]; 2]))])?;
    let joints = model.joints();
    let surface = Surface {
        positions: vec![Vec3::ZERO, Vec3::UP, Vec3::RIGHT],
        indices: vec![0, 1, 2, 2, 1, 0],
        ..Surface::default()
    };
    let own = Bends {
        joints: vec![[0, 1, 0, 0], [1, 2, 0, 0], [0, 2, 0, 0]],
        weights: vec![[0.5, 0.5, 0., 0.]; 3],
        ..Bends::default()
    };
    // Each round leaves the middle at zero and multiplies both ends by 2/3.
    let mut bends = [own.clone()];
    mix(&model, &joints, std::slice::from_ref(&surface), &mut bends);
    assert_eq!(bends[0].dual, [76, 0, 76]);
    // Another surface shares the first vertex, with neighbours of its own. Both copies get the same share.
    let other = Surface {
        positions: vec![Vec3::new(-0., 0., 0.), Vec3::DOWN, Vec3::LEFT],
        indices: vec![0, 1, 2],
        ..Surface::default()
    };
    let mut bends = [own.clone(), Bends { joints: vec![[0, 1, 0, 0]; 3], ..own }];
    mix(&model, &joints, &[surface, other], &mut bends);
    assert!((1..255).contains(&bends[0].dual[0]));
    assert_eq!(bends[0].dual[0], bends[1].dual[0]);
    assert_eq!(bends[0].dual[1], 0);
    Ok(())
}

#[test]
fn skin_spread_moves_a_vertex_by_joints_that_the_model_does_not_have() -> Result<()> {
    let row = [(1, 0.75), (0, 0.25)];
    let mut model = model(2, &[(&[0, 1], split([&row; 2]))])?;
    // The same mesh once more, stiff on a node of its own.
    let node = agentengine_assets::Node { mesh: Some(0), ..model.nodes[0].clone() };
    model.nodes.push(node);
    let count = model.joints().len();
    // Half of what the second bone holds goes to an extra joint at the top corner alone.
    let spread = |at: Vec3, joints: &mut [u16; 8], weights: &mut [f32; 8]| {
        assert_eq!((joints[..2].to_vec(), weights[4..].to_vec()), (vec![1, 0], vec![0.; 4]));
        if at == Vec3::UP {
            (joints[4], weights[4], weights[0]) = (count as u16, weights[0] / 2., weights[0] / 2.);
        }
    };
    let suit = skin_spread(&model, &[], count + 1, &spread)?;
    assert_eq!(suit.joints(), count + 1);
    let figure = suit.figure();
    let mut pose = vec![Transform3D::IDENTITY; count + 1];
    pose[count].origin = Vec3::RIGHT * 8.;
    figure.pose(&pose, &[])?;
    let (still, mesh) = (skin(&model, &[])?, figure.mesh());
    let far: Vec<f32> = still.mesh().points(0).iter().zip(mesh.points(0).iter()).map(|(a, b)| b.x - a.x).collect();
    let tops = still.mesh().points(0).iter().map(|p| *p == Vec3::UP).collect::<Vec<_>>();
    assert_eq!(tops.iter().filter(|top| **top).count(), 4);
    for (i, (far, top)) in far.iter().zip(&tops).enumerate() {
        // The stiff copy comes behind the six corners of the skinned one.
        let want = if *top && i < 6 { 3. } else { 0. };
        assert!((far - want).abs() < 1e-3, "{i}: {far} m");
    }
    // A joint past the end is a fault and no picture.
    assert!(skin_spread(&model, &[], count, &spread).is_err());
    // What nobody passes on is drawn as without the extra joints.
    let same = skin_spread(&model, &[], count, &|_, _, _| {})?;
    let turn: Vec<_> = model.joints().iter().map(|joint| turned(joint.node)).collect();
    let [a, b] = [&still, &same].map(|suit| suit.figure());
    a.pose(&turn, &[])?;
    b.pose(&turn, &[])?;
    assert_eq!(a.mesh().points(0), b.mesh().points(0));
    Ok(())
}
