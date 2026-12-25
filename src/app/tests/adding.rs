//! Files on their way into the list and the queue.
use super::*;

/// The files wait for the disk; the window, and the order of things, do not.
#[test]
fn a_slow_disk_never_holds_the_window() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx);
    app.toolbox = Toolbox::default();
    app.tool = Tool::ToImage(ImageFormat::Bmp);
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("photo.png");
    image::RgbImage::new(8, 8).save(&photo).unwrap();
    // A request that gets no answer until the gate opens.
    let (open, gate) = mpsc::channel::<()>();
    let (open_plans, plans_gate) = mpsc::channel::<()>();
    app.adding.push(move |()| {
        let _ = gate.recv();
        files::Added::nothing()
    });
    app.planning.push(move |_| {
        let _ = plans_gate.recv();
        planning::Planned::Retry(Vec::new())
    });
    app.handle_request(&ctx, instance::Request::Open(vec![photo.clone()]));
    assert!(app.files.is_empty());
    assert_eq!(app.blocker().as_deref(), Some(tr("need.disk")));

    open.send(()).unwrap();
    while app.adding.is_busy() {
        app.poll_disk(&ctx);
    }
    assert_eq!(app.files, std::slice::from_ref(&photo));
    assert!(app.in_editor);

    app.enqueue(&ctx);
    // Chosen while the first file is still on its way to the queue.
    let later = dir.path().join("later.png");
    app.files.push(later.clone());
    assert!(app.queue.jobs().is_empty());
    open_plans.send(()).unwrap();
    app.wait_for_disk(&ctx);
    assert_eq!(app.queue.jobs().len(), 1);
    assert_eq!(app.files, [later], "only the queued file left the list");
}

#[test]
fn a_result_that_is_gone_cannot_be_opened() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx);
    let dir = tempfile::tempdir().unwrap();
    let output = start_a_job(&mut app, dir.path());
    let mut frame = eframe::Frame::_new_kittest();
    while !app.queue.is_idle() {
        eframe::App::logic(&mut app, &ctx, &mut frame);
        std::thread::sleep(Duration::from_millis(5));
    }
    look(&mut app, &ctx);
    assert!(app.look.results.contains(&output));
    std::fs::remove_file(&output).unwrap();
    app.files_checked = None;
    look(&mut app, &ctx);
    assert!(app.look.results.is_empty());
}

#[test]
fn a_file_that_disappears_is_named_and_blocks_the_queue() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx);
    app.tool = Tool::ToVideo(VideoFormat::Mp4);
    let dir = tempfile::tempdir().unwrap();
    let clip = dir.path().join("clip.mp4");
    std::fs::write(&clip, []).unwrap();
    app.files = vec![clip.clone()];
    look(&mut app, &ctx);
    assert_eq!(app.input_missing(), None);

    std::fs::remove_file(&clip).unwrap();
    look(&mut app, &ctx);
    assert_eq!(app.input_missing(), None, "not looked up in every frame");
    app.files_checked = None;
    look(&mut app, &ctx);
    let expected = trf("need.file_missing", &[("file", &"clip.mp4")]);
    assert_eq!(app.input_missing(), Some(expected));

    // Taking the file off the list is enough, without another look.
    app.files = vec![dir.path().to_path_buf()];
    assert_eq!(app.input_missing(), None);
}

#[test]
fn a_file_deleted_just_before_adding_is_not_queued() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx);
    app.tool = Tool::ToVideo(VideoFormat::Mp4);
    let dir = tempfile::tempdir().unwrap();
    let clip = dir.path().join("clip.mp4");
    std::fs::write(&clip, []).unwrap();
    app.files = vec![clip.clone()];
    look(&mut app, &ctx);
    std::fs::remove_file(&clip).unwrap();
    assert_eq!(app.input_missing(), None, "the last look is still used");
    app.enqueue(&ctx);
    app.wait_for_disk(&ctx);
    assert!(app.queue.jobs().is_empty());
    assert_eq!(
        app.files,
        std::slice::from_ref(&clip),
        "kept, to be corrected"
    );

    std::fs::write(&clip, []).unwrap();
    app.enqueue(&ctx);
    app.wait_for_disk(&ctx);
    assert_eq!(app.queue.jobs().len(), 1);
}

/// Waits until the dialog called `name`, which chose `files`, is closed.
#[cfg(target_os = "linux")]
pub(super) fn close_dialog(ctx: &egui::Context, name: Id, files: Vec<PathBuf>) {
    picker::open(ctx, name, || Some(files));
    std::thread::sleep(Duration::from_millis(200));
}

#[cfg(target_os = "linux")]
#[test]
fn dialogs_of_the_last_batch_do_not_change_the_next_one() {
    let ctx = egui::Context::default();
    let dir = tempfile::tempdir().unwrap();
    let clip = dir.path().join("clip.mp4");
    std::fs::write(&clip, []).unwrap();
    for (name, kept) in [
        (Id::unique(SUBTITLE), false),
        (Id::unique(WATERMARK), false),
        (Id::unique("sound"), true),
    ] {
        let mut app = test_app(&ctx);
        app.tool = Tool::ToVideo(VideoFormat::Mp4);
        app.files = vec![clip.clone()];
        close_dialog(&ctx, name, vec!["chosen".into()]);
        app.enqueue(&ctx);
        app.wait_for_disk(&ctx);
        assert_eq!(app.queue.jobs().len(), 1);
        assert_eq!(picker::take(&ctx, name).is_some(), kept, "{name:?}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn only_a_folder_with_too_many_files_is_cut() {
    let ctx = egui::Context::default();
    let dir = tempfile::tempdir().unwrap();
    let (first, last) = (dir.path().join("a.mp4"), dir.path().join("b.mp4"));
    std::fs::write(&first, []).unwrap();
    std::fs::write(&last, []).unwrap();
    for (folder, count, cut) in [
        (true, MAX_SCAN_FILES, false),
        (true, MAX_SCAN_FILES + 1, true),
        (false, MAX_SCAN_FILES + 1, false),
    ] {
        // The same file many times stands for a folder full of files.
        let mut paths = vec![first.clone(); count];
        paths[count - 1] = last.clone();
        let mut app = test_app(&ctx);
        app.toolbox = Toolbox::default();
        app.tool = Tool::ToVideo(VideoFormat::Mp4);
        let name = if folder {
            app.folder_dialog()
        } else {
            app.input_dialog()
        };
        close_dialog(&ctx, name, paths);
        app.take_picked_files(&ctx);
        app.wait_for_disk(&ctx);
        assert_eq!(app.files.contains(&last), !cut, "{count} files");
        assert_eq!(app.toasts.len(), usize::from(cut), "{count} files");
    }
}

#[test]
fn input_folder_scan_keeps_supported_files_in_sorted_order() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    let image = dir.path().join("photo.PNG");
    let video = nested.join("clip.mp4");
    std::fs::write(&image, []).unwrap();
    std::fs::write(&video, []).unwrap();
    std::fs::write(dir.path().join("other.txt"), []).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.path(), nested.join("loop")).unwrap();
    let mut expected = vec![image, video];
    expected.sort();
    assert_eq!(
        scan_input_folder(dir.path().to_path_buf(), InputKind::Slides, 100),
        expected
    );
    let limited = scan_input_folder(dir.path().to_path_buf(), InputKind::Slides, 1);
    assert_eq!(limited.len(), 1, "never more than the limit");
    // Both files side by side, too: the limit counts files, not folders.
    std::fs::write(dir.path().join("second.png"), []).unwrap();
    let limited = scan_input_folder(dir.path().to_path_buf(), InputKind::Slides, 1);
    assert_eq!(limited.len(), 1, "never more than the limit");
}
