#[test]
fn header_description_keeps_the_first_sentence() {
    assert_eq!(
        first_sentence("Convert videos. Open “Output settings” for more."),
        "Convert videos."
    );
    assert_eq!(first_sentence("One sentence only."), "One sentence only.");
    assert_eq!(first_sentence("No full stop"), "No full stop");
    assert_eq!(first_sentence(""), "");
}

#[test]
fn shutdown_needs_a_clean_finished_queue() {
    use crate::queue::Counts;
    let clean = Counts {
        queued: 0,
        running: 0,
        done: 2,
        failed: 0,
    };
    assert!(super::shutdown_allowed(&clean));
    assert!(!super::shutdown_allowed(&Counts { failed: 1, ..clean }));
    assert!(!super::shutdown_allowed(&Counts { queued: 1, ..clean }));
    assert!(!super::shutdown_allowed(&Counts {
        running: 1,
        ..clean
    }));
    assert!(!super::shutdown_allowed(&Counts { done: 0, ..clean }));
}

use super::editor::*;
use super::queue_view::*;
use super::sidebar::*;
use super::welcome::*;
use super::*;

mod adding;
mod layout;

#[test]
fn stacked_editor_keeps_settings_near_the_files() {
    assert_eq!(stacked_files_help("Add files.", true), "");
    assert_eq!(stacked_files_help("Add files.", false), "Add files.");
}

fn test_app(ctx: &egui::Context) -> FmxApp {
    FmxApp::new(
        &eframe::CreationContext::_new_kittest(ctx.clone()),
        Launch {
            request: instance::Request::Focus,
            self_test: true,
            single_instance: false,
        },
    )
}

/// Looks at the disk if it is time to, and takes in what it answers.
fn look(app: &mut FmxApp, ctx: &egui::Context) {
    app.check_files(ctx);
    while app.looking.is_busy() {
        app.check_files(ctx);
    }
}

/// A picture to convert, queued and started, and where it will be saved.
fn start_a_job(app: &mut FmxApp, dir: &Path) -> PathBuf {
    let input = dir.join("photo.png");
    image::RgbImage::new(8, 8).save(&input).unwrap();
    let output = dir.join("photo.bmp");
    app.queue.push(JobSpec {
        tool: Tool::ToImage(ImageFormat::Bmp),
        inputs: vec![input],
        url: None,
        output: output.clone(),
        options: Options::default(),
    });
    app.queue.is_running = true;
    output
}

/// eframe draws nothing while the window is minimized or covered.
#[test]
fn jobs_go_on_while_the_window_is_hidden() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx);
    let dir = tempfile::tempdir().unwrap();
    let output = start_a_job(&mut app, dir.path());
    let mut frame = eframe::Frame::_new_kittest();
    for _ in 0..200 {
        eframe::App::logic(&mut app, &ctx, &mut frame);
        if app.queue.is_idle() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(app.queue.is_idle(), "the job never started");
    assert!(output.is_file());
}

/// What FMX answers when the person closes the window.
fn close_window(ctx: &egui::Context, app: &mut FmxApp) -> Vec<egui::ViewportCommand> {
    let mut input = egui::RawInput::default();
    let window = input.viewports.entry(egui::ViewportId::ROOT).or_default();
    window.events.push(egui::ViewportEvent::Close);
    let mut frame = eframe::Frame::_new_kittest();
    let mut output = ctx.run_ui(input, |ui| {
        eframe::App::logic(app, ui.ctx(), &mut frame);
        eframe::App::ui(app, ui, &mut frame);
    });
    output.textures_delta.clear();
    output.viewport_output[&egui::ViewportId::ROOT]
        .commands
        .clone()
}

#[test]
fn closing_asks_first_while_jobs_are_unfinished() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx);
    app.self_test_frames = None;
    let cancel = egui::ViewportCommand::CancelClose;
    assert!(
        !close_window(&ctx, &mut app).contains(&cancel),
        "nothing to lose"
    );
    let dir = tempfile::tempdir().unwrap();
    start_a_job(&mut app, dir.path());
    app.queue.is_running = false;
    assert!(close_window(&ctx, &mut app).contains(&cancel));
    assert_eq!(app.queue.counts().queued, 1, "nothing was stopped yet");
}

#[test]
fn clock_formats_minutes_and_hours() {
    assert_eq!(clock(Duration::from_secs(5)), "0:05");
    assert_eq!(clock(Duration::from_secs(125)), "2:05");
    assert_eq!(clock(Duration::from_secs(3725)), "1:02:05");
}

#[test]
fn sizes_use_readable_units() {
    assert_eq!(human_size(512), "512 B");
    assert_eq!(human_size(12_400_000), "12.4 MB");
    assert_eq!(human_size(3_000_000_000), "3.0 GB");
}

#[test]
fn markdown_marks_are_removed() {
    assert_eq!(
        plain_markdown("**Faster** `ffmpeg` and [the docs](https://x.y) [x]"),
        "Faster ffmpeg and the docs [x]"
    );
}

#[test]
fn card_detail_only_adds_what_the_name_lacks() {
    assert_eq!(card_detail(Tool::ToVideo(VideoFormat::Mp4)), "");
    assert_eq!(card_detail(Tool::ToVideo(VideoFormat::Mp4Hevc)), "");
    assert_eq!(card_detail(Tool::ToImage(ImageFormat::Jxl)), ".jxl");
    assert_eq!(card_detail(Tool::JoinImages), "");
}

#[test]
fn search_matches_multiple_words_categories_and_formats() {
    assert!(tool_matches_search(
        Tool::RecordAudio,
        &["sound".to_owned(), "record".to_owned()]
    ));
    assert!(tool_matches_search(
        Tool::ToImage(ImageFormat::Jxl),
        &["image".to_owned(), "jxl".to_owned()]
    ));
    assert!(!tool_matches_search(
        Tool::ToImage(ImageFormat::Jxl),
        &["video".to_owned(), "jxl".to_owned()]
    ));
}

#[test]
fn formats_line_lists_a_few_extensions() {
    assert!(formats_line(InputKind::Pdf).contains("PDF"));
    assert!(formats_line(InputKind::Media).ends_with("…"));
    assert!(formats_line(InputKind::Folder).is_empty());
}

#[test]
fn eta_needs_some_progress() {
    assert_eq!(time_left(Duration::from_secs(10), 0.01), None);
    assert_eq!(
        time_left(Duration::from_secs(10), 0.5),
        Some(Duration::from_secs(10))
    );
    assert_eq!(time_left(Duration::from_secs(10), 1.0), None);
}

#[test]
fn rotate_tool_has_inline_preview() {
    assert_eq!(
        inline_preview_mode(Tool::Rotate),
        Some(PreviewMode::ROTATION)
    );
}

#[test]
fn ready_summary_names_same_folder_and_custom_folder() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx);
    app.tool = Tool::ToVideo(crate::catalog::VideoFormat::Mp4);
    app.files = vec![PathBuf::from("/videos/a/one.mkv")];
    app.settings.output_dir = None;
    let same = app.ready_summary();
    assert!(same.contains(tr("ready.beside_source")), "{same}");

    app.files = vec![
        PathBuf::from("/videos/a/one.mkv"),
        PathBuf::from("/videos/b/two.mkv"),
    ];
    let each = app.ready_summary();
    assert!(each.contains(tr("ready.beside_each_source")), "{each}");

    app.tool = Tool::JoinVideo;
    let joined = app.ready_summary();
    assert!(joined.contains(tr("ready.beside_source")), "{joined}");
    assert!(!joined.contains(tr("ready.beside_each_source")), "{joined}");
    app.tool = Tool::ToVideo(crate::catalog::VideoFormat::Mp4);

    app.settings.output_dir = Some(PathBuf::from("/tmp/Downloads"));
    let custom = app.ready_summary();
    assert!(custom.contains("Downloads"), "{custom}");

    app.settings.output_dir = None;
    app.tool = Tool::Download;
    app.files.clear();
    app.url = "https://example.com/v".into();
    let download = app.ready_summary();
    assert!(download.contains(tr("ready.in_downloads")), "{download}");
}

#[test]
fn reset_and_same_folder_clear_a_custom_output_directory() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx);
    app.tool = Tool::Trim;
    app.settings.output_dir = Some(PathBuf::from("/tmp/out"));
    assert!(jobs::saves_beside_source(app.tool));
    app.settings.output_dir = None;
    assert!(app.settings.output_dir.is_none());

    app.tool = Tool::Download;
    app.settings.output_dir = Some(PathBuf::from("/tmp/out"));
    assert!(!jobs::saves_beside_source(app.tool));
    app.settings.output_dir = None;
    assert!(app.ready_summary().contains(tr("ready.in_downloads")));
}
