use super::*;

#[test]
fn exclusive_copy_publishes_and_refuses_collisions() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let target = dir.path().join("target");
    std::fs::write(&source, b"converted").unwrap();
    publish::copy_exclusive(&source, &target).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"converted");
    std::fs::write(&source, b"replacement").unwrap();
    assert!(publish::copy_exclusive(&source, &target).is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"converted");
}

#[test]
fn publishing_never_overwrites_existing_files_or_directories() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let target = dir.path().join("target");
    std::fs::write(&source, b"new").unwrap();
    std::fs::write(&target, b"keep").unwrap();
    assert!(publish::publish(&source, &target).is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"keep");
    std::fs::remove_file(&target).unwrap();
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("unrelated"), b"keep").unwrap();
    assert!(publish::publish(&source, &target).is_err());
    assert_eq!(std::fs::read(target.join("unrelated")).unwrap(), b"keep");
}

#[test]
fn failed_conversion_preserves_destination_data() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("out.png");
    std::fs::create_dir(&output).unwrap();
    std::fs::write(output.join("unrelated"), b"keep").unwrap();
    let spec = JobSpec {
        tool: Tool::ToImage(crate::catalog::ImageFormat::Png),
        inputs: vec![dir.path().join("missing.png")],
        url: None,
        output: output.clone(),
        options: Default::default(),
    };
    assert!(execute(&spec, &Toolbox::default(), &AtomicBool::new(false), |_| {}).is_err());
    assert_eq!(std::fs::read(output.join("unrelated")).unwrap(), b"keep");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn conversion_publishes_image_and_refuses_late_collision() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.png");
    image::DynamicImage::new_rgb8(2, 2).save(&input).unwrap();
    let output = dir.path().join("output.png");
    let spec = JobSpec {
        tool: Tool::ToImage(crate::catalog::ImageFormat::Png),
        inputs: vec![input],
        url: None,
        output: output.clone(),
        options: Default::default(),
    };
    execute(&spec, &Toolbox::default(), &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(image::open(&output).unwrap().width(), 2);
    std::fs::write(&output, b"keep").unwrap();
    assert!(execute(&spec, &Toolbox::default(), &AtomicBool::new(false), |_| {}).is_err());
    assert_eq!(std::fs::read(&output).unwrap(), b"keep");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn publishing_preserves_directory_contents() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("page.png"), b"image").unwrap();
    let target = dir.path().join("target");
    publish::publish(&source, &target).unwrap();
    assert_eq!(std::fs::read(target.join("page.png")).unwrap(), b"image");
    assert!(publish::publish(&source, &target).is_err());
}

#[cfg(unix)]
#[test]
fn publishing_rejects_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let target = dir.path().join("target");
    std::os::unix::fs::symlink("missing", &source).unwrap();
    assert!(publish::publish(&source, &target).is_err());
    std::fs::remove_file(&source).unwrap();
    std::fs::write(&source, b"new").unwrap();
    std::os::unix::fs::symlink("other-missing", &target).unwrap();
    assert!(publish::publish(&source, &target).is_err());
    assert!(
        std::fs::symlink_metadata(&target)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}
