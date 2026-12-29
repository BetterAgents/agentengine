use super::*;

#[test]
fn a_hard_link_or_existing_sibling_cannot_replace_data() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("mask.glb");
    let bytes = mask(false, false);
    fs::write(&source, &bytes).unwrap();
    let options = options(&source, MARKS).unwrap();
    fs::hard_link(&source, &options.out).unwrap();
    let fault = run(&options).unwrap_err();
    assert_eq!(fault.file, options.out.display().to_string());
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert!(!options.out.with_extension("toml").exists());
    fs::remove_file(&options.out).unwrap();
    for ext in ["toml", "png", "strip.png"] {
        let existing = options.out.with_extension(ext);
        fs::write(&existing, b"keep this").unwrap();
        let fault = run(&options).unwrap_err();
        assert_eq!(fault.file, existing.display().to_string());
        assert_eq!(fs::read(&existing).unwrap(), b"keep this");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
        fs::remove_file(existing).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn a_symlink_to_the_input_or_a_missing_file_is_left_alone() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("mask.glb");
    let bytes = mask(false, false);
    fs::write(&source, &bytes).unwrap();
    for (args, ext, target) in [(MARKS, "toml", source.clone()), ("--look", "png", folder.path().join("gone"))] {
        let options = options(&source, args).unwrap();
        let alias = options.out.with_extension(ext);
        std::os::unix::fs::symlink(&target, &alias).unwrap();
        let fault = run(&options).unwrap_err();
        assert_eq!(fault.file, alias.display().to_string());
        assert_eq!(fs::read_link(&alias).unwrap(), target);
        assert_eq!(fs::read(&source).unwrap(), bytes);
        assert!(!folder.path().join("gone").exists());
        fs::remove_file(alias).unwrap();
    }
}

#[test]
fn an_error_staging_a_later_file_leaves_nothing_published() {
    let folder = tempfile::tempdir().unwrap();
    let first = folder.path().join("one");
    let second = folder.path().join("two.png");
    let invalid = image::RgbImage::new(0, 0);
    assert!(output::publish(&[(first.clone(), Bytes(b"new")), (second, Image(&invalid))]).is_err());
    assert!(!first.exists());
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
}
