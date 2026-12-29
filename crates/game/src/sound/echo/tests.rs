use super::*;
use std::fs;

#[test]
fn a_bake_replaces_only_an_ordinary_local_bake() -> Result {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    for name in ["", "a/b", "../room", ".", "a.b", "a\\b", "/hall", "C:hall", "x.echo", "con", "AUX", "lpt2"] {
        assert!(write::publish(root, name, b"no").is_err(), "{name}");
    }
    assert!(!root.join("assets").exists());
    assert_eq!(write::publish(root, "A_room-2", b"old")?, "assets/echo/A_room-2.echo");
    let path = root.join("assets/echo/A_room-2.echo");
    write::publish(root, "A_room-2", b"new")?;
    fs::write(path.with_extension("wav"), b"keep")?;
    assert!(write::publish(root, "A_room-2", b"bad").is_err());
    assert_eq!(fs::read(path)?, b"new");
    Ok(())
}

#[cfg(unix)]
#[test]
fn linked_directories_and_linked_destinations_are_refused() -> Result {
    use std::os::unix::fs::symlink;
    let outside = tempfile::tempdir()?;
    let target = outside.path().join("room.echo");
    fs::write(&target, b"untouched")?;
    for part in ["assets", "assets/echo", "assets/echo/room.echo"] {
        let folder = tempfile::tempdir()?;
        let link = folder.path().join(part);
        fs::create_dir_all(link.parent().unwrap())?;
        symlink(if part.ends_with(".echo") { target.as_path() } else { outside.path() }, link)?;
        assert!(write::publish(folder.path(), "room", b"unsafe").is_err());
        assert_eq!(fs::read(&target)?, b"untouched");
    }
    Ok(())
}

#[cfg(feature = "physics")]
#[test]
fn the_example_measures_the_initialized_scene_and_reloads_its_bake() -> Result {
    use crate::prelude::{Game, Physics, Reflect, Start, Step, World};
    #[derive(Clone, Reflect)]
    struct Chamber {
        world: World,
        physics: Physics,
    }
    impl Game for Chamber {
        const NAME: &str = "chamber";
        type Command = ();
        fn new(start: &mut Start) -> Result<Self> {
            Ok(Self { world: start.load("chamber")?, physics: Physics::new() })
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
        fn step(&mut self, step: &mut Step<()>) {
            step.physics(&mut self.world, &mut self.physics);
        }
    }
    let folder = tempfile::tempdir()?;
    let scenes = folder.path().join("assets/scenes");
    fs::create_dir_all(&scenes)?;
    fs::write(scenes.join("chamber.toml"), include_str!("../../../examples/echo/assets/scenes/chamber.toml"))?;
    fs::write(scenes.join("listen.toml"), include_str!("../../../examples/echo/assets/scenes/listen.toml"))?;
    let at = Vec3::new(0., 1.5, 3.);
    let ask = |scene: &str, bake: Option<&str>| {
        let mut session = Session::<Chamber>::new(17, Some(scene), folder.path().to_owned())?;
        measure(&mut session, at, bake, |around, _, point, many| {
            assert_eq!(point, at);
            assert_eq!(around.head(), Some((point, false)));
            for way in [Vec3::LEFT, Vec3::RIGHT, Vec3::FORWARD, Vec3::BACK, Vec3::UP, -Vec3::UP] {
                assert!((around.hits)(point, way, 12., false).is_some());
            }
            let first_rays = if many { 3200 } else { 32 };
            Ok(Survey {
                energy: Energy { early: [[[0; 4]; 20]; 4], late: [[0; 92]; 4], from: [0, 0, 127] },
                early: vec![Bounce { delay: 0.01, gain: [0.2; 4], from: Vec3::RIGHT }],
                size: [8., 4., 10.],
                decay: [1., 0.9, 0.8, 0.5],
                open: 0.,
                rays: first_rays * 2,
                first_rays,
                seconds: 1.,
            })
        })
    };
    let before = ask("chamber", None)?;
    assert_eq!(before["model"], "scene");
    assert!(!folder.path().join("assets/echo").exists());
    // A short selector would also name this nested recording.
    let echo = folder.path().join("assets/echo");
    fs::create_dir_all(echo.join("side"))?;
    let nested = echo.join("side/stone-room.wav");
    fs::write(&nested, crate::sound::wav(48000, &[16000]))?;
    let made = ask("chamber", Some("stone-room"))?;
    assert_eq!(made["response"], "echo/stone-room.echo");
    assert_eq!(made["first_rays"].as_u64().unwrap(), before["first_rays"].as_u64().unwrap() * 100);
    assert_eq!(made["bytes"], 732);
    let file = fs::read(folder.path().join("assets/echo/stone-room.echo"))?;
    assert_eq!(Table::read(&file)?.reflections[0].from, [1., 0., 0.]);
    let after = ask("listen", None)?;
    assert_eq!(after["model"], "baked");
    assert_eq!(after["response"], made["response"]);

    // The command must diagnose the selected source, even when a prior good cook
    // still plays and an unrelated response in this folder has its own error.
    fs::remove_file(nested)?;
    let listen = scenes.join("listen.toml");
    fs::write(&listen, fs::read_to_string(&listen)?.replace("echo/stone-room.echo", "stone-room"))?;
    fs::remove_file(echo.join("stone-room.echo"))?;
    let recording = echo.join("stone-room.wav");
    let silence = crate::sound::wav(48000, &[0; 120]);
    fs::write(echo.join("other.wav"), &silence)?;
    fs::write(&recording, &silence)?;
    let bad = ask("listen", None).unwrap_err();
    assert!(bad.file.ends_with("stone-room.wav") && bad.cause.contains("silent") && !bad.fix.is_empty(), "{bad}");
    fs::write(&recording, crate::sound::wav(48000, &[20000, 0, -3000]))?;
    let played = ask("listen", None)?;
    assert_eq!(played["model"], "recording");
    assert_eq!(played["source"], "recording");
    assert_eq!(played["fit"]["decay"].as_array().unwrap().len(), 3);
    fs::write(&recording, &silence)?;
    let stale = ask("listen", None).unwrap_err();
    assert!(stale.file.ends_with("stone-room.wav") && stale.cause.contains("silent"), "{stale}");
    Ok(())
}
