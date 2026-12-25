//! Picture jobs from start to end.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::catalog::{ImageFormat, Tool};
use crate::exec::execute;
use crate::externals::Toolbox;
use crate::jobs::{JobError, JobSpec};
use crate::options::{JoinLayout, Options};

fn job(tool: Tool, inputs: Vec<PathBuf>, output: PathBuf) -> JobSpec {
    JobSpec {
        tool,
        inputs,
        url: None,
        output,
        options: Options {
            join_layout: JoinLayout::Vertical,
            ..Default::default()
        },
    }
}

/// 40x30 stored pixels that a phone marked "turn right to see".
fn phone_photo(path: &Path) {
    use image::ImageEncoder;
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(path).unwrap());
    let exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    encoder.set_exif_metadata(exif.to_vec()).unwrap();
    encoder
        .write_image(&[90; 40 * 30 * 3], 40, 30, image::ExtendedColorType::Rgb8)
        .unwrap();
}

#[test]
fn phone_photos_stay_upright() {
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("phone.jpg");
    phone_photo(&photo);
    let run = |tool, name: &str| {
        let spec = job(tool, vec![photo.clone()], dir.path().join(name));
        execute(&spec, &Toolbox::default(), &AtomicBool::new(false), |_| {}).unwrap();
        spec.output
    };
    for (tool, name) in [
        (Tool::ToImage(ImageFormat::Png), "a.png"),
        (Tool::ToImage(ImageFormat::Jpeg), "a.jpeg"),
        (Tool::JoinImages, "joined.png"),
    ] {
        let picture = image::open(run(tool, name)).unwrap();
        let size = (picture.width(), picture.height());
        assert_eq!(size, (30, 40), "{tool:?}");
    }
    let pdf = std::fs::read(run(Tool::ImagesToPdf, "a.pdf")).unwrap();
    let pdf = String::from_utf8_lossy(&pdf);
    assert!(pdf.contains("/Width 30 /Height 40"), "{pdf}");
}

#[test]
fn stop_ends_picture_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("photo.png");
    image::RgbImage::new(8, 8).save(&photo).unwrap();
    for (tool, name) in [
        (Tool::ToImage(ImageFormat::Bmp), "a.bmp"),
        (Tool::JoinImages, "a.png"),
        (Tool::ImagesToPdf, "a.pdf"),
    ] {
        let spec = job(tool, vec![photo.clone(); 5], dir.path().join(name));
        // Pressed after the first picture, or before the only one.
        let cancel = AtomicBool::new(matches!(tool, Tool::ToImage(_)));
        let mut steps = 0;
        let result = execute(&spec, &Toolbox::default(), &cancel, |_| {
            steps += 1;
            cancel.store(true, Ordering::Relaxed);
        });
        assert!(
            result.as_ref().is_err_and(JobError::is_cancelled),
            "{tool:?}: {result:?}"
        );
        assert!(steps <= 1, "{tool:?} went on for {steps} steps");
        assert!(!spec.output.exists(), "{tool:?}");
    }
}

#[cfg(unix)]
#[test]
fn stop_ends_the_program_that_encodes_a_picture() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("ffmpeg");
    std::fs::write(&program, "#!/bin/sh\nexec sleep 6\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let photo = dir.path().join("photo.png");
    image::RgbImage::new(8, 8).save(&photo).unwrap();
    let tool = Tool::ToImage(ImageFormat::Avif);
    let spec = job(tool, vec![photo], dir.path().join("photo.avif"));
    let cancel = AtomicBool::new(false);
    let started = std::time::Instant::now();
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            cancel.store(true, Ordering::Relaxed);
        });
        execute(&spec, &Toolbox::with_ffmpeg(program), &cancel, |_| {})
    });
    assert!(
        result.as_ref().is_err_and(JobError::is_cancelled),
        "{result:?}"
    );
    assert!(started.elapsed().as_secs() < 4, "{:?}", started.elapsed());
}
