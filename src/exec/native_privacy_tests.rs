use super::*;
#[test]
fn native_photo_privacy_runs_without_ffmpeg_and_ignores_unrelated_edits() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("photo.png");
    image::RgbaImage::from_pixel(3, 2, image::Rgba([40, 50, 60, 120]))
        .save(&source)
        .unwrap();
    let output = dir.path().join("private.png");
    let original = std::fs::read(&source).unwrap();
    let tb = Toolbox::detect(Some(Path::new("/missing/fmx-test/ffmpeg")));
    assert!(tb.get(External::Ffmpeg).is_none());
    let mut options = crate::options::Options::default();
    options.edit.trim_start = "invalid unrelated edit".into();
    assert!(options.validate(Tool::RemoveImageMetadata).is_ok());
    let spec = JobSpec {
        tool: Tool::RemoveImageMetadata,
        inputs: vec![source.clone()],
        output: output.clone(),
        url: None,
        options,
    };
    execute(&spec, &tb, &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(
        image::open(&output).unwrap().to_rgba8(),
        image::open(&source).unwrap().to_rgba8()
    );
    assert_eq!(std::fs::read(&source).unwrap(), original);
    let inspector = JobSpec {
        tool: Tool::MediaInfo,
        output: dir.path().join("must-not-exist"),
        ..spec
    };
    assert!(matches!(
        execute(&inspector, &tb, &AtomicBool::new(false), |_| {}),
        Err(JobError::Plan(PlanError::UnsupportedTool))
    ));
    assert!(!inspector.output.exists());
}
