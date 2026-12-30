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

/// Everything in `dir`, folders included.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn script_job(script: &str) -> (tempfile::TempDir, JobSpec, Toolbox) {
    let dir = tempfile::tempdir().unwrap();
    let ytdlp = write_script(dir.path(), "yt-dlp", script);
    let ffmpeg = write_script(dir.path(), "ffmpeg", "exit 0");
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let toolbox = Toolbox::with_programs([(External::YtDlp, ytdlp), (External::Ffmpeg, ffmpeg)]);
    let spec = download_spec(&out);
    (dir, spec, toolbox)
}

fn run_and_stop(spec: &JobSpec, toolbox: &Toolbox, ready: &Path) -> Result<(), JobError> {
    let cancel = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let start = Instant::now();
            while !ready.exists() && start.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(10));
            }
            cancel.store(true, Ordering::Relaxed);
        });
        execute(spec, toolbox, &cancel, |_| {})
    })
}

#[test]
fn a_stopped_download_goes_on_where_it_stopped() {
    let (dir, mut spec, toolbox) = script_job(&format!(
        "{RESOLVE_OUT}
part=\"$dir/Clip [abc].mp4.part\"
if [[ -f $part ]]; then
  printf 'second' >> \"$part\"
  mv \"$part\" \"$dir/Clip [abc].mp4\"
  echo \"$dir/Clip [abc].mp4\"
  exit 0
fi
printf 'first ' > \"$part\"
printf 'half' > \"$dir/Other [def].temp.mp4\"
printf 'half' > \"$dir/Sound [ghi].m4a\"
touch \"$(dirname \"$0\")/ready\"
exec sleep 30
"
    ));
    let out = dir.path().join("out");
    let stopped = run_and_stop(&spec, &toolbox, &dir.path().join("ready"));
    assert!(stopped.is_err_and(|e| e.is_cancelled()));
    // Nothing half made is passed off as finished.
    let left = names(&out);
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].starts_with(download::STAGE_PREFIX), "{left:?}");

    // A new speed limit is no reason to start again.
    spec.options.download.rate_limit_kbps = Some(500);
    execute(&spec, &toolbox, &AtomicBool::new(false), |_| {}).expect("second try");
    assert_eq!(
        std::fs::read(out.join("Clip [abc].mp4")).unwrap(),
        b"first second"
    );
    assert!(
        !names(&out)
            .iter()
            .any(|n| n.starts_with(download::STAGE_PREFIX))
    );
}

/// A playlist of two videos, and a third that fails while `broken` exists.
/// Notes each video it fetches in `fetched`.
const PLAYLIST: &str = r#"
here=$(dirname "$0"); archive=''; out=''; prev=''
for arg in "$@"; do
  [[ $prev == --download-archive ]] && archive="$arg"
  [[ $prev == -o && -z $out ]] && out="$arg"
  prev="$arg"
done
dir="$(dirname "$(dirname "$out")")/Mix"; mkdir -p "$dir"
for id in aaa bbb ccc; do
  if [[ -f $archive ]] && grep -qx "generic $id" "$archive"; then
    echo "[download] $id: $id has already been recorded in the archive"; continue
  fi
  [[ $id == ccc && -f $here/broken ]] && continue
  echo "$id" >> "$here/fetched"
  echo video > "$dir/$id [$id].mp4"; echo "$dir/$id [$id].mp4"
  [[ -n $archive ]] && echo "generic $id" >> "$archive"
done
[[ -f $here/broken ]] && { echo "ERROR: private video" >&2; exit 1; }
exit 0
"#;

#[test]
fn a_playlist_with_a_failed_video_fetches_only_what_is_missing() {
    for remember in [false, true] {
        let (dir, mut spec, toolbox) = script_job(PLAYLIST);
        spec.options.download.playlist = true;
        spec.options.download.remember_downloads = remember;
        let (out, broken) = (dir.path().join("out"), dir.path().join("broken"));
        let fetched = || std::fs::read_to_string(dir.path().join("fetched")).unwrap();
        std::fs::write(&broken, "").unwrap();
        for _ in 0..2 {
            let result = execute(&spec, &toolbox, &AtomicBool::new(false), |_| {});
            assert!(
                matches!(result, Err(JobError::DownloadFailed(_))),
                "{result:?}"
            );
            assert_eq!(fetched(), "aaa\nbbb\n", "remember: {remember}");
        }
        assert!(
            !names(&out)
                .iter()
                .any(|n| n.starts_with(download::STAGE_PREFIX))
        );

        // A file the person deleted comes back, unless they asked to remember.
        std::fs::remove_file(out.join("Mix/aaa [aaa].mp4")).unwrap();
        std::fs::remove_file(&broken).unwrap();
        execute(&spec, &toolbox, &AtomicBool::new(false), |_| {}).expect("all there");
        let last = if remember { "ccc\n" } else { "aaa\nccc\n" };
        assert_eq!(fetched(), format!("aaa\nbbb\n{last}"));
        // Only "remember downloads" leaves a list behind.
        assert_eq!(
            names(&out).len(),
            if remember { 2 } else { 1 },
            "{:?}",
            names(&out)
        );
    }
}

#[test]
fn two_runs_of_one_download_do_not_share_a_folder() {
    let dir = tempfile::tempdir().unwrap();
    let opts = crate::options::DownloadOptions::default();
    let open = || DownloadStage::open(dir.path(), "https://example.com/v", &opts).unwrap();
    let (first, second) = (open(), open());
    assert_ne!(first.path(), second.path());
    std::fs::write(first.path().join("clip.mp4.part"), "half").unwrap();
    let kept = first.path().to_path_buf();
    drop((first, second));
    assert_eq!(names(dir.path()).len(), 1);
    assert_eq!(open().path(), kept);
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
    /// How many requests came in.
    asked: std::sync::Arc<std::sync::atomic::AtomicUsize>,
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
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = asked.clone();
        let thread = std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut buf = [0u8; 1024];
                        let _ = std::io::Read::read(&mut stream, &mut buf);
                        count.fetch_add(1, Ordering::Relaxed);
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
            asked,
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
fn real_ytdlp_remembers_a_file_that_is_still_there() {
    let Some((ytdlp, ffmpeg)) = bundled_download_tools() else {
        return;
    };
    let server = TinyHttp::serve("clip.mp4", tiny_mp4(&ffmpeg));
    let dir = tempfile::tempdir().unwrap();
    let asked = || server.asked.swap(0, Ordering::Relaxed);
    let again = || {
        real_download(
            &server.url,
            dir.path(),
            ytdlp.clone(),
            ffmpeg.clone(),
            |spec| {
                spec.options.download.remember_downloads = true;
            },
        )
        .expect("download");
        asked()
    };
    let first = again();
    let second = again();
    // Looking at the link still takes requests, but the file is not fetched.
    assert!(second < first, "first {first}, second {second}");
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
