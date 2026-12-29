use super::*;

fn triangle() -> Result<Mesh> {
    Mesh::single(crate::Surface { positions: vec![Vec3::ZERO, Vec3::RIGHT, Vec3::UP], ..Default::default() })
}

fn part(mesh: &Mesh, x: f32) -> crate::Part {
    let mut instance = crate::Instance::default();
    instance.transform.origin.x = x;
    instance.custom[0] = x;
    crate::Part { mesh: mesh.clone(), instance }
}

fn read(gpu: &Gpu, buffers: &[Buffer; 2]) -> Result<Vec<u8>> {
    let out = gpu.device.create_buffer(&BufferDescriptor {
        label: Some("assembly readback"),
        size: buffers.iter().map(Buffer::size).sum(),
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let mut offset = 0;
    for buffer in buffers {
        encoder.copy_buffer_to_buffer(buffer, 0, &out, offset, buffer.size());
        offset += buffer.size();
    }
    Ok(gpu.map_read(&out, gpu.submit(encoder)?)?.to_vec())
}

#[test]
fn the_worker_groups_the_original_slots_even_after_edits() -> Result<()> {
    let (a, b) = (triangle()?, triangle()?);
    let mut parts = Assembly::new(vec![part(&a, 2.), part(&b, 3.), part(&b, 6.), part(&a, 10.), part(&b, 11.)])?;
    parts.set(1, None)?;
    let version = (parts.identity.0, parts.generation, parts.revision());
    let upload = Upload::start(&parts, Features::empty());
    parts.set(0, None)?;
    parts.set(1, Some(part(&a, 7.)))?;
    let Stage::Preparing(Some(job)) = upload.stage else { unreachable!() };
    let transfer = job.collect().unwrap();
    let bank = &transfer.bank;
    assert!(bank.buffers.is_none());
    assert!(bank.ray_copies.is_none());
    assert_eq!((bank.identity, bank.generation, bank.revision), version);
    assert_eq!(bank.membership, [Some(0), None, Some(1), Some(0), Some(1)]);
    assert_eq!(transfer.packed.source[0].model[0][3], 2.);
    assert_eq!(transfer.packed.source[1].model, [[0.; 4]; 3]);
    assert_eq!(transfer.packed.bounds[1], [0.; 8]);
    assert_eq!(transfer.packed.bounds[4][0], 11.);
    let groups = &bank.groups;
    assert_eq!(groups.len(), 2);
    assert!(groups[0].mesh.same(&a));
    assert!(groups[1].mesh.same(&b));
    assert_eq!(groups[0].slots.as_slice(), [0, 3]);
    assert_eq!(groups[1].slots.as_slice(), [2, 4]);
    assert_eq!(groups[0].bounds(), [2., 0., 0., 9., 1., 0.]);
    assert_eq!(groups[1].bounds(), [6., 0., 0., 6., 1., 0.]);
    Ok(())
}

#[test]
fn polling_a_late_worker_keeps_its_result_for_an_exact_picture() -> Result<()> {
    let gpu = Gpu::headless()?;
    let parts = Assembly::default();
    let mut upload = Upload::start(&parts, Features::empty());
    // Hold the result back, independent of the speed and size of the job pool.
    let Stage::Preparing(job) = &mut upload.stage else { unreachable!() };
    let result = job.take().unwrap().collect().unwrap();
    let (release, wait) = std::sync::mpsc::channel();
    *job = Some(jobs::Pending::spawn(move || wait.recv_timeout(std::time::Duration::from_secs(5)).unwrap()));
    assert_eq!(upload.finish(&gpu, false)?, None);
    release.send(result).unwrap();
    let bytes = upload.finish(&gpu, true)?.unwrap();
    assert_eq!(bytes, size_of::<Instance>() + size_of::<[f32; 8]>());
    let split = size_of::<Instance>();
    upload.write(&gpu, 0..split)?;
    upload.write(&gpu, split..bytes)?;
    let mut scene = Scene::new();
    let id = scene.add(parts);
    let mut view = Assemblies::default();
    view.adopt(id, &upload)?;
    assert_eq!(read(&gpu, view.buffers(id))?, vec![0; bytes]);
    assert_eq!(view.groups(id).count(), 0);
    Ok(())
}

#[test]
fn only_requested_bytes_cross_to_the_card_even_across_the_two_buffers() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mesh = triangle()?;
    let mut parts = Assembly::new(vec![part(&mesh, 2.), part(&mesh, 6.), part(&mesh, 11.)])?;
    parts.set(1, None)?;
    let mut upload = Upload::start(&parts, Features::empty());
    let expected = Bank::new(&parts, 3).fill(parts.slots(), Features::empty()).arrays().concat();
    let mut scene = Scene::new();
    let id = scene.add(parts);
    let mut view = Assemblies::default();
    assert!(view.adopt(id, &upload).is_err());
    assert!(upload.write(&gpu, 0..4).is_err());
    let size = upload.finish(&gpu, true)?.unwrap();
    assert_eq!(size, expected.len());
    assert_eq!(upload.finish(&gpu, false)?, Some(size));
    for invalid in [0..0, 0..3, 4..8, 0..size + 4] {
        assert!(!upload.write(&gpu, invalid).unwrap_err().fix.is_empty());
    }
    let Stage::Copying(transfer) = &upload.stage else { unreachable!() };
    assert!(transfer.bank.buffers.is_none());

    let split = 3 * size_of::<Instance>();
    let mut start = 0;
    for end in [12, split + 4, split + 20] {
        upload.write(&gpu, start..end)?;
        assert!(view.adopt(id, &upload).is_err());
        assert!(!view.banks.contains_key(&id));
        assert!(upload.write(&gpu, start..end).is_err());
        let Stage::Copying(transfer) = &upload.stage else { unreachable!() };
        let bytes = read(&gpu, transfer.bank.buffers.as_ref().unwrap())?;
        assert_eq!(bytes.len(), size);
        assert_eq!(bytes[..end], expected[..end]);
        assert!(bytes[end..].iter().all(|&byte| byte == 0));
        start = end;
    }
    upload.write(&gpu, start..size)?;
    assert!(upload.write(&gpu, 0..4).is_err());
    view.adopt(id, &upload)?;
    assert_eq!(read(&gpu, view.buffers(id))?, expected);
    assert_eq!(view.groups(id).next().unwrap().slots.as_slice(), [0, 2]);
    Ok(())
}

#[test]
fn views_keep_the_old_bank_until_adoption_but_do_not_keep_its_geometry() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mesh = triangle()?;
    let mut scene = Scene::new();
    let parts = Assembly::new(vec![part(&mesh, 2.)])?;
    let mut old = Upload::start(&parts, Features::EXPERIMENTAL_RAY_QUERY);
    let id = scene.add(parts);
    let bytes = old.finish(&gpu, true)?.unwrap();
    old.write(&gpu, 0..bytes)?;
    let (mut first, mut second) = (Assemblies::default(), Assemblies::default());
    first.adopt(id, &old)?;
    second.adopt(id, &old)?;
    assert_eq!(first.buffers(id), second.buffers(id));
    assert!(std::ptr::eq(first.ray_copies(id).unwrap(), second.ray_copies(id).unwrap()));
    assert!(Arc::ptr_eq(&first.groups(id).next().unwrap().slots, &second.groups(id).next().unwrap().slots));
    let surface = upload_part(&gpu.device, load(&mesh.surfaces()[0], true)?)?;
    let weak = Arc::downgrade(&surface);
    first.retain_geometry(id, &mesh, &[surface]);
    assert!(weak.upgrade().is_none());

    let Content::Assembly(a) = &mut scene[id].content else { unreachable!() };
    let mut changed = part(&mesh, 2.);
    changed.instance.custom[0] = 7.;
    a.set(0, Some(changed))?;
    let mut uploaded = 0;
    assert_eq!(first.patch(&gpu, &scene, &mut uploaded), Some(vec![]));
    first.sync_filtered(&gpu, &scene, 1, &mut uploaded, |_| true)?;
    assert_eq!(first.banks[&id].bank().revision, 0);
    let mut empty = Assembly::new(vec![part(&mesh, 3.)])?;
    empty.set(0, None)?;
    let mut new = Upload::start(&empty, Features::EXPERIMENTAL_RAY_QUERY);
    scene[id].content = Content::Assembly(empty);
    first.sync_filtered(&gpu, &scene, 1, &mut uploaded, |_| true)?;
    assert_eq!(uploaded, 0);
    let size = new.finish(&gpu, true)?.unwrap();
    new.write(&gpu, 0..4)?;
    assert!(first.adopt(id, &new).is_err());
    assert_eq!(first.buffers(id), second.buffers(id));
    new.write(&gpu, 4..size)?;
    first.adopt(id, &new)?;
    drop((old, new));
    let Content::Assembly(a) = &scene[id].content else { unreachable!() };
    assert!(first.is_vacant(id, a));
    assert_eq!(first.ray_copies(id).unwrap().get(0), None);
    assert_eq!(second.ray_copies(id).unwrap().get(0), Some(part(&mesh, 2.).instance));
    assert_eq!(second.groups(id).count(), 1);
    assert_ne!(first.buffers(id), second.buffers(id));
    scene.remove(id);
    first.sync_filtered(&gpu, &scene, 1, &mut uploaded, |_| true)?;
    assert!(first.banks.is_empty());
    Ok(())
}

#[test]
fn eager_loading_skips_streamed_nodes_including_hidden_siblings() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut scene = Scene::new();
    let root = scene.add(crate::Node::default());
    let item = part(&triangle()?, 1.);
    let large = scene.child(root, Assembly::new(vec![item.clone(); 16_384])?)?;
    let hidden = scene.child(root, Assembly::new(vec![item.clone()])?)?;
    let visible = scene.child(root, Assembly::new(vec![item.clone()])?)?;
    let ordinary = scene.child(root, Assembly::new(vec![item])?)?;
    scene[hidden].visible = false;
    scene[ordinary].visible = false;
    let mut view = Assemblies::default();
    let mut uploaded = 0;
    view.sync_filtered(&gpu, &scene, 1, &mut uploaded, |id| id == hidden || id == visible)?;
    assert_eq!(uploaded, 16_385);
    assert!(view.banks.contains_key(&large) && view.banks.contains_key(&ordinary));
    assert!(!view.banks.contains_key(&hidden) && !view.banks.contains_key(&visible));
    scene[hidden].visible = true;
    view.sync(&gpu, &scene, 1, &mut uploaded)?;
    assert_eq!(uploaded, 16_387);
    Ok(())
}

#[test]
fn sparse_ray_copies_share_untouched_pages_and_preserve_holes() -> Result<()> {
    let mesh = triangle()?;
    let mut parts = vec![None; Assembly::MAX];
    let last = parts.len() - 1;
    parts[0] = Some(part(&mesh, 0.1));
    parts[last] = Some(part(&mesh, 0.35));
    let before = RayCopies::new(&parts, parts.len());
    let mut after = before.clone();
    assert_eq!(before.pages.iter().flatten().count(), 2);
    assert_eq!(before.get(last + 1), None);
    after.set(1, Some(&part(&mesh, 0.125)));
    after.set(0, None);
    assert_eq!(before.get(0), Some(part(&mesh, 0.1).instance));
    assert_eq!(before.get(1), None);
    assert_eq!(after.get(0), None);
    assert_eq!(after.get(1), Some(part(&mesh, 0.125).instance));
    let i = last / PAGE;
    assert!(Arc::ptr_eq(before.pages[i].as_ref().unwrap(), after.pages[i].as_ref().unwrap()));
    after.set(last, None);
    assert_eq!(after.pages.iter().flatten().count(), 1);
    assert_eq!(before.get(last), Some(part(&mesh, 0.35).instance));
    Ok(())
}
