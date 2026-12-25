//! Opening files, folders and web pages in other programs.
use super::*;

pub(super) fn opener() -> &'static str {
    if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    }
}

/// Opens a file with its default application.
pub(super) fn open_path(path: &Path) {
    if let Err(e) = spawn_detached(opener(), [path]) {
        tracing::warn!(error = %e, "could not open file");
    }
}

/// Opens a web page in the default browser.
pub(super) fn open_url(url: &str) {
    if let Err(e) = spawn_detached(opener(), [url]) {
        tracing::warn!(error = %e, "could not open web page");
    }
}

/// Opens the folder containing `path` in the system file manager.
pub(super) fn reveal(path: &Path) {
    let path = path.to_path_buf();
    // In the background: the disk may take its time to answer.
    std::thread::spawn(move || {
        let is_dir = path.is_dir();
        let parent = path.parent().filter(|_| !is_dir);
        open_path(parent.unwrap_or(&path));
    });
}
