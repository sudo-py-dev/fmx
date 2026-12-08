//! Shared helpers for building and installing the tool bundle.

use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A temporary file that is deleted when dropped.
pub struct Temp(pub PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn temp_path(label: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    std::env::temp_dir().join(format!("fmx-xtask-{}-{nanos}-{label}", std::process::id()))
}

/// Downloads `url` to a temporary file and checks its SHA-256 when given.
pub fn download(url: &str, sha256: Option<&str>) -> Result<Temp, String> {
    println!("Downloading {url}");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(600)))
        .build()
        .into();
    let response = agent
        .get(url)
        .header("User-Agent", "fmx-packaging")
        .call()
        .map_err(|e| format!("download of {url} failed: {e}"))?;
    let temp = Temp(temp_path("download"));
    let mut out = File::create(&temp.0).map_err(|e| e.to_string())?;
    let mut reader = response.into_body().into_reader();
    let mut digest = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("reading {url}: {e}"))?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
    }
    out.flush().map_err(|e| e.to_string())?;
    let got = hex(&digest.finalize());
    if let Some(want) = sha256
        && got != want
    {
        return Err(format!("digest mismatch for {url}: got {got}, want {want}"));
    }
    Ok(temp)
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// SHA-256 of a file, as lowercase hex.
pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut digest = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
    }
    Ok(hex(&digest.finalize()))
}

/// Writes `src` to `target` (creating parents) and marks it executable.
pub fn write_exec(src: &mut dyn Read, target: &Path) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut out = File::create(target).map_err(|e| e.to_string())?;
    io::copy(src, &mut out).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(target, fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Decompresses an `.xz` file into a new temporary file.
pub fn unxz(archive: &Path) -> Result<Temp, String> {
    let temp = Temp(temp_path("tar"));
    let mut input = io::BufReader::new(File::open(archive).map_err(|e| e.to_string())?);
    let mut out = io::BufWriter::new(File::create(&temp.0).map_err(|e| e.to_string())?);
    lzma_rs::xz_decompress(&mut input, &mut out).map_err(|e| format!("xz: {e}"))?;
    out.flush().map_err(|e| e.to_string())?;
    Ok(temp)
}

/// Rejects zip member names that are absolute or climb out of the target.
pub fn safe_member(name: &str) -> Result<(), String> {
    let normal = name.replace('\\', "/");
    if name.starts_with(['/', '\\']) || normal.split('/').any(|p| p == "..") {
        return Err(format!("unsafe path in FMX tool bundle: {name}"));
    }
    Ok(())
}

/// Lists every installed file with its size, like the old packaging scripts.
pub fn print_tree(tools: &Path) {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(read) = fs::read_dir(dir) else { return };
        let mut entries: Vec<_> = read.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(tools, &mut files);
    for path in files {
        let size = fs::metadata(&path).map_or(0, |m| m.len());
        let rel = path.strip_prefix(tools).unwrap_or(&path);
        #[allow(clippy::cast_precision_loss)]
        let mb = size as f64 / 1e6;
        println!("  {mb:7.1} MB  {}", rel.display());
    }
}

pub fn absolute(path: &str) -> PathBuf {
    let p = PathBuf::from(path);
    if p.is_absolute() {
        p
    } else {
        std::env::current_dir().unwrap_or_default().join(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_zip_members() {
        assert!(safe_member("bin/ffmpeg").is_ok());
        assert!(safe_member("/etc/passwd").is_err());
        assert!(safe_member("\\evil").is_err());
        assert!(safe_member("a/../b").is_err());
        assert!(safe_member("a\\..\\b").is_err());
    }

    #[test]
    fn hex_is_lowercase_and_padded() {
        assert_eq!(hex(&[0, 15, 255]), "000fff");
    }
}
