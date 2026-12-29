use super::*;
use crate::library::Origin;
use crate::sound::wav;
use agentengine_assets::{Assets, Root, cook, write_pack};
use agentengine_audio::{Air, Clip, Mixer, Player};
use agentengine_world::Entity;
use std::fs;
use std::sync::mpsc;

fn baked(gain: [f32; 4]) -> echo::Table {
    echo::Table {
        seconds: 0.2,
        early: [[[0; 4]; 20]; 4],
        late: [[0; 92]; 4],
        from: [0; 3],
        reflections: vec![echo::Reflection { delay: 0.01, gain, from: [0.; 3] }],
    }
}

fn room(world: &mut World, name: &str) -> Entity {
    let who = world.spawn("hall");
    world.with(who, Room { response: Some(name.to_owned()), ..Room::default() });
    who
}

fn answer(who: Entity) -> Option<Answer> {
    Some(Answer { whose: Whose::Room(who), reverb: Reverb::CAVE, part: 1., level: 1., dull: 0. })
}

#[test]
fn the_cooked_fit_matches_the_actual_mixer_for_each_reflection_band() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path().join("assets/echo");
    fs::create_dir_all(&root)?;
    for band in 0..4 {
        let mut gain = [0.; 4];
        gain[band] = 1.;
        fs::write(root.join(format!("band{band}.echo")), baked(gain).encode()?)?;
    }
    let mut divided = baked([0.0625; 4]);
    divided.reflections.resize(16, divided.reflections[0]);
    fs::write(root.join("band4.echo"), divided.encode()?)?;
    let library = Library::new(folder.path().to_owned());
    for band in 0..5 {
        let file = library.echo(&format!("band{band}"))?;
        let echo::Source::Baked(table) = &file.source else { panic!("expected a baked room") };
        let (energy, taps) = parts(table);
        let response = Response::from_energy(&energy, &taps, echo::RATE, table.seconds)?;
        let (mut controller, mut mixer) = Mixer::new(echo::RATE);
        controller.room(0, Some(Place::Response(response)))?;
        let mut input = vec![[0.; 2]; 2048];
        input[1024] = [0.25; 2];
        let air = Air { rooms: [1., 0.], ..Default::default() };
        controller.play(Player { air, ..Default::default() }, Clip::generated(echo::RATE, input)?)?;
        let mut out = vec![[0.; 2]; 4096];
        mixer.mix(&mut out);
        let heard = out[1400..].iter().flatten().map(|s| s * s).sum::<f32>().sqrt() / 0.25;
        assert!((file.fit.early - heard).abs() < 1e-5, "{band}: {heard} {:?}", file.fit);
    }
    Ok(())
}

#[test]
fn cooked_and_frozen_libraries_resolve_echoes_including_the_last_layer() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let base = folder.path().join("base");
    let above = folder.path().join("above");
    let cooked = folder.path().join("cooked");
    let pack = folder.path().join("assets.pack");
    fs::create_dir_all(base.join("echo/left"))?;
    fs::create_dir_all(base.join("echo/right"))?;
    fs::create_dir_all(above.join("echo"))?;
    fs::write(base.join("echo/tap.wav"), wav(echo::RATE, &[30000]))?;
    fs::write(above.join("echo/tap.wav"), wav(echo::RATE, &[16384, -8192]))?;
    fs::write(base.join("echo/left/hall.echo"), baked([0.5; 4]).encode()?)?;
    fs::write(base.join("echo/right/hall.echo"), baked([0.2; 4]).encode()?)?;
    let roots = [Root::new("", &base), Root::new("", &above)];
    assert!(cook(&roots, &cooked)?.faults.is_empty());
    write_pack(&cooked, &pack)?;
    fs::remove_dir_all(&base)?;
    fs::remove_dir_all(&above)?;
    for files in [&cooked, &pack] {
        let library = Library::from_origin(folder.path().join("empty"), Origin::Cooked(Some(Assets::open(files)?)));
        for library in [Library::with(library.common()), library] {
            let tap = library.echo("tap")?;
            let echo::Source::Recording(samples) = &tap.source else { panic!("expected a recording") };
            assert_eq!(**samples, [[0.5; 2], [-0.25; 2]]);
            assert!(!library.is_sound("tap"));
            let fault = library.echo("hall").unwrap_err();
            assert!(
                fault.cause.contains("hall") && fault.fix.contains("left/hall") && fault.fix.contains("right/hall")
            );
            assert_eq!(source(library.echo("left/hall")?.as_ref()), "baked");
            let mut world = World::new();
            let who = room(&mut world, "tap");
            world.get_mut::<Room>(who).unwrap().response_exact = false;
            let mut responses = Responses::default();
            let [(place, _, _), _] = responses.places([answer(who), None], Some(&world), &library, 0., None);
            let Some(Place::Network(reverb)) = place else { panic!("expected the recording's fit") };
            assert_eq!((reverb.size, reverb.delay, reverb.decay), (tap.fit.size, tap.fit.delay, tap.fit.decay));
            assert_eq!((reverb.early, reverb.late), (tap.fit.early, tap.fit.late));
            assert!(responses.cache.unwrap().filters.is_empty());
        }
    }
    Ok(())
}

#[test]
fn aliases_share_work_and_an_edit_or_another_library_cancels_the_old_result() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path().join("assets/echo");
    fs::create_dir_all(&root)?;
    fs::write(root.join("hall.wav"), wav(echo::RATE, &[16384, -8192]))?;
    let library = Library::new(folder.path().to_owned());
    let mut world = World::new();
    let rooms = [answer(room(&mut world, "hall")), answer(room(&mut world, "echo/hall.wav"))];
    let mut responses = Responses::default();
    // Keep control of the result's arrival without a race with the worker.
    responses.places(rooms, Some(&world), &library, 0.9, None);
    let cache = responses.cache.as_mut().unwrap();
    let file = library.echo("hall")?;
    let (send, worker) = mpsc::channel();
    cache.filters.push(Filters { file: file.clone(), state: State::Waiting(worker), asked: false });
    let places = responses.places(rooms, Some(&world), &library, 0., None);
    assert!(places.iter().all(|(_, model, _)| matches!(model, Some(Model::Fitted { reason: "preparing", .. }))));
    assert_eq!(responses.cache.as_ref().unwrap().filters.len(), 1);
    library.refresh();
    responses.places(rooms, Some(&world), &library, 0., None);
    let cache = responses.cache.as_ref().unwrap();
    assert_eq!(cache.filters.len(), 1);
    assert!(Arc::ptr_eq(&file, &cache.filters[0].file));

    let version = library.version();
    fs::write(root.join("hall.wav"), wav(echo::RATE, &[4096, -2048, 0]))?;
    library.cook_now();
    library.poll();
    assert_ne!(library.version(), version);
    responses.places(rooms, Some(&world), &library, 0.9, None);
    assert!(send.send(Err(Fault::new("stale job"))).is_err());
    let changed = library.echo("hall")?;
    assert_ne!(changed, file);

    // Equal revision numbers from independent libraries are not a cache key.
    let snapshot = Library::with(library.common());
    responses.places(rooms, Some(&world), &snapshot, 0.9, None);
    let other = Library::from_origin(Default::default(), Origin::Cooked(None));
    assert_eq!(other.version(), snapshot.version());
    let places = responses.places(rooms, Some(&world), &other, 0., None);
    assert!(places.iter().all(|(place, model, _)| place.is_none() && *model == Some(Model::Missing)));
    assert!(library.take_faults().is_empty());
    Ok(())
}

#[test]
fn a_failed_or_disconnected_worker_keeps_the_fit_and_reports_the_name_once() -> Result<()> {
    let folder = tempfile::tempdir()?;
    fs::create_dir_all(folder.path().join("assets/echo"))?;
    fs::write(folder.path().join("assets/echo/hall.wav"), wav(echo::RATE, &[16384]))?;
    let library = Library::new(folder.path().to_owned());
    let mut world = World::new();
    let rooms = [answer(room(&mut world, "hall")), None];
    for failed in [false, true] {
        let mut responses = Responses::default();
        responses.places(rooms, Some(&world), &library, 0.9, None);
        let (send, worker) = mpsc::channel();
        let pending = Filters { file: library.echo("hall")?, state: State::Waiting(worker), asked: false };
        responses.cache.as_mut().unwrap().filters.push(pending);
        if failed {
            send.send(Err(Fault::new("bad impulse").fix("record again"))).unwrap();
        }
        drop(send);
        for _ in 0..3 {
            let [(place, model, _), _] = responses.places(rooms, Some(&world), &library, 0., None);
            assert!(matches!(place, Some(Place::Network(_))));
            assert!(matches!(model, Some(Model::Fitted { reason: "preparation failed", .. })));
        }
        let faults = library.take_faults();
        assert_eq!(faults.len(), 1);
        assert!(faults[0].cause.contains("hall") && !faults[0].fix.is_empty());
    }
    Ok(())
}
