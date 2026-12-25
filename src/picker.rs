//! File dialogs that never stop the window.
//!
//! On Linux a file dialog belongs to another program, so waiting for it runs
//! on a thread of its own. Windows and macOS keep the window alive while
//! their own dialog is open, and macOS needs it on the main thread.
//!
//! Each dialog has a name. Whoever shows the matching control asks for its
//! files with [`take`]; files nobody asks for are dropped with the next dialog.

use eframe::egui::{Context, Id};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};

/// The dialog that is open, or whose files are not taken yet.
#[derive(Clone)]
struct Dialog {
    name: Id,
    files: Arc<Mutex<mpsc::Receiver<Vec<PathBuf>>>>,
}

fn slot() -> Id {
    Id::unique("open_file_dialog")
}

/// Runs `ask`, which shows a dialog and returns the chosen files. Does
/// nothing while another dialog is still open.
pub fn open(ctx: &Context, name: Id, ask: impl FnOnce() -> Option<Vec<PathBuf>> + Send + 'static) {
    let (tx, rx) = mpsc::channel();
    if let Some(dialog) = ctx.data(|d| d.get_temp::<Dialog>(slot())) {
        match poll(&dialog) {
            Err(mpsc::TryRecvError::Empty) => return,
            // Clicked again just as the files arrived: they are still wanted.
            Ok(files) if dialog.name == name => {
                let _ = tx.send(files);
                let files = Arc::new(Mutex::new(rx));
                ctx.data_mut(|d| d.insert_temp(slot(), Dialog { name, files }));
                return;
            }
            // Cancelled, or for a control that is not shown any more.
            _ => {}
        }
    }
    let files = Arc::new(Mutex::new(rx));
    ctx.data_mut(|d| d.insert_temp(slot(), Dialog { name, files }));
    let repaint = ctx.clone();
    let run = move || {
        if let Some(files) = ask() {
            let _ = tx.send(files);
        }
        drop(tx);
        repaint.request_repaint();
    };
    if cfg!(target_os = "linux") {
        // Without a thread there is no dialog, and the next click tries again:
        // `run` is dropped, and the channel with it.
        if let Err(error) = std::thread::Builder::new().spawn(run) {
            tracing::warn!(%error, "could not open a file dialog");
        }
    } else {
        run();
    }
}

fn poll(dialog: &Dialog) -> Result<Vec<PathBuf>, mpsc::TryRecvError> {
    dialog
        .files
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .try_recv()
}

/// The files chosen in the dialog called `name`, once.
pub fn take(ctx: &Context, name: Id) -> Option<Vec<PathBuf>> {
    let dialog = ctx.data(|d| d.get_temp::<Dialog>(slot()))?;
    if dialog.name != name {
        return None;
    }
    let files = poll(&dialog);
    if files != Err(mpsc::TryRecvError::Empty) {
        ctx.data_mut(|d| d.remove::<Dialog>(slot()));
    }
    files.ok()
}

/// Drops the files of the dialogs called `names`, now or when they are chosen:
/// what they were for is gone. A dialog that is open stays the only one.
pub fn forget(ctx: &Context, names: impl IntoIterator<Item = Id>) {
    ctx.data_mut(|d| {
        if let Some(mut dialog) = d.get_temp::<Dialog>(slot())
            && names.into_iter().any(|name| name == dialog.name)
        {
            dialog.name = Id::unique("forgotten_file_dialog");
            d.insert_temp(slot(), dialog);
        }
    });
}

/// A button that asks for one file or folder: opens the dialog when `clicked`
/// and returns the choice when it is made, in a later frame.
pub fn choose(
    ctx: &Context,
    name: Id,
    clicked: bool,
    ask: impl FnOnce() -> Option<PathBuf> + Send + 'static,
) -> Option<PathBuf> {
    if clicked {
        open(ctx, name, || ask().map(|path| vec![path]));
    }
    take(ctx, name)?.pop()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// What `look` returns when it has something, or nothing after 5 seconds.
    fn wait_for<T>(look: impl Fn() -> Option<T>) -> Option<T> {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if let Some(found) = look() {
                return Some(found);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        None
    }

    #[test]
    fn the_window_keeps_running_while_a_dialog_is_open() {
        let ctx = Context::default();
        let (subtitle, cover) = (Id::unique("subtitle"), Id::unique("cover"));
        let (answer, wait) = mpsc::channel::<()>();
        open(&ctx, subtitle, move || {
            wait.recv().ok()?;
            Some(vec![PathBuf::from("a.srt")])
        });
        assert_eq!(take(&ctx, subtitle), None);
        // A second click waits for the first dialog.
        open(&ctx, cover, || panic!("two dialogs at once"));
        answer.send(()).unwrap();
        assert_eq!(
            wait_for(|| take(&ctx, subtitle)),
            Some(vec!["a.srt".into()])
        );
        assert_eq!(take(&ctx, subtitle), None, "taken once");
    }

    /// A dialog that has closed with `files`, before anyone took them.
    fn closed_dialog(ctx: &Context, name: Id, files: Option<&str>) {
        let (tx, rx) = mpsc::channel();
        if let Some(file) = files {
            tx.send(vec![PathBuf::from(file)]).unwrap();
        }
        let files = Arc::new(Mutex::new(rx));
        ctx.data_mut(|d| d.insert_temp(slot(), Dialog { name, files }));
    }

    #[test]
    fn files_nobody_wants_and_cancelled_dialogs_make_room_for_the_next() {
        let ctx = Context::default();
        let (gone, next) = (Id::unique("gone"), Id::unique("next"));
        for files in [Some("old.mp4"), None] {
            closed_dialog(&ctx, gone, files);
            assert_eq!(take(&ctx, next), None, "files of another dialog");
            open(&ctx, next, || Some(vec!["new.mp4".into()]));
            let picked = wait_for(|| take(&ctx, next));
            assert_eq!(picked, Some(vec!["new.mp4".into()]));
        }
    }

    #[test]
    fn a_forgotten_dialog_gives_its_files_to_nobody() {
        let ctx = Context::default();
        let (cover, sound) = (Id::unique("cover"), Id::unique("sound"));
        let (answer, wait) = mpsc::channel::<()>();
        open(&ctx, cover, move || {
            wait.recv().ok()?;
            Some(vec!["old.png".into()])
        });
        forget(&ctx, [cover]);
        open(&ctx, sound, || panic!("two dialogs at once"));
        answer.send(()).unwrap();
        // The next dialog opens once the forgotten one is closed.
        let picked = wait_for(|| {
            assert_eq!(take(&ctx, cover), None, "files of the last batch");
            open(&ctx, sound, || Some(vec!["new.wav".into()]));
            take(&ctx, sound)
        });
        assert_eq!(picked, Some(vec!["new.wav".into()]));

        closed_dialog(&ctx, sound, Some("kept.wav"));
        forget(&ctx, [cover]);
        assert_eq!(take(&ctx, sound), Some(vec!["kept.wav".into()]));
    }

    #[test]
    fn a_second_click_does_not_lose_the_file_just_chosen() {
        let ctx = Context::default();
        let name = Id::unique("subtitle");
        closed_dialog(&ctx, name, Some("a.srt"));
        let picked = choose(&ctx, name, true, || panic!("asked again"));
        assert_eq!(picked, Some("a.srt".into()));
    }
}
