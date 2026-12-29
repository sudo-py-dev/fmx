//! Discovery of the external programs some tools delegate to.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::process::{Pipe, capture_text};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum External {
    Ffmpeg,
    YtDlp,
    Pdftoppm,
    Pdftotext,
    Pdftohtml,
    Pdfunite,
    Pdfseparate,
    Ghostscript,
    Soffice,
    EbookConvert,
    Xorriso,
    MonkeysAudio,
}

impl External {
    pub const ALL: [Self; 12] = [
        Self::Ffmpeg,
        Self::YtDlp,
        Self::Pdftoppm,
        Self::Pdftotext,
        Self::Pdftohtml,
        Self::Pdfunite,
        Self::Pdfseparate,
        Self::Ghostscript,
        Self::Soffice,
        Self::EbookConvert,
        Self::Xorriso,
        Self::MonkeysAudio,
    ];

    /// Executable names to try, most common first.
    fn binaries(self) -> &'static [&'static str] {
        match self {
            Self::Ffmpeg => &["ffmpeg"],
            Self::YtDlp => &["yt-dlp"],
            Self::Pdftoppm => &["pdftoppm"],
            Self::Pdftotext => &["pdftotext"],
            Self::Pdftohtml => &["pdftohtml"],
            Self::Pdfunite => &["pdfunite"],
            Self::Pdfseparate => &["pdfseparate"],
            Self::Ghostscript => &["gs", "gswin64c", "gswin32c"],
            Self::Soffice => &["soffice", "libreoffice"],
            Self::EbookConvert => &["ebook-convert"],
            Self::Xorriso => &["xorriso"],
            Self::MonkeysAudio => &["mac"],
        }
    }

    /// Whether FMX offers installation help for this program on this OS.
    /// Monkey's Audio's linked installer is Windows-only; xorriso targets Unix.
    /// Discovery remains independent so existing command-line ports still work.
    pub fn installation_supported(self) -> bool {
        match self {
            Self::MonkeysAudio => cfg!(target_os = "windows"),
            Self::Xorriso => cfg!(unix),
            _ => true,
        }
    }

    /// Official download or installation documentation for the program.
    pub fn install_url(self) -> &'static str {
        match self {
            Self::Ffmpeg => "https://ffmpeg.org/download.html",
            Self::YtDlp => "https://github.com/yt-dlp/yt-dlp#installation",
            Self::Pdftoppm
            | Self::Pdftotext
            | Self::Pdftohtml
            | Self::Pdfunite
            | Self::Pdfseparate => "https://poppler.freedesktop.org/",
            Self::Ghostscript => "https://ghostscript.com/releases/gsdnld.html",
            Self::Soffice => "https://www.libreoffice.org/download/download-libreoffice/",
            Self::EbookConvert => "https://calibre-ebook.com/download",
            Self::Xorriso => "https://www.gnu.org/software/xorriso/",
            Self::MonkeysAudio => "https://monkeysaudio.com/download.html",
        }
    }

    /// Program name shown to users (not translated).
    pub fn name(self) -> &'static str {
        match self {
            Self::Ffmpeg => "ffmpeg",
            Self::YtDlp => "yt-dlp",
            Self::Pdftoppm
            | Self::Pdftotext
            | Self::Pdftohtml
            | Self::Pdfunite
            | Self::Pdfseparate => "Poppler (poppler-utils)",
            Self::Ghostscript => "Ghostscript",
            Self::Soffice => "LibreOffice",
            Self::EbookConvert => "Calibre",
            Self::Xorriso => "xorriso",
            Self::MonkeysAudio => "Monkey's Audio (mac)",
        }
    }
}

/// Folder beside the executable that release packages fill with ffmpeg,
/// ffprobe and yt-dlp (`tools/bin`, plus `tools/lib` on Linux).
pub const TOOLS_DIR: &str = "tools";

/// Where release packages put FMX's bundled programs: `tools/bin` beside the
/// executable (portable archive, Windows setup, macOS app bundle, snap) or,
/// for the Debian package, `/usr/lib/fmx/bin`. The executable's own folder
/// comes last, for programs a user drops next to a portable copy.
fn bundled_dirs() -> Vec<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let mut dirs: Vec<PathBuf> = exe_dir
        .iter()
        .map(|d| d.join(TOOLS_DIR).join("bin"))
        .collect();
    if cfg!(target_os = "linux") {
        dirs.push(PathBuf::from("/usr/lib/fmx/bin"));
    }
    dirs.extend(exe_dir);
    dirs
}

/// Searches the bundled directories first, then `PATH`, for any of `names`,
/// so a release always runs the exact tools it shipped with.
fn find_program(names: &[&str]) -> Option<PathBuf> {
    let path_dirs = std::env::var_os("PATH")
        // Empty or relative entries mean "the current folder", which may hold
        // downloaded files; only absolute folders are searched.
        .map(|path| {
            std::env::split_paths(&path)
                .filter(|d| d.is_absolute())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let dirs: Vec<PathBuf> = bundled_dirs().into_iter().chain(path_dirs).collect();
    names.iter().find_map(|name| {
        let file = if cfg!(windows) {
            format!("{name}.exe")
        } else {
            (*name).to_owned()
        };
        dirs.iter().map(|dir| dir.join(&file)).find(|p| p.is_file())
    })
}

/// The Document Foundation's Linux packages can install into a versioned
/// /opt/libreoffice... directory without an unversioned command on PATH.
#[cfg(target_os = "linux")]
fn find_linux_libreoffice(usr: &Path, opt: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    let executable = |path: &Path| {
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    for path in [
        usr.join("bin/soffice"),
        usr.join("bin/libreoffice"),
        usr.join("lib/libreoffice/program/soffice"),
    ] {
        if executable(&path) {
            return Some(path);
        }
    }

    std::fs::read_dir(opt)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let suffix = name.to_str()?.strip_prefix("libreoffice")?;
            let version = if suffix.is_empty() {
                Vec::new()
            } else {
                suffix
                    .split('.')
                    .map(|part| {
                        (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
                            .then(|| part.parse::<u64>().ok())
                            .flatten()
                    })
                    .collect::<Option<Vec<_>>>()?
            };
            let path = entry.path().join("program/soffice");
            executable(&path).then_some((version, path))
        })
        .max()
        .map(|(_, path)| path)
}

/// Located external programs plus what the found ffmpeg can encode.
#[derive(Clone, Debug, Default)]
pub struct Toolbox {
    paths: HashMap<External, PathBuf>,
    encoders: HashSet<String>,
}

impl Toolbox {
    /// Finds every external program. For ffmpeg, `ffmpeg_override` (from
    /// Settings) wins, then `FMX_FFMPEG`, then the normal search.
    pub fn detect(ffmpeg_override: Option<&Path>) -> Self {
        let override_path = ffmpeg_override
            .map(Path::to_path_buf)
            .or_else(|| std::env::var_os("FMX_FFMPEG").map(PathBuf::from));
        let paths: HashMap<External, PathBuf> = External::ALL
            .into_iter()
            .filter_map(|ext| {
                let found = match (ext, override_path.as_deref()) {
                    (External::Ffmpeg, Some(path)) => path.is_file().then(|| path.to_path_buf()),
                    #[cfg(target_os = "linux")]
                    (External::Soffice, _) => find_program(ext.binaries())
                        .or_else(|| find_linux_libreoffice(Path::new("/usr"), Path::new("/opt"))),
                    _ => find_program(ext.binaries()),
                };
                found.map(|p| (ext, p))
            })
            .collect();
        let encoders = paths
            .get(&External::Ffmpeg)
            .map(|ffmpeg| list_encoders(ffmpeg, ENCODER_LIST_TIMEOUT))
            .unwrap_or_default();
        Self { paths, encoders }
    }

    /// A toolbox where `program` stands in for ffmpeg.
    #[cfg(all(test, unix))]
    pub fn with_ffmpeg(program: PathBuf) -> Self {
        Self {
            paths: HashMap::from([(External::Ffmpeg, program)]),
            encoders: HashSet::new(),
        }
    }

    /// A toolbox with the given programs, for download and helper tests.
    #[cfg(all(test, target_os = "linux"))]
    pub fn with_programs(programs: impl IntoIterator<Item = (External, PathBuf)>) -> Self {
        Self {
            paths: programs.into_iter().collect(),
            encoders: HashSet::new(),
        }
    }

    pub fn get(&self, ext: External) -> Option<&Path> {
        self.paths.get(&ext).map(PathBuf::as_path)
    }

    pub fn has_encoder(&self, name: &str) -> bool {
        self.encoders.contains(name)
    }

    /// The first missing requirement, if any.
    pub fn missing(&self, needed: &[External]) -> Option<External> {
        needed
            .iter()
            .copied()
            .find(|ext| !self.paths.contains_key(ext))
    }
}

/// The window waits for this list, so a program that hangs is given up on.
const ENCODER_LIST_TIMEOUT: Duration = Duration::from_secs(5);

fn list_encoders(ffmpeg: &Path, timeout: Duration) -> HashSet<String> {
    let args = ["-hide_banner", "-encoders"];
    parse_encoders(&capture_text(ffmpeg, args, Pipe::Stdout, timeout))
}

/// Parses `ffmpeg -encoders`: rows look like ` V....D libx264   description`.
pub fn parse_encoders(text: &str) -> HashSet<String> {
    text.lines()
        .skip_while(|line| !line.trim_start().starts_with("------"))
        .skip(1)
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let flags = parts.next()?;
            let name = parts.next()?;
            (flags.len() == 6).then(|| name.to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_encoder_table() {
        let text = "Encoders:\n V..... = Video\n ------\n V....D libx264              H.264\n A....D aac                  AAC\n";
        let set = parse_encoders(text);
        assert!(set.contains("libx264") && set.contains("aac"));
        assert!(!set.contains("="));
    }

    /// The person can choose any file as ffmpeg, and the window waits for this.
    #[cfg(unix)]
    #[test]
    fn a_program_that_never_ends_does_not_block_the_encoder_list() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("ffmpeg");
        std::fs::write(&program, "#!/bin/sh\nexec sleep 5\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let started = std::time::Instant::now();
        let encoders = list_encoders(&program, Duration::from_millis(100));
        assert!(encoders.is_empty());
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn override_to_missing_file_is_not_found() {
        let tb = Toolbox::detect(Some(Path::new("/definitely/not/here/ffmpeg")));
        assert!(tb.get(External::Ffmpeg).is_none());
        assert_eq!(tb.missing(&[External::Ffmpeg]), Some(External::Ffmpeg));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_debian_libreoffice_layouts_and_prefers_system_command() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let usr = dir.path().join("usr");
        let opt = dir.path().join("opt");
        let install = |path: &Path, mode| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"#!/bin/sh\n").unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        assert_eq!(find_linux_libreoffice(&usr, &opt), None);
        let old = opt.join("libreoffice7.9/program/soffice");
        let new = opt.join("libreoffice7.10/program/soffice");
        install(&old, 0o755);
        install(&new, 0o755);
        install(&opt.join("libreoffice99.0/program/soffice"), 0o644);
        install(&opt.join("libreoffice-backup/program/soffice"), 0o755);
        assert_eq!(find_linux_libreoffice(&usr, &opt), Some(new));
        let system = usr.join("bin/soffice");
        install(&system, 0o755);
        assert_eq!(find_linux_libreoffice(&usr, &opt), Some(system));
    }
}
