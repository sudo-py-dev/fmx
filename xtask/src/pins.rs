//! `cargo xtask update-pins` and `cargo xtask pin-bundle`: keep the pinned
//! yt-dlp and FFmpeg inputs current without publishing anything.
//!
//! `update-pins` only edits `xtask/src/vendor.rs` in the working tree. A person reviews the
//! resulting pull request and runs the bundle workflow; `pin-bundle` then
//! records the published archives in `xtask/src/fetch.rs`.

use crate::bundle::{download, sha256_file};
use regex::Regex;
use serde_json::Value;
use std::fs;
use std::time::Duration;

const YTDLP_API: &str = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";
const BTBN_API: &str = "https://api.github.com/repos/BtbN/FFmpeg-Builds/releases?per_page=100";
const RIEDL_HISTORY: &str = "https://ffmpeg.martin-riedl.de/info/history/macos";
const RIEDL_DOWNLOAD: &str = "https://ffmpeg.martin-riedl.de/download/macos";
const OWN_RELEASE_API: &str = "https://api.github.com/repos/sudo-py-dev/fmx/releases/tags";
const YTDLP_ASSETS: [&str; 4] = [
    "yt-dlp_linux",
    "yt-dlp_linux_aarch64",
    "yt-dlp.exe",
    "yt-dlp_macos",
];
const BTBN_PLATFORMS: [&str; 3] = ["linux64", "linuxarm64", "win64"];

fn http_get(url: &str) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut request = agent
        .get(url)
        .header("User-Agent", "fmx-packaging")
        .header("Accept", "application/vnd.github+json");
    if let Ok(token) = std::env::var("GITHUB_TOKEN")
        && url.starts_with("https://api.github.com/")
    {
        request = request.header("Authorization", &format!("Bearer {token}"));
    }
    let mut response = request.call().map_err(|e| format!("GET {url}: {e}"))?;
    let status = response.status().as_u16();
    if status == 404 {
        return Err("404".into());
    }
    if status != 200 {
        return Err(format!("GET {url}: HTTP {status}"));
    }
    response
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("reading {url}: {e}"))
}

fn http_json(url: &str) -> Result<Value, String> {
    serde_json::from_str(&http_get(url)?).map_err(|e| format!("bad JSON from {url}: {e}"))
}

/// The SHA-256 GitHub reports for a release asset.
fn asset_digest(asset: &Value) -> Option<String> {
    let digest = asset.get("digest")?.as_str()?.strip_prefix("sha256:")?;
    (digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| digest.to_ascii_lowercase())
}

fn asset_named(release: &Value, name: &str) -> Option<String> {
    release
        .get("assets")?
        .as_array()?
        .iter()
        .find(|a| a.get("name").and_then(Value::as_str) == Some(name))
        .and_then(asset_digest)
}

struct Ytdlp {
    version: String,
    shas: Vec<(&'static str, String)>,
}

fn parse_ytdlp(release: &Value) -> Result<Ytdlp, String> {
    if release.get("prerelease").and_then(Value::as_bool) == Some(true) {
        return Err("latest yt-dlp release is a prerelease".into());
    }
    let version = release
        .get("tag_name")
        .and_then(Value::as_str)
        .filter(|t| Regex::new(r"^\d{4}\.\d{2}\.\d{2}(\.\d+)?$").is_ok_and(|r| r.is_match(t)))
        .ok_or("unexpected yt-dlp tag")?
        .to_string();
    let mut shas = Vec::new();
    for name in YTDLP_ASSETS {
        let sha = asset_named(release, name).ok_or(format!("no digest for {name}"))?;
        shas.push((name, sha));
    }
    Ok(Ytdlp { version, shas })
}

struct Btbn {
    tag: String,
    build: String,
    version: String,
    shas: Vec<(&'static str, String)>,
}

/// Newest autobuild that carries every shared GPL archive for `branch`
/// (for example "9.0"). Releases are listed newest first.
fn parse_btbn(releases: &Value, branch: &str) -> Option<Btbn> {
    let pattern = format!(
        r"^ffmpeg-(n(\d+\.\d+(?:\.\d+)?)(?:-\d+-g[0-9a-f]+)?)-linux64-gpl-shared-{}\.tar\.xz$",
        regex::escape(branch)
    );
    let re = Regex::new(&pattern).ok()?;
    for release in releases.as_array()? {
        let tag = release.get("tag_name")?.as_str()?;
        if !tag.starts_with("autobuild-") {
            continue;
        }
        let names: Vec<&str> = release
            .get("assets")?
            .as_array()?
            .iter()
            .filter_map(|a| a.get("name")?.as_str())
            .collect();
        let Some(caps) = names.iter().find_map(|n| re.captures(n)) else {
            continue;
        };
        let build = format!("ffmpeg-{}", &caps[1]);
        let mut shas = Vec::new();
        for platform in BTBN_PLATFORMS {
            let ext = if platform == "win64" { "zip" } else { "tar.xz" };
            let name = format!("{build}-{platform}-gpl-shared-{branch}.{ext}");
            match asset_named(release, &name) {
                Some(sha) => shas.push((platform, sha)),
                None => break,
            }
        }
        if shas.len() == BTBN_PLATFORMS.len() {
            return Some(Btbn {
                tag: tag.to_string(),
                build,
                version: caps[2].to_string(),
                shas,
            });
        }
    }
    None
}

/// The download id (`<number>_<version>`) of an exact macOS FFmpeg release.
fn riedl_id(history_html: &str, arch: &str, version: &str) -> Option<String> {
    let pattern = format!(
        r#"/info/detail/macos/{arch}/(\d+_{})["/]"#,
        regex::escape(version)
    );
    Regex::new(&pattern)
        .ok()?
        .captures(history_html)
        .map(|c| c[1].to_string())
}

fn replace_one(text: &str, pattern: &str, replacement: &str) -> Result<String, String> {
    let re = Regex::new(pattern).map_err(|e| e.to_string())?;
    if !re.is_match(text) {
        return Err(format!("pattern not found in source: {pattern}"));
    }
    Ok(re.replacen(text, 1, replacement).into_owned())
}

fn set_const(text: &str, name: &str, value: &str) -> Result<String, String> {
    replace_one(
        text,
        &format!(r#"(const {name}: &str = )"[^"]*";"#),
        &format!(r#"${{1}}"{value}";"#),
    )
}

fn set_ytdlp(text: &str, y: &Ytdlp) -> Result<String, String> {
    let mut out = set_const(
        text,
        "YTDLP_RELEASE",
        &format!(
            "https://github.com/yt-dlp/yt-dlp/releases/download/{}",
            y.version
        ),
    )?;
    out = set_const(&out, "YTDLP_VERSION", &y.version)?;
    for (asset, sha) in &y.shas {
        out = replace_one(
            &out,
            &format!(
                r#"("{}",\n\s*"[^"]*",\n\s*")[0-9a-f]{{64}}"#,
                regex::escape(asset)
            ),
            &format!("${{1}}{sha}"),
        )?;
    }
    Ok(out)
}

fn set_btbn(text: &str, b: &Btbn, branch: &str) -> Result<String, String> {
    let mut out = replace_one(
        text,
        r#"(const BTBN: &str =\s*"https://github.com/BtbN/FFmpeg-Builds/releases/download/)[^"]*";"#,
        &format!(r#"${{1}}{}";"#, b.tag),
    )?;
    out = set_const(&out, "BTBN_BUILD", &b.build)?;
    out = set_const(&out, "FFMPEG_VERSION", &b.version)?;
    for (platform, sha) in &b.shas {
        let ext = if *platform == "win64" {
            "zip"
        } else {
            "tar.xz"
        };
        out = replace_one(
            &out,
            &format!(
                r#"("{platform}-gpl-shared-{}\.{}",\n\s*")[0-9a-f]{{64}}"#,
                regex::escape(branch),
                regex::escape(ext)
            ),
            &format!("${{1}}{sha}"),
        )?;
    }
    Ok(out)
}

fn set_macos(text: &str, arch: &str, id: &str, sha: &str) -> Result<String, String> {
    replace_one(
        text,
        &format!(r#"(RIEDL\}}/{arch}/)[^/]*(/ffmpeg\.zip"\),\n\s*")[0-9a-f]{{64}}"#),
        &format!("${{1}}{id}${{2}}{sha}"),
    )
}

fn const_value(text: &str, name: &str) -> Result<String, String> {
    Regex::new(&format!(r#"const {name}: &str = "([^"]*)";"#))
        .map_err(|e| e.to_string())?
        .captures(text)
        .map(|c| c[1].to_string())
        .ok_or(format!("{name} not found"))
}

fn bundle_tag(ffmpeg: &str, ytdlp: &str, revision: u32) -> String {
    let base = format!("tools-ffmpeg-{ffmpeg}-ytdlp-{ytdlp}");
    if revision <= 1 {
        base
    } else {
        format!("{base}-r{revision}")
    }
}

fn release_exists(tag: &str) -> Result<bool, String> {
    match http_get(&format!("{OWN_RELEASE_API}/{tag}")) {
        Ok(_) => Ok(true),
        Err(e) if e == "404" => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn update(args: &[String]) -> Result<u8, String> {
    let summary_path = match args {
        [] => None,
        [flag, path] if flag == "--summary" => Some(path.clone()),
        _ => return Err("Usage: cargo xtask update-pins [--summary file]".into()),
    };
    let root = crate::repo_root();
    let vendor_path = root.join("xtask/src/vendor.rs");
    let original = fs::read_to_string(&vendor_path).map_err(|e| e.to_string())?;
    let mut text = original.clone();
    let mut notes: Vec<String> = Vec::new();

    let old_yt = const_value(&text, "YTDLP_VERSION")?;
    let old_ff = const_value(&text, "FFMPEG_VERSION")?;
    let old_build = const_value(&text, "BTBN_BUILD")?;

    let yt = parse_ytdlp(&http_json(YTDLP_API)?)?;
    text = set_ytdlp(&text, &yt)?;
    if yt.version != old_yt {
        notes.push(format!("- yt-dlp {old_yt} -> {}", yt.version));
    }

    // Stay on the pinned FFmpeg release line (for example 9.0.x); a new line
    // such as 9.1 is a deliberate change made by hand.
    let branch = old_ff.split('.').take(2).collect::<Vec<_>>().join(".");
    let releases = http_json(BTBN_API)?;
    match parse_btbn(&releases, &branch) {
        None => notes.push(format!(
            "- FFmpeg: no complete {branch} autobuild found; kept {old_build}"
        )),
        Some(b) if b.build == old_build => {}
        Some(b) => {
            let mut candidate = set_btbn(&text, &b, &branch)?;
            let mut macos_ok = true;
            if b.version != old_ff {
                // macOS comes from a different builder; it must offer the same version.
                for (arch, key) in [("amd64", "x64"), ("arm64", "arm64")] {
                    let _ = key;
                    let html = http_get(&format!("{RIEDL_HISTORY}/{arch}/release"))?;
                    match riedl_id(&html, arch, &b.version) {
                        Some(id) => {
                            let file = download(
                                &format!("{RIEDL_DOWNLOAD}/{arch}/{id}/ffmpeg.zip"),
                                None,
                            )?;
                            let sha = sha256_file(&file.0)?;
                            candidate = set_macos(&candidate, arch, &id, &sha)?;
                        }
                        None => macos_ok = false,
                    }
                }
            }
            if macos_ok {
                text = candidate;
                notes.push(format!(
                    "- FFmpeg {old_build} -> {} (BtbN {})",
                    b.build, b.tag
                ));
                if b.version != old_ff {
                    notes.push(format!(
                        "- macOS FFmpeg moved to {} (martin-riedl.de)",
                        b.version
                    ));
                }
            } else {
                notes.push(format!(
                    "- FFmpeg {} is out for Linux and Windows but not yet for macOS; kept {old_build}",
                    b.version
                ));
            }
        }
    }

    if text == original {
        println!("Pins are up to date.");
        for note in &notes {
            println!("{note}");
        }
        return Ok(0);
    }
    let new_yt = const_value(&text, "YTDLP_VERSION")?;
    let new_ff = const_value(&text, "FFMPEG_VERSION")?;
    let mut revision = 1;
    let mut tag = bundle_tag(&new_ff, &new_yt, revision);
    while release_exists(&tag)? {
        revision += 1;
        tag = bundle_tag(&new_ff, &new_yt, revision);
    }
    text = set_const(&text, "BUNDLE_TAG", &tag)?;
    fs::write(&vendor_path, &text).map_err(|e| e.to_string())?;
    notes.push(format!("- Bundle tag for the new release: `{tag}`"));
    let summary = notes.join("\n");
    println!("{summary}");
    if let Some(path) = summary_path {
        fs::write(path, format!("{summary}\n")).map_err(|e| e.to_string())?;
    }
    Ok(0)
}

fn set_bundle_pins(text: &str, tag: &str, sums: &str) -> Result<String, String> {
    let mut out = replace_one(
        text,
        r#"(releases/download/)tools-[^"]*""#,
        &format!(r#"${{1}}{tag}""#),
    )?;
    for name in [
        "fmx-tools-linux64.tar.xz",
        "fmx-tools-win64.zip",
        "fmx-tools-macos-universal.tar.xz",
    ] {
        let sha = sums
            .lines()
            .filter_map(|l| l.split_once(char::is_whitespace))
            .find(|(_, file)| file.trim().trim_start_matches('*').rsplit('/').next() == Some(name))
            .map(|(sha, _)| sha.to_string())
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or(format!("no checksum for {name}"))?;
        out = replace_one(
            &out,
            &format!(r#"("{}",\n\s*")[0-9a-f]{{64}}"#, regex::escape(name)),
            &format!("${{1}}{sha}"),
        )?;
    }
    Ok(out)
}

pub fn pin_bundle(args: &[String]) -> Result<u8, String> {
    let [tag, sums_path] = args else {
        return Err("Usage: cargo xtask pin-bundle <tag> <SHA256SUMS>".into());
    };
    if !Regex::new(r"^tools-[A-Za-z0-9._-]+$").is_ok_and(|r| r.is_match(tag)) {
        return Err(format!("unexpected bundle tag: {tag}"));
    }
    let path = crate::repo_root().join("xtask/src/fetch.rs");
    let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let sums = fs::read_to_string(sums_path).map_err(|e| e.to_string())?;
    fs::write(&path, set_bundle_pins(&text, tag, &sums)?).map_err(|e| e.to_string())?;
    println!("fetch.rs now points at {tag}");
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const VENDOR: &str = include_str!("vendor.rs");
    const FETCH: &str = include_str!("fetch.rs");

    fn digest(c: char) -> String {
        format!("sha256:{}", c.to_string().repeat(64))
    }

    #[test]
    fn ytdlp_pins_are_rewritten_in_place() {
        let assets: Vec<Value> = YTDLP_ASSETS
            .iter()
            .map(|n| json!({"name": n, "digest": digest('a')}))
            .collect();
        let release = json!({"tag_name": "2099.01.02", "prerelease": false, "assets": assets});
        let y = parse_ytdlp(&release).unwrap();
        let out = set_ytdlp(VENDOR, &y).unwrap();
        assert_eq!(const_value(&out, "YTDLP_VERSION").unwrap(), "2099.01.02");
        assert!(out.contains("releases/download/2099.01.02\""));
        assert_eq!(out.matches(&"a".repeat(64)).count(), 4);
        assert_eq!(out.lines().count(), VENDOR.lines().count());
    }

    #[test]
    fn prerelease_and_missing_digests_are_refused() {
        let pre = json!({"tag_name": "2099.01.02", "prerelease": true, "assets": []});
        assert!(parse_ytdlp(&pre).is_err());
        let none = json!({"tag_name": "2099.01.02", "assets": []});
        assert!(parse_ytdlp(&none).is_err());
    }

    fn btbn_release(tag: &str, build: &str, branch: &str, complete: bool) -> Value {
        let mut names = vec![
            format!("{build}-linux64-gpl-shared-{branch}.tar.xz"),
            format!("{build}-linuxarm64-gpl-shared-{branch}.tar.xz"),
        ];
        if complete {
            names.push(format!("{build}-win64-gpl-shared-{branch}.zip"));
        }
        let assets: Vec<Value> = names
            .iter()
            .map(|n| json!({"name": n, "digest": digest('b')}))
            .collect();
        json!({"tag_name": tag, "assets": assets})
    }

    #[test]
    fn newest_complete_autobuild_on_the_branch_wins() {
        let releases = json!([
            {"tag_name": "latest", "assets": []},
            btbn_release("autobuild-2099-01-02-00-00", "ffmpeg-n9.1-5-gabc123", "9.1", true),
            btbn_release("autobuild-2099-01-01-00-00", "ffmpeg-n9.0.3-12-gdef456", "9.0", false),
            btbn_release("autobuild-2098-12-01-00-00", "ffmpeg-n9.0.2-39-g7adfbe40dc", "9.0", true),
        ]);
        let b = parse_btbn(&releases, "9.0").unwrap();
        assert_eq!(b.tag, "autobuild-2098-12-01-00-00");
        assert_eq!(b.version, "9.0.2");
        let out = set_btbn(VENDOR, &b, "9.0").unwrap();
        assert_eq!(out.matches(&"b".repeat(64)).count(), 3);
        assert_eq!(out.lines().count(), VENDOR.lines().count());
        assert!(parse_btbn(&releases, "8.1").is_none());
    }

    #[test]
    fn macos_pins_follow_the_exact_version() {
        let html = r#"<a href="/info/detail/macos/arm64/1795207104_9.1">9.1</a>
            <a href="/info/detail/macos/arm64/1789931890_9.0.2">9.0.2</a>
            <a href="/info/detail/macos/arm64/1785863997_9.0">9.0</a>"#;
        assert_eq!(riedl_id(html, "arm64", "9.0").unwrap(), "1785863997_9.0");
        assert_eq!(
            riedl_id(html, "arm64", "9.0.2").unwrap(),
            "1789931890_9.0.2"
        );
        assert!(riedl_id(html, "arm64", "9.0.3").is_none());
        let out = set_macos(VENDOR, "arm64", "1_9.0.3", &"c".repeat(64)).unwrap();
        assert!(out.contains("/arm64/1_9.0.3/ffmpeg.zip"));
        assert!(out.contains(&"c".repeat(64)));
    }

    #[test]
    fn bundle_tags_never_reuse_a_name() {
        assert_eq!(
            bundle_tag("9.0.2", "2026.12.06", 1),
            "tools-ffmpeg-9.0.2-ytdlp-2026.12.06"
        );
        assert_eq!(
            bundle_tag("9.0.2", "2026.12.06", 2),
            "tools-ffmpeg-9.0.2-ytdlp-2026.12.06-r2"
        );
    }

    #[test]
    fn published_bundle_hashes_land_in_fetch_rs() {
        let sums = format!(
            "{a}  dist/fmx-tools-linux64.tar.xz\n{b}  dist/fmx-tools-macos-universal.tar.xz\n{c}  dist/fmx-tools-win64.zip\n",
            a = "1".repeat(64),
            b = "2".repeat(64),
            c = "3".repeat(64)
        );
        let out = set_bundle_pins(FETCH, "tools-new", &sums).unwrap();
        assert!(out.contains("releases/download/tools-new\""));
        for d in ["1", "2", "3"] {
            assert_eq!(out.matches(&d.repeat(64)).count(), 1);
        }
        assert!(set_bundle_pins(FETCH, "tools-new", "").is_err());
    }
}
