//! `cargo xtask fetch-bundled`: install FMX's pinned FFmpeg and yt-dlp bundle
//! from an FMX release asset. The large programs live in an immutable release
//! of this repository rather than Git history; `vendor-tools` records and
//! verifies the upstream inputs used to maintain that release.

use crate::bundle::{absolute, download, print_tree, safe_member, unxz};
use std::fs::{self, File};
use std::io;
use std::path::Path;

const BUNDLE: &str =
    "https://github.com/sudo-py-dev/fmx/releases/download/tools-ffmpeg-9.1-ytdlp-2026.12.06";

/// (platform, asset name, SHA-256).
const ASSETS: [(&str, &str, &str); 3] = [
    (
        "linux64",
        "fmx-tools-linux64.tar.xz",
        "3cc12ef5a0694658f4442dadc3cf2806518853c8d4192f3cab792105ff8f3d49", // DevSkim: ignore DS173237 because this is a public SHA-256 pin, not a secret.
    ),
    (
        "win64",
        "fmx-tools-win64.zip",
        "34e1809e73442db5e7525c8082337f34491b307919b4f8ebb8b3e354404d8269", // DevSkim: ignore DS173237 because this is a public SHA-256 pin, not a secret.
    ),
    (
        "macos-universal",
        "fmx-tools-macos-universal.tar.xz",
        "4f2cb97136949a2b11432fe0080f59789cdd2aff845c98bdec6906351410997f", // DevSkim: ignore DS173237 because this is a public SHA-256 pin, not a secret.
    ),
];

const USAGE: &str = "Usage: cargo xtask fetch-bundled <tools-dir> [linux64|win64|macos-universal]";

fn detect_platform() -> Result<&'static str, String> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    match (os, arch) {
        ("linux", "x86_64") => Ok("linux64"),
        ("windows", "x86_64") => Ok("win64"),
        ("macos", _) => Ok("macos-universal"),
        _ => Err(format!("unsupported release platform: {os}/{arch}")),
    }
}

fn extract(archive: &Path, name: &str, tools: &Path) -> Result<(), String> {
    if name.ends_with(".zip") {
        let mut zip = zip::ZipArchive::new(File::open(archive).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        for i in 0..zip.len() {
            let file = zip.by_index(i).map_err(|e| e.to_string())?;
            safe_member(&file.name().map_err(|e| e.to_string())?)?;
        }
        zip.extract(tools).map_err(|e| e.to_string())
    } else {
        let tar = unxz(archive)?;
        let mut tar = tar::Archive::new(io::BufReader::new(
            File::open(&tar.0).map_err(|e| e.to_string())?,
        ));
        tar.set_preserve_permissions(true);
        tar.unpack(tools).map_err(|e| e.to_string())
    }
}

pub fn run(args: &[String]) -> Result<u8, String> {
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        println!("{USAGE}");
        return Ok(0);
    }
    let tools = absolute(&args[0]);
    let platform = match args.get(1) {
        Some(p) => p.as_str(),
        None => detect_platform()?,
    };
    let Some((_, name, sha256)) = ASSETS.iter().find(|(p, _, _)| *p == platform) else {
        let known: Vec<_> = ASSETS.iter().map(|a| a.0).collect();
        return Err(format!(
            "unknown platform {platform}; expected one of {}",
            known.join(", ")
        ));
    };
    for sub in ["bin", "lib"] {
        let _ = fs::remove_dir_all(tools.join(sub));
    }
    fs::create_dir_all(&tools).map_err(|e| e.to_string())?;
    let archive = download(&format!("{BUNDLE}/{name}"), Some(sha256))?;
    extract(&archive.0, name, &tools)?;
    print_tree(&tools);
    Ok(0)
}
