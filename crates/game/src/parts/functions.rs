//! `material.shader`, a surface function of the game.
use super::*;
use crate::Finish;

const SCENE: &str = "\
[entities.sky]
sky = { mood = \"studio\", glow = 0, shadows = false }
[entities.eye]
at = [0, 10, 0]
transform.rotation = [-90, 0, 0]
camera.ortho = 4
[entities.box]
mesh.box.size = [3, 1, 3]
";
/// Green as the number says, whatever the material is.
const GREEN: &str = "//! numbers green=1 more=0
fn surface(at: Point) -> Look {
    var look = plain(at);
    look.color = vec3f(0.0, at.my.green, at.my.more);
    return look;
}";
const PLAIN: &str = "fn surface(at: Point) -> Look { return plain(at); }";

fn shader(root: &Path, name: &str, text: &str) {
    std::fs::create_dir_all(root.join("shaders")).unwrap();
    std::fs::write(root.join("shaders").join(format!("{name}.wgsl")), text).unwrap();
}
fn write_picture(root: &Path, name: &str, [r, g, b]: [u8; 3]) {
    let rgba = [r, g, b, 255].repeat(4 * 4);
    std::fs::create_dir_all(root.join("assets")).unwrap();
    Pixels { width: 4, height: 4, rgba }.write_png(root.join(format!("assets/{name}.png"))).unwrap();
}
/// The box becomes a figure, seen from before.
fn to_figure(host: &mut Host<Parts>) {
    let world = &mut host.session.state.game.world;
    let (one, eye) = (world.find("box").unwrap(), world.find("eye").unwrap());
    world.remove::<Mesh>(one);
    world.insert(one, Animator { model: "mannequin".into(), ..Animator::default() });
    world.insert(eye, Transform::at(Vec3::new(0., 1.2, 5.)));
}
/// A box from above, with this material.
fn boxed(functions: &[(&str, &str)], material: &str) -> (tempfile::TempDir, Host<Parts>) {
    let folder = tempfile::tempdir().unwrap();
    functions.iter().for_each(|(name, text)| shader(folder.path(), name, text));
    write(folder.path(), "scenes/main.toml", format!("{SCENE}material = {material}\n"));
    let host = host(folder.path());
    (folder, host)
}
fn view(host: &mut Host<Parts>) -> Pixels {
    step(host, 1);
    host.take(&Shot { grain: false, ..Shot::new([64, 64]) }).unwrap()
}
fn middle(host: &mut Host<Parts>) -> [u8; 3] {
    view(host).rgba[(32 * 64 + 32) * 4..][..3].try_into().unwrap()
}
fn is_green([r, g, b]: [u8; 3]) -> bool {
    g > 100 && r < 60 && b < 60
}
fn set(host: &mut Host<Parts>, change: impl FnOnce(&mut Material)) {
    let world = &mut host.session.state.game.world;
    let one = world.find("box").unwrap();
    change(world.get_mut::<Material>(one).unwrap());
}
fn shaders(host: &Host<Parts>) -> Vec<&str> {
    host.composer.stage.shaders_of(host.session.state.game.world.find("box").unwrap())
}
fn made(host: &mut Host<Parts>) -> usize {
    host.painter().unwrap().gpu.pipelines_made()
}
fn told(host: &mut Host<Parts>) -> Vec<Fault> {
    host.reload()
}

#[test]
fn a_material_is_drawn_with_a_function_and_its_numbers() {
    let (folder, mut host) = boxed(&[("green", GREEN)], "'moss'");
    let moss = "color = '#800000'\nshader = 'green'\nnumbers = { green = 0.9 }";
    write(folder.path(), "materials/moss.toml", moss);
    assert_eq!(told(&mut host), []);
    assert!(is_green(middle(&mut host)));
    assert_eq!(shaders(&host), ["surface/green"]);
    let ready = made(&mut host);
    // They join those of the file by name.
    set(&mut host, |own| own.numbers.extend([("more".to_owned(), 1.)]));
    let [r, g, b] = middle(&mut host);
    assert!(g > 100 && b > 100 && r < 60, "{r} {g} {b}");
    let mut seen = Vec::new();
    for green in [0., 0.3, 0.6] {
        set(&mut host, |own| own.numbers = [("green".to_owned(), green)].into());
        seen.push(middle(&mut host)[1]);
    }
    assert!(seen[0] + 30 < seen[1] && seen[1] + 30 < seen[2], "{seen:?}");
    assert_eq!(made(&mut host), ready);
    // The numbers of the file belong to its shader, and go with it.
    set(&mut host, |own| (own.reset, own.numbers) = (Some(vec![crate::MaterialField::Shader]), Default::default()));
    let [r, g, _] = middle(&mut host);
    assert!(r > g + 30, "{r} {g}");
    assert_eq!(shaders(&host), ["soft"]);
    assert_eq!(told(&mut host), []);
}

#[test]
fn a_function_that_changes_nothing_gives_the_same_picture() {
    let pictures = "texture = 'checker', tile = 0.7, roughness = 0.3, metallic = 0.4, emission = '#203040'";
    let (_folder, mut host) = boxed(&[("plain", PLAIN)], &format!("{{ {pictures} }}"));
    for finish in [Finish::Lit, Finish::Unshaded] {
        let mut both = [None, Some("plain".to_owned())].map(|name| {
            set(&mut host, |own| (own.finish, own.shader) = (finish, name));
            view(&mut host)
        });
        assert_eq!(shaders(&host), ["surface/plain"]);
        assert!(both[0] == both[1], "{finish:?}");
        set(&mut host, |own| (own.shader, own.texture) = (None, None));
        both[1] = view(&mut host);
        assert!(both[0] != both[1]);
        set(&mut host, |own| own.texture = Some("checker".into()));
    }
}

#[test]
fn a_function_has_a_second_picture() {
    let mask = "fn surface(at: Point) -> Look {
    var look = plain(at);
    look.light = vec3f(0.0, at.orm.b, 0.0);
    look.color = vec3f(0.0);
    return look;
}";
    let (folder, mut host) = boxed(&[("mask", mask)], "{ shader = 'mask', roughness = 0.3 }");
    write_picture(folder.path(), "dark", [255, 255, 0]);
    write_picture(folder.path(), "bright", [0, 0, 255]);
    let all = [(None, true), (Some("dark.png"), false), (Some("bright.png"), true), (Some("dark.png"), false)];
    for is_figure in [false, true] {
        if is_figure {
            to_figure(&mut host);
        }
        for (orm, green) in all {
            set(&mut host, |own| own.orm = orm.map(str::to_owned));
            assert_eq!(middle(&mut host)[1] > 100, green, "{is_figure} {orm:?}");
        }
        assert_eq!(told(&mut host), []);
        // Without the function nobody knows what it means, and it is no metal.
        set(&mut host, |own| own.shader = Some("gone".into()));
        let [with, without] = [Some("bright.png"), None].map(|orm| {
            set(&mut host, |own| own.orm = orm.map(str::to_owned));
            view(&mut host)
        });
        assert!(with == without, "{is_figure}");
        set(&mut host, |own| own.shader = Some("mask".into()));
    }
}

#[test]
fn a_number_that_changes_in_every_tick_makes_no_more_groups() {
    let (_folder, mut host) = boxed(&[("green", GREEN)], "{ shader = 'green' }");
    view(&mut host);
    let before = host.composer.stage.group_count();
    for i in 0..20 {
        set(&mut host, |own| own.numbers = [("green".to_owned(), i as f32 / 20.)].into());
        view(&mut host);
    }
    assert!(host.composer.stage.group_count() <= before + 1, "{before} {}", host.composer.stage.group_count());
}

#[test]
fn a_function_sees_metres_on_a_box_of_any_size() {
    let stripes = "fn surface(at: Point) -> Look {
        var look = plain(at);
        look.color = vec3f(fract(at.own.x + 0.25), fract(at.uv.x + 0.25), 0.0);
        return look;
    }";
    let (_folder, mut host) = boxed(&[("stripes", stripes)], "{ shader = 'stripes', finish = 'unshaded' }");
    let mut row = |size: f32| {
        let world = &mut host.session.state.game.world;
        let one = world.find("box").unwrap();
        world.insert(one, Mesh::cuboid(size, 1., 3.));
        // 16 pixels a metre, so how often it rises tells how many metres it has.
        let picture = view(&mut host);
        let row: Vec<_> = picture.rgba[32 * 64 * 4..][..64 * 4].as_chunks::<4>().0.to_vec();
        [0, 1].map(|c| row.windows(2).filter(|two| two[0][c] > 200 && two[1][c] < 60).count())
    };
    assert_eq!([row(3.), row(2.)], [[3, 3], [2, 2]]);
}

#[test]
fn what_cannot_go_together_is_told_and_drawn_without_the_function() {
    agentengine_testkit::at_night!();
    let (_folder, mut host) = boxed(&[("lava", GREEN)], "{ color = '#c02020', shader = 'lava' }");
    assert_eq!(told(&mut host), []);
    let other = [
        ("finish", "finish = 'glass'"),
        ("finish", "finish = 'film'"),
        ("cut", "cut = 0.5"),
        ("wet", "wet = 0.5"),
        ("waterline", "waterline = { level = 0 }"),
        ("weather", "weather = 'moss'"),
        ("over", "over = { color = '#ffffff' }"),
        ("vary", "vary = 'tone'"),
        ("flow", "flow = [0, 1]"),
        ("mapping", "mapping = 'world'"),
        ("emission_texture", "emission_texture = 'checker'"),
        ("height", "height = 'checker'"),
        ("normal_strength", "normal_strength = 0.5"),
    ];
    for (field, text) in other {
        let own: Material = crate::library::read("own.toml", &format!("shader = 'lava'\n{text}")).unwrap();
        set(&mut host, |material| *material = own);
        let faults = told(&mut host);
        let [fault] = &faults[..] else { panic!("{field}: {faults:?}") };
        assert_eq!(fault.cause, format!("`box`/material: `{field}` cannot go together with `shader`"));
        assert!(field != "finish" || fault.fix.contains("`look.alpha`"), "{}", fault.fix);
        assert!(!fault.fix.is_empty());
        view(&mut host);
        assert!(!shaders(&host).contains(&"surface/lava"), "{field}");
    }
    // Wind is a component of its own.
    set(&mut host, |own| *own = Material { shader: Some("lava".into()), ..Material::default() });
    let world = &mut host.session.state.game.world;
    let one = world.find("box").unwrap();
    world.insert(one, crate::Sway::default());
    assert!(told(&mut host)[0].cause.contains("`sway` cannot go together with `shader`"));
}

#[test]
fn a_wrong_name_is_told_with_the_one_that_was_meant() {
    let (folder, mut host) = boxed(&[("lava", GREEN), ("own_pass", "//! pass=opaque\nfn surface() {}")], "'rock'");
    let mut fault = |own: &str| {
        write(folder.path(), "materials/rock.toml", own);
        let mut faults = told(&mut host);
        faults.dedup();
        assert_eq!(faults.len(), 1, "{faults:?}");
        let Fault { cause, file, fix, .. } = faults.remove(0);
        (cause, file, fix)
    };
    let rock = |cause: &str, fix: &str| (cause.to_owned(), "assets/materials/rock.toml".to_owned(), fix.to_owned());
    assert_eq!(fault("shader = 'lawa'"), rock("there is no shader `lawa`", "did you mean `lava`?"));
    let heat = fault("shader = 'lava'\nnumbers = { gren = 2 }");
    assert_eq!(heat, rock("the shader `lava` has no number `gren`", "did you mean `green`?"));
    let alone = fault("numbers = { green = 2 }");
    assert_eq!(alone.0, "`numbers` without a `shader`");
    // The shader of a whole pass is a mistake for a material alone.
    let (cause, file, _) = fault("shader = 'own_pass'");
    assert_eq!((&*cause, &*file), ("this is a whole shader and not a surface function", "shaders/own_pass.wgsl"));
}

#[test]
fn an_edit_with_a_mistake_keeps_the_last_good_picture() {
    let (folder, mut host) = boxed(&[("lava", GREEN)], "{ color = '#c02020', shader = 'lava' }");
    let root = folder.path();
    let first = view(&mut host);
    shader(root, "lava", &GREEN.replace("at.my.green", "at.my.gren"));
    let faults = told(&mut host);
    assert!(!faults.is_empty() && faults.iter().all(|f| (&*f.file, f.line) == ("shaders/lava.wgsl", 4)), "{faults:?}");
    assert!(faults[0].fix.contains("green"), "{faults:?}");
    assert!(view(&mut host) == first);
    shader(root, "lava", &GREEN.replace("0.0, at.my.green", "at.my.green, 0.0"));
    assert_eq!(told(&mut host), []);
    let [r, g, _] = middle(&mut host);
    assert!(r > 100 && g < 60, "{r} {g}");
    // One more beside it, which nothing has shown, and text that a shader of the project includes.
    shader(root, "lawn", GREEN);
    shader(root, "common", "fn half(x: f32) -> f32 { return x * 0.5; }");
    assert_eq!(told(&mut host), []);
    set(&mut host, |own| own.shader = Some("lawn".into()));
    assert!(is_green(middle(&mut host)));
    std::fs::remove_file(root.join("shaders/lawn.wgsl")).unwrap();
    assert!(told(&mut host)[0].cause.contains("there is no shader `lawn`"));
    let [r, g, _] = middle(&mut host);
    assert!(r > g + 60 && shaders(&host) == ["soft"], "{r} {g}");
}

#[test]
fn number_seventeen_is_told_and_the_others_stay() {
    let folder = tempfile::tempdir().unwrap();
    (0..17).for_each(|i| shader(folder.path(), &format!("f{i:02}"), PLAIN));
    let library = crate::library::Library::new(folder.path().into());
    assert_eq!(library.functions().all().len(), 16);
    let faults = crate::materials::mistakes(&library);
    let [fault] = &faults[..] else { panic!("{faults:?}") };
    assert!(fault.file == "shaders/f16.wgsl" && fault.fix.contains("f00, f01") && !fault.fix.contains("f16"));
}

#[test]
fn water_and_weather_leave_a_function_alone() {
    let (folder, mut host) = boxed(&[("green", GREEN)], "{ like = 'stone', shader = 'green' }");
    write(folder.path(), "materials/stone.toml", "color = '#777777'");
    assert_eq!(told(&mut host), []);
    let world = &mut host.session.state.game.world;
    let (sky, pond) = (world.find("sky").unwrap(), world.spawn("pond"));
    world.insert(pond, Transform::at(Vec3::new(0., 0.1, 0.)));
    for weathering in [true, false] {
        let world = &mut host.session.state.game.world;
        world.get_mut::<crate::Sky>(sky).unwrap().weathering = Some(weathering);
        world.insert(pond, crate::Water { contact: Some(!weathering), ..crate::Water::default() });
        set(&mut host, |own| own.shader = Some("green".into()));
        view(&mut host);
        assert_eq!(shaders(&host), ["surface/green"]);
        set(&mut host, |own| own.shader = None);
        view(&mut host);
        assert_eq!(shaders(&host), ["rich"], "neither water nor weather came here, {weathering}");
    }
}

/// Gone up to the height that the number says, with a glowing rim.
const DISSOLVE: &str = "//! numbers gone=0
fn surface(at: Point) -> Look {
    var look = plain(at);
    look.cut = at.my.gone - at.own.x;
    look.light = vec3f(0.0, 1.0, 0.0) * f32(look.cut > -0.1);
    return look;
}";

#[test]
fn a_function_that_cuts_shows_what_is_behind_a_thing_and_a_figure() {
    let (_folder, mut host) = boxed(&[("gone", DISSOLVE)], "{ color = '#c02020', shader = 'gone' }");
    assert_eq!(told(&mut host), []);
    let red = |host: &mut Host<Parts>| {
        view(host).rgba.as_chunks().0.iter().filter(|[r, g, _, _]| r.saturating_sub(*g) > 40).count()
    };
    for is_figure in [false, true] {
        if is_figure {
            to_figure(&mut host);
        }
        set(&mut host, |own| _ = own.numbers.insert("gone".into(), -9.));
        let whole = red(&mut host);
        let before = made(&mut host);
        set(&mut host, |own| _ = own.numbers.insert("gone".into(), 0.));
        let half = red(&mut host);
        set(&mut host, |own| _ = own.numbers.insert("gone".into(), 9.));
        assert!(whole > 100 && half > whole / 10 && half < whole * 2 / 3, "{is_figure}: {whole} and {half}");
        assert_eq!(red(&mut host), 0);
        assert_eq!(made(&mut host), before, "a number compiles nothing");
    }
}

#[test]
fn a_function_with_an_alpha_is_drawn_like_glass() {
    let ghost = "//! numbers alpha=1 bend=0
fn surface(at: Point) -> Look {
    var look = plain(at);
    look.alpha = at.my.alpha;
    look.bend = at.my.bend;
    return look;
}";
    let material = "{ color = '#c02020', shader = 'ghost', polish = true }";
    let (folder, mut host) = boxed(&[("ghost", ghost)], material);
    assert_eq!(told(&mut host), []);
    let mut faults = vec![];
    let (world, library) = (&host.session.state.game.world, &host.composer.library);
    crate::look::lighting::check(world, &crate::Sky::default(), Some(library), &mut faults);
    assert!(
        matches!(&faults[..], [one] if one.cause.contains("polish") && one.cause.contains("look.alpha")),
        "{faults:?}"
    );
    set(&mut host, |own| own.polish = false);
    for is_figure in [false, true] {
        if is_figure {
            to_figure(&mut host);
        }
        let world = &mut host.session.state.game.world;
        let one = world.find("box").unwrap();
        let mut seen = |alpha: f32, bend: f32| {
            set(&mut host, |own| own.numbers.extend([("alpha".into(), alpha), ("bend".into(), bend)]));
            view(&mut host).rgba
        };
        let red = |rgba: &[u8]| {
            rgba.as_chunks().0.iter().map(|[r, g, _, _]| usize::from(r.saturating_sub(*g))).sum::<usize>()
        };
        let (none, half, all) = (seen(0., 0.), seen(0.5, 0.), seen(1., 0.));
        assert!(red(&half) > red(&none) + 1000 && red(&all) > red(&half) + 1000, "{is_figure}");
        assert!(seen(0., 0.5) != seen(0.5, 0.5));
        let before = made(&mut host);
        host.session.state.game.world.insert(one, Hidden::default());
        assert!(view(&mut host).rgba == none, "nothing is left of it, no shadow either");
        host.session.state.game.world.remove::<Hidden>(one);
        view(&mut host);
        assert_eq!(made(&mut host), before, "a number compiles nothing");
        assert_eq!(shaders(&host), ["surface/ghost"]);
        if is_figure {
            // One that the camera comes close to is no more solid than before.
            let (world, stage, library) =
                (&host.session.state.game.world, &mut host.composer.stage, &host.composer.library);
            let shown = agentengine_animation::Poses::current(world, &library.figures_of(world));
            stage.thin = Some(([one, one], 0.5));
            stage.sync((world, &crate::Sky::default()), &host.session.places, 1., &shown, library, true);
            assert_eq!(stage.shaders_of(one), ["surface/ghost"]);
            stage.thin = None;
        }
    }
    // An edit makes it solid and clear again, and a mistake changes nothing.
    let clear = view(&mut host).rgba;
    shader(folder.path(), "ghost", &ghost.replace("look.alpha = ", "look.alhpa = "));
    assert!(told(&mut host).iter().any(|fault| fault.fix.contains("`alpha`")) && view(&mut host).rgba == clear);
    shader(
        folder.path(),
        "ghost",
        &ghost.replace("look.alpha = at.my.alpha;", "").replace("look.bend = at.my.bend;", ""),
    );
    assert_eq!(told(&mut host), []);
    assert!(view(&mut host).rgba != clear);
    shader(folder.path(), "ghost", ghost);
    assert!(told(&mut host).is_empty() && view(&mut host).rgba == clear);
    // Copies of a field are drawn at once, and cannot be sorted.
    let (entity, own) = {
        let world = &host.session.state.game.world;
        let one = world.find("box").unwrap();
        (one, world.get::<Material>(one).unwrap().clone())
    };
    let world = &mut host.session.state.game.world;
    world.remove::<Animator>(entity);
    world.insert(entity, crate::land::Scatter { models: vec!["rock.glb".into()], ..Default::default() });
    world.insert(entity, own);
    let faults = crate::ground::problems(&host.session.state.game.world, host.session.base());
    assert!(faults.iter().any(|f| f.cause.contains("transparent material")), "{faults:?}");
}

#[test]
fn what_a_function_moves_into_the_picture_is_seen_there() {
    let slide = "//! numbers reach=0
fn vertex(at: Vertex) -> vec3f { return vec3f(at.my.reach, 0.0, 0.0); }
fn surface(at: Point) -> Look { var look = plain(at); look.color = vec3f(0.0, 0.9, 0.0); return look; }";
    let (folder, mut host) = boxed(&[("slide", slide)], "{ color = '#c02020', shader = 'slide' }");
    assert_eq!(told(&mut host), []);
    let green = |host: &mut Host<Parts>| {
        view(host).rgba.as_chunks().0.iter().filter(|[r, g, _, _]| g.saturating_sub(*r) > 60).count()
    };
    for is_figure in [false, true] {
        if is_figure {
            to_figure(&mut host);
        }
        let mut go = |x: f32, reach: f32| {
            let world = &mut host.session.state.game.world;
            let one = world.find("box").unwrap();
            world.get_mut::<Transform>(one).unwrap().position.x = x;
            set(&mut host, |own| _ = own.numbers.insert("reach".into(), reach));
            green(&mut host)
        };
        let there = go(0., 0.);
        assert!(there > 100);
        // Alone its mesh is far outside of the picture.
        assert_eq!(go(-9., 0.), 0, "{is_figure}");
        assert!(go(-9., 9.).abs_diff(there) < there / 20, "{is_figure}");
        assert_eq!(go(-9., 0.), 0, "{is_figure}");
        if is_figure {
            go(-9., 9.);
            let world = &mut host.session.state.game.world;
            let one = world.find("box").unwrap();
            world.insert(one, crate::Flash::new(Color::rgb(0., 1., 0.), 8));
            assert!(green(&mut host).abs_diff(there) < there / 5, "also in a flash");
            host.session.state.game.world.remove::<crate::Flash>(one);
            set(&mut host, |own| _ = own.numbers.insert("reach".into(), 0.));
        }
    }
    // Also in a file that no material names, and without a surface.
    shader(folder.path(), "idle", "fn vertex(at: Vertex) -> vec3f { return at.normal; }");
    let faults = told(&mut host);
    assert!(faults.iter().any(|f| f.file == "shaders/idle.wgsl" && f.fix.contains("reach")), "{faults:?}");
    std::fs::remove_file(folder.path().join("shaders/idle.wgsl")).unwrap();
    shader(
        folder.path(),
        "slide",
        &slide.replace("//! numbers reach=0", "//! numbers far=0").replace("my.reach", "my.far"),
    );
    let faults = told(&mut host);
    assert!(
        faults.iter().any(|f| f.file == "shaders/slide.wgsl" && f.line == 1 && f.fix.contains("reach")),
        "{faults:?}"
    );
    assert!(green(&mut host) == 0 && shaders(&host) == ["surface/slide"], "the last good one stays");
}

#[test]
fn a_figure_and_a_flash_go_through_the_function_and_a_fading_thing_is_plain() {
    let shiny = "fn surface(at: Point) -> Look {
        var look = plain(at);
        look.color = vec3f(0.0, 0.5, 0.0);
        look.light = at.light;
        return look;
    }";
    let (_folder, mut host) = boxed(&[("shiny", shiny)], "{ color = '#c02020', shader = 'shiny' }");
    let world = &mut host.session.state.game.world;
    let one = world.find("box").unwrap();
    let flash = crate::Flash::new(Color::rgb(0., 0., 1.), 8);
    for is_figure in [false, true] {
        if is_figure {
            to_figure(&mut host);
        }
        let before = middle(&mut host);
        assert!(before[1] > before[0] + 30, "{before:?}");
        assert_eq!(shaders(&host), ["surface/shiny"]);
        host.session.state.game.world.insert(one, flash);
        let lit = middle(&mut host);
        assert!(lit[2] > before[2] + 60, "{before:?} {lit:?}");
        step(&mut host, 10);
        assert_eq!(middle(&mut host), before);
        if is_figure {
            continue;
        }
        // What stands before the camera is drawn by a shader of the engine, in the color of the material.
        let (world, stage) = (&host.session.state.game.world, &mut host.composer.stage);
        stage.thin = Some(([one, one], 0.9));
        stage.sync((world, &crate::Sky::default()), &host.session.places, 1., &[], &host.composer.library, true);
        assert!(stage.shaders_of(one).contains(&"veil"), "{:?}", stage.shaders_of(one));
    }
}
