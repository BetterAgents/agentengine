//! Ground queries on the geometry of the current level without a picture.
use super::*;

#[test]
fn footing_finds_a_small_gap_within_a_single_mesh_and_keeps_misses_separate() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let mut points = Vec::new();
    // One triangle touches, a second hovers, the third is buried, the last is outside the ground.
    for (x, y) in [(-1., 0.), (0., 0.015), (1., -0.08), (3., 0.2)] {
        points.extend([[x - 0.1, y, 0.1], [x + 0.1, y, 0.1], [x, y + 0.015, -0.1]]);
    }
    write(path, "pieces.glb", glb(&points, &[], &(0..12).collect::<Vec<_>>()));
    write(
        path,
        "scenes/main.toml",
        r#"
[entities.base]
at = [1, 3, 0]
mesh.plane.size = [4, 5]
[entities.stones]
at = [1, 3, 0]
transform.scale = [1, 2, 1]
mesh.model.file = "pieces.glb"
[entities.roof]
at = [1,3.6,0]
mesh.box.size = [10,0.1,10]
"#,
    );
    let mut h = host(path);
    let args = json!({"pieces":["stone*"],"ground":["base"]});
    let state = h.session.hash();
    let result = h.other("footing", &args).unwrap().unwrap();
    assert_eq!(result["components"], 4, "{result}");
    assert_eq!(result["vertices"], 12);
    for key in ["crossing", "above", "below", "unknown"] {
        assert_eq!(result[key], 1, "{result}");
    }
    assert_eq!(result["rays_without_ground"], 3);
    assert_eq!(result["worst"][0]["entity"], "stones");
    assert!((result["largest_gap_m"].as_f64().unwrap() - 0.03).abs() < 1e-5);
    assert_eq!(h.footing(&args).unwrap(), result);
    assert_eq!(h.session.hash(), state);
    let relaxed = h.footing(&json!({"pieces":["stones"],"ground":["base"],"tolerance":0.04})).unwrap();
    assert_eq!(relaxed["crossing"], 2);
    assert!(relaxed["largest_gap_m"].is_null());
}

#[test]
fn footing_rejects_missing_or_overlapping_selections_and_bad_ranges() {
    let (_dir, h) = game(
        r#"
[entities.base]
mesh.plane.size=[4,4]
[entities.box]
mesh.box.size=[1,1,1]
[entities.grass]
mesh.plane.size=[1,1]
sway={}
"#,
    );
    let good = json!({"pieces":["box"],"ground":["base"]});
    for (key, value) in [
        ("pieces", json!(["no-such-*"])),
        ("ground", json!(["base", "missing"])),
        ("ground", json!(["grass"])),
        ("pieces", json!(["grass"])),
        ("pieces", json!(["base"])),
        ("ground", json!([])),
        ("most", json!(112)),
        ("tolerance", json!(-0.1)),
        ("reach", json!(0.001)),
        ("reach", json!("far")),
    ] {
        let mut args = good.clone();
        args[key] = value;
        let fault = h.footing(&args).unwrap_err();
        assert!(!fault.fix.is_empty(), "{args}");
    }
    // Split vertices of the six faces still describe one box.
    let found = h.footing(&good).unwrap();
    assert_eq!(found["components"], 1);
    assert_eq!(found["crossing"], 1);
}

#[test]
fn bank_tint_follows_world_metres_across_a_seam_and_never_edits_the_game() {
    let (root, mut h) = game(
        r#"
[entities.left]
at = [1,2,-3]
mesh.plane.size = [2,2]
[entities.right]
at = [3,2,-3]
mesh.plane.size = [2,2]
[entities.stone]
at = [2,2.1,-3.5]
transform.scale = [1,1,2]
mesh.box.size = [0.5,0.4,0.25]
[entities.above]
at = [1,3.1,-3.5]
mesh.box.size = [0.5,0.4,0.5]
[entities.buried]
at = [3,1.2,-3.5]
mesh.box.size = [0.5,0.4,0.5]
"#,
    );
    let mut args = json!({"name":"eastern","center":[2,-3],"size":[4,2],"pixels":[128,64],"reach":0.25,
        "pieces":["stone","above","buried"],"ground":["left","right"]});
    let state = h.session.hash();
    let data = h.other("bank_tint", &args).unwrap().unwrap();
    assert_eq!(data["mapped"], 8192);
    assert_eq!(data["covered"], 256);
    assert_eq!(data["mesh_tint"]["texture"], "maps/tint-eastern.png");
    assert!(!root.path().join("assets/maps").exists());
    let output = root.path().join(".x/maps/tint-eastern.png");
    let picture = Pixels::read_png(&output).unwrap();
    let pixel = |x: usize, z: usize| &picture.rgba[(z * 128 + x) * 4..][..4];
    for x in [63, 64] {
        assert_eq!(pixel(x, 16), [255, 255, 255, 61]);
        assert_eq!(pixel(x, 48), [255; 4]);
    }
    assert!(pixel(54, 16)[3] > 61 && pixel(54, 16)[3] < 255);
    for x in [0, 32, 96, 127] {
        assert_eq!(pixel(x, 16), [255; 4]);
    }
    args["stain"] = json!(0.65);
    let _ = h.bank_tint(&args).unwrap();
    let other = Pixels::read_png(&output).unwrap();
    assert!(other.rgba[(16 * 128 + 63) * 4] < 115);
    assert!(picture.rgba.iter().skip(3).step_by(4).eq(other.rgba.iter().skip(3).step_by(4)));
    assert_eq!(h.session.hash(), state);
}

#[test]
fn bank_tint_rejects_unusable_bakes_before_writing() {
    let (root, h) = game(
        r#"
[entities.floor]
mesh.plane.size=[6,6]
[entities.ice]
mesh.box.size=[0.8,0.65,0.83]
[entities.moving]
mesh.box.size=[1,1,1]
sway={}
[entities.sky]
at=[1,7,0]
mesh.box.size=[1,1,1]
"#,
    );
    let good = json!({"pieces":["ice"],"ground":["floor"],"size":[2,2],"pixels":[32,32]});
    for (key, wrong) in [
        ("pieces", json!(["sky"])),
        ("pieces", json!(["moving"])),
        ("ground", json!(["ice"])),
        ("name", json!("../bad")),
        ("center", json!([50, 100])),
        ("size", json!([1, -1])),
        ("pixels", json!([4096, 4096])),
        ("pixels", json!([17.1, 24])),
        ("pixels", json!([64, 3])),
        ("reach", json!(0)),
        ("stain", json!(4)),
        ("stain", json!("no")),
        ("tolerance", json!(0.2)),
    ] {
        let mut args = good.clone();
        args[key] = wrong;
        let fault = h.bank_tint(&args).unwrap_err();
        assert!(!fault.fix.is_empty(), "{args}");
    }
    assert!(!root.path().join(".x/maps").exists());
}
