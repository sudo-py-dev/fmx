use super::*;
use std::os::unix::fs::PermissionsExt as _;

fn run_with_script(tool: Tool, script: &str) -> (tempfile::TempDir, Result<(), JobError>) {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("ffmpeg");
    std::fs::write(&program, format!("#!/bin/bash\n{script}\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut options = crate::options::Options::default();
    options.sound_record.countdown = false;
    let output = dir.path().join(match tool {
        Tool::CdToAudio => "cd_tracks",
        _ => "recording.m4a",
    });
    let spec = JobSpec {
        tool,
        inputs: vec![dir.path().join("cd")],
        url: None,
        output,
        options,
    };
    let toolbox = Toolbox::with_ffmpeg(program);
    let result = execute(&spec, &toolbox, &AtomicBool::new(false), |_| {});
    (dir, result)
}

/// The last argument is the file to write.
const WRITE: &str = "for out; do :; done; [[ $out == - ]] && exit; out=${out#file:}; head -c 9000 /dev/zero > \"$out\"";

#[test]
fn a_recording_that_breaks_off_is_kept() {
    let (dir, result) = run_with_script(Tool::RecordAudio, &format!("{WRITE}; exit 1"));
    assert!(result.is_err(), "it did not end well, and says so");
    let kept = std::fs::metadata(dir.path().join("recording.m4a")).expect("kept");
    assert_eq!(kept.len(), 9000);
}

#[test]
fn one_bad_cd_track_does_not_throw_away_the_others() {
    let script = format!(
        "if [[ \"$*\" != *Track* ]]; then
           echo '  Duration: 00:00:30.00, start: 0.0, bitrate: 1411 kb/s' >&2
           for n in 0 1 2; do
             echo \"    Chapter #0:$n: start $((n * 10)).000000, end $((n * 10 + 10)).000000\" >&2
           done
           echo '  Stream #0:0: Audio: pcm_s16le, 44100 Hz, stereo, s16, 1411 kb/s' >&2
           exit 1
         fi
         {WRITE}
         [[ \"$*\" != *'Track 02'* ]]"
    );
    let (dir, result) = run_with_script(Tool::CdToAudio, &script);
    assert!(result.is_err(), "the bad track is reported");
    let mut names: Vec<_> = std::fs::read_dir(dir.path().join("cd_tracks"))
        .expect("finished tracks are kept")
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(names[0].starts_with("Track 01") && names[1].starts_with("Track 03"));
}

#[test]
fn finished_files_are_as_readable_as_any_new_file() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("photo.png");
    image::RgbImage::new(8, 8).save(&input).unwrap();
    let spec = JobSpec {
        tool: Tool::ToImage(crate::catalog::ImageFormat::Bmp),
        inputs: vec![input.clone()],
        url: None,
        output: dir.path().join("photo.bmp"),
        options: Default::default(),
    };
    execute(&spec, &Toolbox::default(), &AtomicBool::new(false), |_| {}).unwrap();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&spec.output), mode(&input));
}
