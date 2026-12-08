//! `cargo xtask vendor-tools`: build an FMX-owned tool bundle from pinned,
//! checksum-verified upstream files.
//!
//! Layout written to <tools-dir> (FMX looks for it beside its executable, or
//! at /usr/lib/fmx for the Debian package):
//!
//!   bin/ffmpeg, bin/ffprobe, bin/yt-dlp   (.exe on Windows; DLLs sit in bin/)
//!   lib/libav*.so.N                       (Linux only; ffmpeg's RPATH is $ORIGIN/../lib)
//!
//! Linux and Windows use BtbN's shared GPL builds: ffmpeg and ffprobe are tiny
//! launchers over one set of libraries. macOS uses Martin Riedl's static
//! ffmpeg only; FMX reads media info from ffmpeg's own output when ffprobe is
//! absent. yt-dlp is the official standalone binary at a pinned release.

use crate::bundle::{absolute, download, print_tree, unxz, write_exec};
use regex::Regex;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

const BTBN: &str =
    "https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-10-31-12-59";
const BTBN_BUILD: &str = "ffmpeg-n9.0.2-39-g7adfbe40dc";
const RIEDL: &str = "https://ffmpeg.martin-riedl.de/download/macos";
const YTDLP_RELEASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.06";
/// Release tag the bundle workflow publishes (`cargo xtask bundle-tag`).
pub const BUNDLE_TAG: &str = "tools-ffmpeg-9.0.2-ytdlp-2026.12.06";
const FFMPEG_VERSION: &str = "9.0.2";
const YTDLP_VERSION: &str = "2026.12.06";

/// Pinned archives; bump the URL and SHA-256 together when upgrading ffmpeg.
fn btbn_shared(platform: &str) -> Option<(String, &'static str)> {
    let (suffix, sha) = match platform {
        "linux64" => (
            "linux64-gpl-shared-9.0.tar.xz",
            "90a42a7d9689c031beacc3d03b139fd8243351d616988e8a74188df949fe5d08", // DevSkim: ignore DS173237 because this is a public SHA-256 pin, not a secret.
        ),
        "linuxarm64" => (
            "linuxarm64-gpl-shared-9.0.tar.xz",
            "d0a01c8a3c2e31f8613b42c2f7190869e2b87bb3044748702ec4fef71c0bd1b9", // DevSkim: ignore DS173237 because this is a public SHA-256 pin, not a secret.
        ),
        "win64" => (
            "win64-gpl-shared-9.0.zip",
            "1d9823c35c7a7e2f54d1438cf61030d6efabe3278de01c191309d1e828bb74df", // DevSkim: ignore DS173237 because this is a public SHA-256 pin, not a secret.
        ),
        _ => return None,
    };
    Some((format!("{BTBN}/{BTBN_BUILD}-{suffix}"), sha))
}

fn macos_ffmpeg(arch: &str) -> (String, &'static str) {
    match arch {
        "x64" => (
            format!("{RIEDL}/amd64/1789931006_9.0.2/ffmpeg.zip"),
            "7c6b4125b191cbf773832dc51f424cf2b6bb7da43007d1e066f95909e47cacd4", // DevSkim: ignore DS173237 because this is a public SHA-256 pin, not a secret.
        ),
        _ => (
            format!("{RIEDL}/arm64/1789931890_9.0.2/ffmpeg.zip"),
            "c8ed4c4e6978a03c485edbfe4e0a5dc2380f8a30bba5150531b31b094492d924", // DevSkim: ignore DS173237 because this is a public SHA-256 pin, not a secret.
        ),
    }
}

/// (release asset, installed name, SHA-256).
fn ytdlp(platform: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match platform {
        "linux64" => (
            "yt-dlp_linux",
            "yt-dlp",
            "babeaad74de6d6457ea026b3934fff8de57e0d65a353d93895957af07c427046", // DevSkim: ignore DS173237 because this is a public SHA-256 pin, not a secret.
        ),
        "linuxarm64" => (
            "yt-dlp_linux_aarch64",
            "yt-dlp",
            "08f4e51c5b8ed97db1a9ee4b0a30d4865472223f8ebb8684dc343f726e2cac31", // DevSkim: ignore DS173237 because this is a public SHA-256 pin, not a secret.
        ),
        "win64" => (
            "yt-dlp.exe",
            "yt-dlp.exe",
            "ac8abef21e2c2a6a341cff7969b05497aad40390b22beb5ab1bd1cdcf8792df5", // DevSkim: ignore DS173237 because this is a public SHA-256 pin, not a secret.
        ),
        "macos-universal" => (
            "yt-dlp_macos",
            "yt-dlp",
            "4cc85940e10e5d7f8705d1461dba87fda6d9f703fc3ea3de978349c4492c1417", // DevSkim: ignore DS173237 because this is a public SHA-256 pin, not a secret.
        ),
        _ => return None,
    })
}

const PLATFORMS: [&str; 4] = ["linux64", "linuxarm64", "win64", "macos-universal"];

/// Only the launchers FMX runs; ffplay and headers/docs are left out.
fn is_program(name: &str) -> bool {
    matches!(name, "ffmpeg" | "ffprobe" | "ffmpeg.exe" | "ffprobe.exe")
}

const USAGE: &str =
    "Usage: cargo xtask vendor-tools <tools-dir> [linux64|linuxarm64|win64|macos-universal]";

fn detect_platform() -> Result<&'static str, String> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    match os {
        "linux" => Ok(if arch == "aarch64" {
            "linuxarm64"
        } else {
            "linux64"
        }),
        "windows" => Ok("win64"),
        "macos" => Ok("macos-universal"),
        _ => Err(format!("unsupported platform: {os}/{arch}")),
    }
}

fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Directory component right above the file name.
fn parent_name(path: &str) -> &str {
    let mut parts = path.rsplit('/');
    parts.next();
    parts.next().unwrap_or("")
}

fn is_soname(name: &str) -> bool {
    Regex::new(r"^lib\w+\.so\.\d+$").is_ok_and(|r| r.is_match(name))
}

fn is_dll(name: &str) -> bool {
    Regex::new(r"^\w+-\d+\.dll$").is_ok_and(|r| r.is_match(name))
}

/// Joins `link` onto the directory of `from`, folding `.` and `..`.
fn resolve_link(from: &str, link: &str) -> String {
    let base = Path::new(from).parent().unwrap_or(Path::new(""));
    let mut parts: Vec<String> = Vec::new();
    for comp in base.join(link).components() {
        match comp {
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(p) => parts.push(p.to_string_lossy().into_owned()),
            _ => {}
        }
    }
    parts.join("/")
}

/// bin/ffmpeg, bin/ffprobe, and each lib/libX.so.N (symlinks resolved).
fn extract_tar_shared(archive: &Path, tools: &Path) -> Result<(), String> {
    let tar_file = unxz(archive)?;
    let open = || -> Result<tar::Archive<BufReader<File>>, String> {
        Ok(tar::Archive::new(BufReader::new(
            File::open(&tar_file.0).map_err(|e| e.to_string())?,
        )))
    };
    // Pass 1: every entry name, and where each symlink points.
    let mut links: HashMap<String, String> = HashMap::new();
    let mut names: Vec<String> = Vec::new();
    for entry in open()?.entries().map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry
            .path()
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .into_owned();
        if entry.header().entry_type().is_symlink()
            && let Some(target) = entry.link_name().map_err(|e| e.to_string())?
        {
            links.insert(name.clone(), target.to_string_lossy().into_owned());
        }
        names.push(name);
    }
    // Which regular file feeds which installed path.
    let mut wanted: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for name in &names {
        let (parent, file) = (parent_name(name), base_name(name));
        if parent == "bin" && is_program(file) && !links.contains_key(name) {
            wanted
                .entry(name.clone())
                .or_default()
                .push(tools.join("bin").join(file));
        } else if parent == "lib" && is_soname(file) {
            let mut source = name.clone();
            for _ in 0..16 {
                match links.get(&source) {
                    Some(link) => source = resolve_link(&source, link),
                    None => break,
                }
            }
            if links.contains_key(&source) {
                return Err(format!("symlink loop at {name}"));
            }
            wanted
                .entry(source)
                .or_default()
                .push(tools.join("lib").join(file));
        }
    }
    // Pass 2: write each wanted file once, then copy it to its other names.
    for entry in open()?.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry
            .path()
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .into_owned();
        let Some(targets) = wanted.get(&path) else {
            continue;
        };
        if !entry.header().entry_type().is_file() {
            continue;
        }
        write_exec(&mut entry, &targets[0])?;
        for other in &targets[1..] {
            fs::copy(&targets[0], other).map_err(|e| e.to_string())?;
        }
    }
    for target in wanted.values().flatten() {
        if !target.exists() {
            return Err(format!("missing {} after extraction", target.display()));
        }
    }
    Ok(())
}

/// bin/ffmpeg.exe, bin/ffprobe.exe and the DLLs they load.
fn extract_zip_shared(archive: &Path, tools: &Path) -> Result<(), String> {
    let mut zip = zip::ZipArchive::new(File::open(archive).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = file.name().map_err(|e| e.to_string())?.into_owned();
        let (parent, base) = (parent_name(&name), base_name(&name));
        if parent == "bin" && (is_program(base) || is_dll(base)) {
            write_exec(&mut file, &tools.join("bin").join(base))?;
        }
    }
    Ok(())
}

fn fetch_ffmpeg(tools: &Path, platform: &str) -> Result<(), String> {
    if platform == "macos-universal" {
        let mut thin = Vec::new();
        for arch in ["x64", "arm64"] {
            let (url, sha) = macos_ffmpeg(arch);
            let archive = download(&url, Some(sha))?;
            let mut zip = zip::ZipArchive::new(File::open(&archive.0).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            let mut matches: Vec<String> = Vec::new();
            for i in 0..zip.len() {
                let file = zip.by_index(i).map_err(|e| e.to_string())?;
                let n = file.name().map_err(|e| e.to_string())?.into_owned();
                if n.trim_end_matches('/').ends_with("/ffmpeg") || n == "ffmpeg" {
                    matches.push(n);
                }
            }
            if matches.len() != 1 {
                return Err(format!(
                    "expected one ffmpeg binary in {url}, found {matches:?}"
                ));
            }
            let binary = crate::bundle::Temp(
                std::env::temp_dir()
                    .join(format!("fmx-xtask-{}-ffmpeg-{arch}", std::process::id())),
            );
            let mut src = zip.by_name(&matches[0]).map_err(|e| e.to_string())?;
            let mut out = File::create(&binary.0).map_err(|e| e.to_string())?;
            io::copy(&mut src, &mut out).map_err(|e| e.to_string())?;
            thin.push(binary);
        }
        let target = tools.join("bin").join("ffmpeg");
        fs::create_dir_all(target.parent().unwrap_or(tools)).map_err(|e| e.to_string())?;
        let status = Command::new("lipo")
            .arg("-create")
            .arg("-output")
            .arg(&target)
            .args(thin.iter().map(|t| &t.0))
            .status()
            .map_err(|e| format!("lipo is needed on macOS: {e}"))?;
        if !status.success() {
            return Err("lipo failed".to_string());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&target, fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
        return Ok(());
    }
    let (url, sha) =
        btbn_shared(platform).ok_or_else(|| format!("no ffmpeg build for {platform}"))?;
    let archive = download(&url, Some(sha))?;
    if url.ends_with(".zip") {
        extract_zip_shared(&archive.0, tools)
    } else {
        extract_tar_shared(&archive.0, tools)
    }
}

fn fetch_ytdlp(tools: &Path, platform: &str) -> Result<(), String> {
    let (asset, name, sha) = ytdlp(platform).ok_or_else(|| format!("no yt-dlp for {platform}"))?;
    let binary = download(&format!("{YTDLP_RELEASE}/{asset}"), Some(sha))?;
    let mut src = File::open(&binary.0).map_err(|e| e.to_string())?;
    write_exec(&mut src, &tools.join("bin").join(name))
}

fn run_capture(program: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run {}: {e}", program.display()))?;
    if !out.status.success() {
        return Err(format!("{} {args:?} failed", program.display()));
    }
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok(text)
}

/// Run the owned programs before publishing an immutable bundle.
fn validate_bundle(tools: &Path, platform: &str) -> Result<(), String> {
    let suffix = if platform == "win64" { ".exe" } else { "" };
    let bin = tools.join("bin");
    let ffmpeg = run_capture(&bin.join(format!("ffmpeg{suffix}")), &["-version"])?;
    let ffmpeg_line = ffmpeg.lines().next().unwrap_or("").to_string();
    let ytdlp = run_capture(&bin.join(format!("yt-dlp{suffix}")), &["--version"])?;
    let ytdlp_line = ytdlp.trim();
    if !ffmpeg_line.contains(FFMPEG_VERSION) {
        return Err(format!("unexpected FFmpeg version: {ffmpeg_line}"));
    }
    if ytdlp_line != YTDLP_VERSION {
        return Err(format!("unexpected yt-dlp version: {ytdlp_line}"));
    }
    if platform != "macos-universal" {
        run_capture(&bin.join(format!("ffprobe{suffix}")), &["-version"])?;
    }
    println!("Verified {ffmpeg_line}");
    println!("Verified yt-dlp {ytdlp_line}");
    Ok(())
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
    if !PLATFORMS.contains(&platform) {
        return Err(format!(
            "unknown platform {platform}; expected one of {}",
            PLATFORMS.join(", ")
        ));
    }
    // Start clean so a library dropped by a newer build can't linger.
    for sub in ["bin", "lib"] {
        let _ = fs::remove_dir_all(tools.join(sub));
    }
    fetch_ffmpeg(&tools, platform)?;
    fetch_ytdlp(&tools, platform)?;
    validate_bundle(&tools, platform)?;
    print_tree(&tools);
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symlinks_resolve_relative_to_their_directory() {
        assert_eq!(
            resolve_link("ffmpeg/lib/libavcodec.so.62", "libavcodec.so.62.11.100"),
            "ffmpeg/lib/libavcodec.so.62.11.100"
        );
        assert_eq!(
            resolve_link("a/lib/x.so.1", "../other/x.so.1.2"),
            "a/other/x.so.1.2"
        );
    }

    #[test]
    fn library_and_dll_names_match_only_runtime_files() {
        assert!(is_soname("libavcodec.so.62"));
        assert!(!is_soname("libavcodec.so"));
        assert!(!is_soname("libavcodec.so.62.11.100"));
        assert!(is_dll("avcodec-62.dll"));
        assert!(!is_dll("ffmpeg.exe"));
    }

    #[test]
    fn bundle_tag_names_the_pinned_versions() {
        assert!(BUNDLE_TAG.starts_with("tools-"));
        assert!(BUNDLE_TAG.contains(FFMPEG_VERSION) && BUNDLE_TAG.contains(YTDLP_VERSION));
    }

    #[test]
    fn only_the_launchers_are_programs() {
        assert!(is_program("ffmpeg") && is_program("ffprobe.exe"));
        assert!(!is_program("ffplay"));
    }

    #[test]
    fn every_platform_has_pinned_inputs() {
        for p in PLATFORMS {
            assert!(ytdlp(p).is_some(), "{p} yt-dlp");
            if p != "macos-universal" {
                assert!(btbn_shared(p).is_some(), "{p} ffmpeg");
            }
        }
    }

    #[test]
    fn path_helpers_split_like_the_archive_layout() {
        assert_eq!(parent_name("ffmpeg-n9/bin/ffmpeg"), "bin");
        assert_eq!(base_name("ffmpeg-n9/bin/ffmpeg"), "ffmpeg");
    }

    #[test]
    fn tar_extraction_keeps_launchers_and_resolves_library_links() {
        let dir = tempfile::tempdir().expect("tmp");
        let mut builder = tar::Builder::new(Vec::new());
        let mut add_file = |path: &str, data: &[u8]| {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            builder.append_data(&mut h, path, data).expect("append");
        };
        add_file("ff/bin/ffmpeg", b"launcher");
        add_file("ff/bin/ffplay", b"skipped");
        add_file("ff/lib/libav.so.1.2.3", b"library");
        add_file("ff/lib/libav.so.1.2.3.debug", b"ignored");
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_size(0);
        link.set_mode(0o777);
        builder
            .append_link(&mut link, "ff/lib/libav.so.1", "libav.so.1.2.3")
            .expect("link");
        let tar_bytes = builder.into_inner().expect("tar");
        let archive = dir.path().join("a.tar.xz");
        let mut out = fs::File::create(&archive).expect("create");
        lzma_rs::xz_compress(&mut io::Cursor::new(tar_bytes), &mut out).expect("xz");
        drop(out);
        let tools = dir.path().join("tools");
        extract_tar_shared(&archive, &tools).expect("extract");
        assert_eq!(
            fs::read(tools.join("bin/ffmpeg")).expect("ffmpeg"),
            b"launcher"
        );
        assert!(!tools.join("bin/ffplay").exists());
        assert_eq!(
            fs::read(tools.join("lib/libav.so.1")).expect("soname"),
            b"library"
        );
        assert!(!tools.join("lib/libav.so.1.2.3").exists());
    }
}
