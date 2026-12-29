//! Download jobs with a script standing in for yt-dlp.

use super::*;
use crate::externals::External;
use std::os::unix::fs::PermissionsExt as _;

fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn download_spec(out: &Path) -> JobSpec {
    JobSpec {
        tool: Tool::Download,
        inputs: Vec::new(),
        url: Some("https://example.com/watch?v=abc".into()),
        output: out.to_path_buf(),
        options: crate::options::Options::default(),
    }
}

fn run_download_script(script: &str) -> (tempfile::TempDir, Result<(), JobError>) {
    let dir = tempfile::tempdir().unwrap();
    let ytdlp = write_script(dir.path(), "yt-dlp", script);
    let ffmpeg = write_script(dir.path(), "ffmpeg", "exit 0");
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let spec = download_spec(&out);
    let toolbox = Toolbox::with_programs([(External::YtDlp, ytdlp), (External::Ffmpeg, ffmpeg)]);
    let result = execute(&spec, &toolbox, &AtomicBool::new(false), |_| {});
    (dir, result)
}

/// Walks `-o` up to the first directory that already exists. Playlist templates
/// add a folder that is not created until the download starts.
const RESOLVE_OUT: &str = r#"
out=""
prev=""
for arg in "$@"; do
  if [[ $prev == "-o" ]]; then out="$arg"; fi
  prev="$arg"
done
dir="$out"
if [[ ! -d "$dir" ]]; then
  dir=$(dirname "$dir")
fi
while [[ ! -d "$dir" && "$dir" != "/" && "$dir" != "." ]]; do
  dir=$(dirname "$dir")
done
"#;

/// Writes the file named by `-o`, replacing the template with a safe name.
const WRITE_OUTPUT: &str = r#"
out=""
prev=""
for arg in "$@"; do
  if [[ $prev == "-o" ]]; then out="$arg"; fi
  prev="$arg"
done
dir="$out"
if [[ ! -d "$dir" ]]; then
  dir=$(dirname "$dir")
fi
while [[ ! -d "$dir" && "$dir" != "/" && "$dir" != "." ]]; do
  dir=$(dirname "$dir")
done
mkdir -p "$dir"
printf 'video' > "$dir/Clip [abc].mp4"
echo "$dir/Clip [abc].mp4"
echo "FMX|5|5|NA|NA|NA|NA|NA"
"#;

#[test]
fn a_download_that_writes_a_file_is_complete() {
    let (dir, result) = run_download_script(WRITE_OUTPUT);
    result.expect("download");
    assert!(dir.path().join("out/Clip [abc].mp4").is_file());
}

#[test]
fn a_download_that_writes_nothing_is_not_complete() {
    let (_dir, result) = run_download_script("echo '[download] done'; exit 0");
    assert!(matches!(result, Err(JobError::NoOutput)), "{result:?}");
}

#[test]
fn leftover_part_files_are_not_treated_as_finished() {
    let script = format!(
        "{RESOLVE_OUT}
printf 'partial' > \"$dir/Clip [abc].mp4.part\"
exit 0
"
    );
    let (_dir, result) = run_download_script(&script);
    assert!(matches!(result, Err(JobError::NoOutput)), "{result:?}");
}

#[test]
fn preexisting_hidden_files_are_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let ytdlp = write_script(
        dir.path(),
        "yt-dlp",
        &format!(
            "{RESOLVE_OUT}
printf 'video' > \"$dir/Clip [abc].mp4\"
echo \"$dir/Clip [abc].mp4\"
"
        ),
    );
    let ffmpeg = write_script(dir.path(), "ffmpeg", "exit 0");
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join(".user-notes"), b"keep").unwrap();
    let spec = download_spec(&out);
    let toolbox = Toolbox::with_programs([(External::YtDlp, ytdlp), (External::Ffmpeg, ffmpeg)]);
    execute(&spec, &toolbox, &AtomicBool::new(false), |_| {}).expect("download");
    assert_eq!(std::fs::read(out.join(".user-notes")).unwrap(), b"keep");
    assert!(!out.join("_user-notes").exists());
    assert!(out.join("Clip [abc].mp4").is_file());
}

#[test]
fn hidden_download_names_are_made_visible() {
    let script = format!(
        "{RESOLVE_OUT}
printf 'video' > \"$dir/.Secret [abc].mp4\"
echo \"$dir/.Secret [abc].mp4\"
exit 0
"
    );
    let (dir, result) = run_download_script(&script);
    result.expect("download");
    assert!(dir.path().join("out/_Secret [abc].mp4").is_file());
    assert!(!dir.path().join("out/.Secret [abc].mp4").exists());
}

#[test]
fn archive_skip_without_a_file_is_retried_and_then_fails_if_still_missing() {
    let script = format!(
        "{RESOLVE_OUT}
archive=0
for arg in \"$@\"; do
  [[ $arg == --download-archive ]] && archive=1
done
if [[ $archive == 1 ]]; then
  echo \"[download] abc has already been recorded in the archive\"
  exit 0
fi
printf 'video' > \"$dir/Clip [abc].mp4\"
echo \"$dir/Clip [abc].mp4\"
"
    );
    let dir = tempfile::tempdir().unwrap();
    let ytdlp = write_script(dir.path(), "yt-dlp", &script);
    let ffmpeg = write_script(dir.path(), "ffmpeg", "exit 0");
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let mut spec = download_spec(&out);
    spec.options.download.remember_downloads = true;
    let toolbox = Toolbox::with_programs([(External::YtDlp, ytdlp), (External::Ffmpeg, ffmpeg)]);
    execute(&spec, &toolbox, &AtomicBool::new(false), |_| {}).expect("retried download");
    assert!(out.join("Clip [abc].mp4").is_file());
}

#[test]
fn unicode_and_emoji_download_names_are_kept() {
    let script = format!(
        "{RESOLVE_OUT}
printf 'video' > \"$dir/שלום 😀 [abc].mp4\"
echo \"$dir/שלום 😀 [abc].mp4\"
"
    );
    let (dir, result) = run_download_script(&script);
    result.expect("download");
    assert!(dir.path().join("out/שלום 😀 [abc].mp4").is_file());
}

#[test]
fn playlist_files_in_a_dot_prefixed_folder_are_published() {
    let script = format!(
        "{RESOLVE_OUT}
mkdir -p \"$dir/.Mix\"
printf 'video' > \"$dir/.Mix/001 - Clip [abc].mp4\"
echo \"$dir/.Mix/001 - Clip [abc].mp4\"
"
    );
    let dir = tempfile::tempdir().unwrap();
    let ytdlp = write_script(dir.path(), "yt-dlp", &script);
    let ffmpeg = write_script(dir.path(), "ffmpeg", "exit 0");
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let mut spec = download_spec(&out);
    spec.options.download.playlist = true;
    let toolbox = Toolbox::with_programs([(External::YtDlp, ytdlp), (External::Ffmpeg, ffmpeg)]);
    execute(&spec, &toolbox, &AtomicBool::new(false), |_| {}).expect("playlist");
    assert!(out.join(".Mix/001 - Clip [abc].mp4").is_file());
}

#[test]
fn remembered_download_does_not_fetch_an_existing_file_again() {
    let script = format!(
        "{RESOLVE_OUT}
archive=''
prev=''
for arg in \"$@\"; do
  if [[ $prev == --download-archive ]]; then archive=\"$arg\"; fi
  prev=\"$arg\"
done
count=\"$(dirname \"$0\")/runs\"
if [[ -n $archive && -f $archive ]] && grep -qx 'generic abc' \"$archive\"; then
  echo '[download] abc: abc has already been recorded in the archive'
  exit 0
fi
printf 'run\\n' >> \"$count\"
printf 'video' > \"$dir/Clip [abc].mp4\"
if [[ -n $archive ]]; then echo 'generic abc' >> \"$archive\"; fi
echo \"$dir/Clip [abc].mp4\"
"
    );
    let dir = tempfile::tempdir().unwrap();
    let ytdlp = write_script(dir.path(), "yt-dlp", &script);
    let ffmpeg = write_script(dir.path(), "ffmpeg", "exit 0");
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let mut spec = download_spec(&out);
    spec.options.download.remember_downloads = true;
    let toolbox = Toolbox::with_programs([(External::YtDlp, ytdlp), (External::Ffmpeg, ffmpeg)]);
    execute(&spec, &toolbox, &AtomicBool::new(false), |_| {}).expect("first");
    execute(&spec, &toolbox, &AtomicBool::new(false), |_| {}).expect("second");
    let runs = std::fs::read_to_string(dir.path().join("runs")).unwrap();
    assert_eq!(runs.lines().count(), 1, "{runs}");
    assert!(out.join("Clip [abc].mp4").is_file());
}

#[test]
fn failed_playlist_publish_does_not_archive_unpublished_items() {
    let script = format!(
        "{RESOLVE_OUT}
archive=''
prev=''
for arg in \"$@\"; do
  if [[ $prev == --download-archive ]]; then archive=\"$arg\"; fi
  prev=\"$arg\"
done
mkdir -p \"$dir/Mix\"
printf 'video' > \"$dir/Mix/001 - A [aaa].mp4\"
printf 'video' > \"$dir/Mix/002 - B [bbb].mp4\"
if [[ -f \"$(dirname \"$0\")/with-c\" ]]; then
  printf 'video' > \"$dir/Mix/003 - C [ccc].mp4\"
fi
if [[ -n $archive ]]; then
  echo 'generic aaa' >> \"$archive\"
  echo 'generic bbb' >> \"$archive\"
  if [[ -f \"$(dirname \"$0\")/with-c\" ]]; then echo 'generic ccc' >> \"$archive\"; fi
fi
"
    );
    let dir = tempfile::tempdir().unwrap();
    let ytdlp = write_script(dir.path(), "yt-dlp", &script);
    let ffmpeg = write_script(dir.path(), "ffmpeg", "exit 0");
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("Mix"), b"not a folder").unwrap();
    let mut spec = download_spec(&out);
    spec.options.download.playlist = true;
    spec.options.download.remember_downloads = true;
    let toolbox = Toolbox::with_programs([(External::YtDlp, ytdlp), (External::Ffmpeg, ffmpeg)]);
    let failed = execute(&spec, &toolbox, &AtomicBool::new(false), |_| {});
    assert!(failed.is_err(), "{failed:?}");
    let archives: Vec<_> = std::fs::read_dir(&out)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(".fmx-archive-"))
        })
        .collect();
    assert!(archives.is_empty(), "{archives:?}");
    assert!(!out.join("Mix/001 - A [aaa].mp4").exists());

    std::fs::remove_file(out.join("Mix")).unwrap();
    std::fs::write(dir.path().join("with-c"), b"1").unwrap();
    execute(&spec, &toolbox, &AtomicBool::new(false), |_| {}).expect("retry");
    assert!(out.join("Mix/001 - A [aaa].mp4").is_file());
    assert!(out.join("Mix/002 - B [bbb].mp4").is_file());
    assert!(out.join("Mix/003 - C [ccc].mp4").is_file());
}

#[test]
fn playlist_files_in_a_subfolder_count_as_finished() {
    let script = format!(
        "{RESOLVE_OUT}
mkdir -p \"$dir/Mix\"
printf 'video' > \"$dir/Mix/001 - Clip [abc].mp4\"
echo \"$dir/Mix/001 - Clip [abc].mp4\"
"
    );
    let dir = tempfile::tempdir().unwrap();
    let ytdlp = write_script(dir.path(), "yt-dlp", &script);
    let ffmpeg = write_script(dir.path(), "ffmpeg", "exit 0");
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let mut spec = download_spec(&out);
    spec.options.download.playlist = true;
    let toolbox = Toolbox::with_programs([(External::YtDlp, ytdlp), (External::Ffmpeg, ffmpeg)]);
    execute(&spec, &toolbox, &AtomicBool::new(false), |_| {}).expect("playlist");
    assert!(out.join("Mix/001 - Clip [abc].mp4").is_file());
}

#[test]
fn archive_skip_that_still_writes_nothing_is_a_failure() {
    let script = r#"
echo "[download] abc has already been recorded in the archive"
exit 0
"#;
    let dir = tempfile::tempdir().unwrap();
    let ytdlp = write_script(dir.path(), "yt-dlp", script);
    let ffmpeg = write_script(dir.path(), "ffmpeg", "exit 0");
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let mut spec = download_spec(&out);
    spec.options.download.remember_downloads = true;
    let toolbox = Toolbox::with_programs([(External::YtDlp, ytdlp), (External::Ffmpeg, ffmpeg)]);
    let result = execute(&spec, &toolbox, &AtomicBool::new(false), |_| {});
    assert!(matches!(result, Err(JobError::NoOutput)), "{result:?}");
}

fn bundled_download_tools() -> Option<(PathBuf, PathBuf)> {
    let mut roots = Vec::new();
    if let Some(ffmpeg) = std::env::var_os("FMX_FFMPEG") {
        roots.push(PathBuf::from(ffmpeg));
    }
    roots.push(PathBuf::from("target/ci-tools/bin/ffmpeg"));
    for ffmpeg in roots {
        let Some(dir) = ffmpeg.parent() else {
            continue;
        };
        let ytdlp = dir.join("yt-dlp");
        if ffmpeg.is_file() && ytdlp.is_file() {
            return Some((ytdlp, ffmpeg));
        }
    }
    assert!(
        std::env::var_os("FMX_REQUIRE_FFMPEG").is_none(),
        "FMX_REQUIRE_FFMPEG is set but no yt-dlp sits beside a usable ffmpeg"
    );
    None
}

struct TinyHttp {
    url: String,
    stop: std::sync::Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TinyHttp {
    fn serve(name: &str, body: Vec<u8>) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); // DevSkim: ignore DS162092 because this test-only fixture binds a loopback download server.
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut buf = [0u8; 1024];
                        let _ = std::io::Read::read(&mut stream, &mut buf);
                        let header = format!(
                            "HTTP/1.0 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = std::io::Write::write_all(&mut stream, header.as_bytes());
                        let _ = std::io::Write::write_all(&mut stream, &body);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            url: format!("http://127.0.0.1:{port}/{name}"), // DevSkim: ignore DS162092 because this test-only fixture serves the download from loopback.
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for TinyHttp {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn tiny_mp4(ffmpeg: &Path) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clip.mp4");
    let status = std::process::Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=32x32:d=0.2",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::read(path).unwrap()
}

fn real_download(
    url: &str,
    out: &Path,
    ytdlp: PathBuf,
    ffmpeg: PathBuf,
    edit: impl FnOnce(&mut JobSpec),
) -> Result<(), JobError> {
    let mut spec = download_spec(out);
    spec.url = Some(url.to_owned());
    edit(&mut spec);
    let toolbox = Toolbox::with_programs([(External::YtDlp, ytdlp), (External::Ffmpeg, ffmpeg)]);
    execute(&spec, &toolbox, &AtomicBool::new(false), |_| {})
}

#[test]
fn real_ytdlp_download_lands_a_visible_file() {
    let Some((ytdlp, ffmpeg)) = bundled_download_tools() else {
        return;
    };
    let server = TinyHttp::serve("clip.mp4", tiny_mp4(&ffmpeg));
    let dir = tempfile::tempdir().unwrap();
    real_download(&server.url, dir.path(), ytdlp, ffmpeg, |_| {}).expect("download");
    let files: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with(".fmx-archive-"))
        .collect();
    assert!(
        files
            .iter()
            .any(|n| n.ends_with(".mp4") && !n.starts_with('.')),
        "{files:?}"
    );
}

#[test]
fn real_ytdlp_hidden_title_is_made_visible() {
    let Some((ytdlp, ffmpeg)) = bundled_download_tools() else {
        return;
    };
    let server = TinyHttp::serve(".SecretClip.mp4", tiny_mp4(&ffmpeg));
    let dir = tempfile::tempdir().unwrap();
    real_download(&server.url, dir.path(), ytdlp, ffmpeg, |_| {}).expect("download");
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names
            .iter()
            .any(|n| n.starts_with("_SecretClip") || n.contains("SecretClip")),
        "{names:?}"
    );
    assert!(
        names
            .iter()
            .all(|n| !n.starts_with('.') || n.starts_with(".fmx-archive-")),
        "{names:?}"
    );
}

#[test]
fn real_ytdlp_redownload_keeps_the_existing_file() {
    let Some((ytdlp, ffmpeg)) = bundled_download_tools() else {
        return;
    };
    let server = TinyHttp::serve("clip.mp4", tiny_mp4(&ffmpeg));
    let dir = tempfile::tempdir().unwrap();
    real_download(
        &server.url,
        dir.path(),
        ytdlp.clone(),
        ffmpeg.clone(),
        |_| {},
    )
    .expect("first");
    real_download(&server.url, dir.path(), ytdlp, ffmpeg, |_| {}).expect("second");
    let count = std::fs::read_dir(dir.path())
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".mp4")
        })
        .count();
    assert_eq!(count, 1);
}

#[test]
fn real_ytdlp_archive_skip_without_a_file_is_fetched_again() {
    let Some((ytdlp, ffmpeg)) = bundled_download_tools() else {
        return;
    };
    let server = TinyHttp::serve("clip.mp4", tiny_mp4(&ffmpeg));
    let dir = tempfile::tempdir().unwrap();
    real_download(
        &server.url,
        dir.path(),
        ytdlp.clone(),
        ffmpeg.clone(),
        |spec| spec.options.download.remember_downloads = true,
    )
    .expect("first");
    for entry in std::fs::read_dir(dir.path()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("mp4") {
            std::fs::remove_file(path).unwrap();
        }
    }
    real_download(&server.url, dir.path(), ytdlp, ffmpeg, |spec| {
        spec.options.download.remember_downloads = true
    })
    .expect("retry");
    assert!(
        std::fs::read_dir(dir.path()).unwrap().any(|e| e
            .unwrap()
            .path()
            .extension()
            .and_then(|x| x.to_str())
            == Some("mp4"))
    );
}

#[test]
fn real_ytdlp_thumbnail_only_without_a_picture_is_a_failure() {
    let Some((ytdlp, ffmpeg)) = bundled_download_tools() else {
        return;
    };
    let server = TinyHttp::serve("clip.mp4", tiny_mp4(&ffmpeg));
    let dir = tempfile::tempdir().unwrap();
    let result = real_download(&server.url, dir.path(), ytdlp, ffmpeg, |spec| {
        spec.options.download.kind = crate::options::DownloadKind::Thumbnail;
    });
    assert!(
        matches!(
            result,
            Err(JobError::NoOutput) | Err(JobError::DownloadFailed(_))
        ),
        "{result:?}"
    );
}

#[test]
fn real_ytdlp_long_generic_id_still_writes_a_file() {
    let Some((ytdlp, ffmpeg)) = bundled_download_tools() else {
        return;
    };
    let long = format!("{}.mp4", "A".repeat(180));
    let server = TinyHttp::serve(&long, tiny_mp4(&ffmpeg));
    let dir = tempfile::tempdir().unwrap();
    real_download(&server.url, dir.path(), ytdlp, ffmpeg, |_| {}).expect("download");
    assert!(
        std::fs::read_dir(dir.path())
            .unwrap()
            .any(|e| e.unwrap().path().is_file())
    );
}
