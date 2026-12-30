//! The private folder one download writes into, and what is kept of it when
//! the download ends early, so that the next try goes on where it stopped.

use std::collections::HashSet;
use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};

use crate::download::{self, STAGE_PREFIX};
use crate::options::DownloadOptions;

/// No dot in front: hidden files in the folder are made visible.
const LOCK_NAME: &str = "fmx.lock";

pub struct DownloadStage {
    path: PathBuf,
    /// Held while this download runs. The system frees it after a crash too.
    lock: Option<std::fs::File>,
    out: PathBuf,
    archive: String,
    remembered: bool,
}

impl DownloadStage {
    /// Opens the folder an earlier try of the same download left in `out`, or
    /// makes a new one. A second run of a download that is still going gets a
    /// folder of its own.
    pub fn open(out: &Path, url: &str, opts: &DownloadOptions) -> std::io::Result<Self> {
        let key = key(url, opts);
        let usual = out.join(format!("{STAGE_PREFIX}{key}"));
        std::fs::create_dir_all(&usual)?;
        let (path, lock) = match lock(&usual)? {
            Some(lock) => (usual, lock),
            None => {
                let own = tempfile::Builder::new()
                    .prefix(STAGE_PREFIX)
                    .tempdir_in(out)?
                    .keep();
                let file = lock(&own)?.ok_or(std::io::ErrorKind::WouldBlock)?;
                (own, file)
            }
        };
        let remembered = opts.remember_downloads;
        let stage = Self {
            path,
            lock: Some(lock),
            out: out.to_path_buf(),
            archive: if remembered {
                download::archive_name(opts)
            } else {
                download::unfinished_archive_name(&key)
            },
            remembered,
        };
        stage.load_archive()?;
        Ok(stage)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn out(&self) -> &Path {
        &self.out
    }

    /// The list of videos yt-dlp skips in this run.
    pub fn archive(&self) -> PathBuf {
        self.path.join(&self.archive)
    }

    /// Tells yt-dlp what earlier runs finished.
    fn load_archive(&self) -> std::io::Result<()> {
        let saved = self.out.join(&self.archive);
        if !saved.is_file() {
            return Ok(());
        }
        if self.remembered {
            return download::merge_archive(&saved, &self.archive(), |_| true);
        }
        // Without "remember downloads", a file the person deleted is wanted again.
        let there = download::finished_names(&self.out)?;
        download::merge_archive(&saved, &self.archive(), |line| {
            line.split_once(' ')
                .is_some_and(|(_, id)| there.iter().any(|name| download::name_has_id(name, id)))
        })
    }

    /// Notes the videos that reached the destination. Unless the person asked
    /// to remember downloads, the note goes once everything is there.
    pub fn save_archive(&self, complete: bool) -> std::io::Result<()> {
        let saved = self.out.join(&self.archive);
        if complete && !self.remembered {
            return match std::fs::remove_file(&saved) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        download::merge_archive(&self.archive(), &saved, |_| true)
    }

    /// Nothing is left to go on with.
    pub fn remove(mut self) {
        self.discard();
    }

    fn discard(&mut self) {
        // Windows cannot delete a file that is open.
        self.lock = None;
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

impl Drop for DownloadStage {
    /// After a stop or a failure, unfinished pieces stay for the next try.
    fn drop(&mut self) {
        if self.lock.is_some() && !has_pieces(&self.path) {
            self.discard();
        }
    }
}

/// `None` when another run holds the folder.
fn lock(dir: &Path) -> std::io::Result<Option<std::fs::File>> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_NAME))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        // Some network disks have no locks. The run then uses the folder as is.
        Err(std::fs::TryLockError::Error(_)) => Ok(Some(file)),
    }
}

/// Whether `dir` holds more than FMX's own notes. When it cannot be read, it
/// counts as holding something, and is not deleted.
fn has_pieces(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return true;
    };
    entries.into_iter().any(|entry| {
        entry.is_ok_and(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                return has_pieces(&entry.path());
            }
            name != LOCK_NAME && !download::is_archive_name(&name)
        })
    })
}

/// The same for each try of a download. Choices that do not change the file,
/// such as the speed limit, may differ between tries.
fn key(url: &str, opts: &DownloadOptions) -> String {
    let same = DownloadOptions {
        rate_limit_kbps: None,
        concurrent_fragments: 1,
        retries: 0,
        cookies_file: String::new(),
        ..opts.clone()
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    url.trim().hash(&mut hasher);
    format!("{same:?}").hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// The files yt-dlp printed as done, for a run that was stopped: anything else
/// in the folder may be half made.
pub fn printed_files(lines: &[String]) -> HashSet<PathBuf> {
    lines
        .iter()
        .filter_map(|line| download::parse_finished_path(line))
        .collect()
}
