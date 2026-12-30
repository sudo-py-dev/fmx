//! Executes one job on the calling (worker) thread.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::capture;
use crate::catalog::{AudioFormat, EbookFormat, Tool};
use crate::cso;
use crate::disc;
use crate::docs;
use crate::download;
use crate::ebook;
use crate::externals::{External, Toolbox};
use crate::ffmpeg;
use crate::i18n::{tr, trf};
use crate::imaging;
use crate::jobs::{JobError, JobSpec};
use crate::office;
use crate::options::{RecordArea, RecordOptions, ScreenRect, ScreenshotOptions};
use crate::pdfgen;
use crate::plan::{self, BLURAY_PROTOCOL, CD_DEMUXER, Capture, DVD_DEMUXER, Input, PlanError};
use crate::process::{self, RunError, StopMode, Watch};
use crate::publish;
use crate::sheet;

use self::download_stage::{DownloadStage, printed_files};

mod documents;
mod download_stage;
/// Jobs that end early, with a script standing in for ffmpeg.
#[cfg(all(test, target_os = "linux"))]
mod download_tests;
/// End-to-end runs against real programs. Skipped unless `FMX_FFMPEG` points
/// at ffmpeg: `FMX_FFMPEG=/usr/bin/ffmpeg cargo test e2e -- --nocapture`.
/// Document/ISO tools run when their programs are on `PATH`.
#[cfg(test)]
pub mod e2e;
#[cfg(all(test, target_os = "linux"))]
mod early_end_tests;
#[cfg(test)]
mod native_privacy_tests;
/// Office → PDF with no helper programs at all: the toolbox is empty.
#[cfg(test)]
mod office_e2e;
mod recording_progress;
mod screen;
#[cfg(test)]
mod security_tests;
mod sound;

use documents::*;
use recording_progress::*;
pub use screen::*;
use sound::*;

/// Whether this ffmpeg takes `-thread_queue_size` on an input. FFmpeg 9.1
/// accepts it only for outputs and stops with "Option thread_queue_size ...
/// cannot be applied to input", so the capture plans drop it there. Asked once
/// per program by running a one-frame test.
fn accepts_input_queue(ffmpeg: &Path) -> bool {
    static CACHE: std::sync::Mutex<Vec<(PathBuf, bool)>> = std::sync::Mutex::new(Vec::new());
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, known)) = cache.iter().find(|(path, _)| path == ffmpeg) {
        return *known;
    }
    let accepted = process::command(ffmpeg)
        .args([
            "-hide_banner",
            "-v",
            "quiet",
            "-nostdin",
            "-thread_queue_size",
            "8",
        ])
        .args([
            "-f", "lavfi", "-i", "anullsrc", "-t", "0.01", "-f", "null", "-",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    cache.push((ffmpeg.to_path_buf(), accepted));
    accepted
}

/// A capture plan's arguments for this ffmpeg: without input queue support
/// every `-thread_queue_size <n>` pair is left out.
fn live_args(ffmpeg: &Path, args: &[OsString]) -> Vec<OsString> {
    if accepts_input_queue(ffmpeg) {
        return args.to_vec();
    }
    without_input_queue(args)
}

fn without_input_queue(args: &[OsString]) -> Vec<OsString> {
    let mut kept = Vec::with_capacity(args.len());
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "-thread_queue_size" {
            iter.next();
        } else {
            kept.push(arg.clone());
        }
    }
    kept
}

/// Runs a job to completion, reporting progress in `0.0..=1.0`.
#[cfg(test)]
pub fn execute(
    spec: &JobSpec,
    toolbox: &Toolbox,
    cancel: &AtomicBool,
    on_progress: impl FnMut(f32),
) -> Result<(), JobError> {
    execute_with_detail(spec, toolbox, cancel, on_progress, |_| {})
}

/// Like [`execute`], also reporting a line of detail such as download speed.
pub fn execute_with_detail(
    spec: &JobSpec,
    toolbox: &Toolbox,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(f32),
    mut on_detail: impl FnMut(String),
) -> Result<(), JobError> {
    if spec.tool == Tool::MediaInfo {
        return Err(PlanError::UnsupportedTool.into());
    }
    if let Some(missing) = toolbox.missing(spec.tool.requires()) {
        return Err(JobError::Missing(missing));
    }
    if spec.tool == Tool::Download {
        // Downloads intentionally add files to an existing user-owned folder.
        let result = run_tool(spec, toolbox, cancel, &mut on_progress, &mut on_detail);
        if result.is_ok() {
            on_progress(1.0);
        }
        return result;
    }
    let parent = spec
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let staging = tempfile::Builder::new()
        .prefix(".fmx-job-")
        .tempdir_in(parent)
        .map_err(JobError::Io)?;
    let name = spec.output.file_name().ok_or(JobError::NoOutput)?;
    let mut staged = spec.clone();
    staged.output = staging.path().join(name);
    // Only the private staging folder is removed on failure or cancellation.
    let result = run_tool(&staged, toolbox, cancel, &mut on_progress, &mut on_detail);
    // A recording or a CD that stopped early cannot simply be made again.
    let unfinished = match result {
        Ok(()) => None,
        Err(error) if is_worth_keeping(spec.tool, &staged.output) => Some(error),
        Err(error) => return Err(error),
    };
    if !staged.output.exists() {
        return Err(JobError::NoOutput);
    }
    // Includes companion files produced by tools such as pdftohtml.
    publish::publish_all(staging.path(), parent).map_err(JobError::Io)?;
    match unfinished {
        None => {
            on_progress(1.0);
            Ok(())
        }
        Some(error) if matches!(spec.tool, Tool::Record | Tool::RecordAudio) => {
            Err(JobError::RecordingCut(Box::new(error)))
        }
        Some(error) => Err(error),
    }
}

fn need(toolbox: &Toolbox, ext: External) -> Result<&Path, JobError> {
    toolbox.get(ext).ok_or(JobError::Missing(ext))
}

/// Downloads into `spec.output` and refuses to report success unless a
/// finished file is actually on disk afterwards.
fn run_download(
    spec: &JobSpec,
    toolbox: &Toolbox,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(f32),
    on_detail: &mut dyn FnMut(String),
) -> Result<(), JobError> {
    let url = spec
        .url
        .as_deref()
        .filter(|u| docs::is_web_url(u))
        .ok_or(JobError::BadUrl)?;
    let ffmpeg = need(toolbox, External::Ffmpeg)?;
    let ytdlp = need(toolbox, External::YtDlp)?;
    let out = spec.output.as_path();
    std::fs::create_dir_all(out).map_err(JobError::Io)?;
    crate::jobs::prepare_output_dir(out, true)?;
    // Each run writes into its own folder so a parallel job's file cannot
    // count as this download, and a failed run cannot rename the user's files.
    let stage = DownloadStage::open(out, url, &spec.options.download).map_err(JobError::Io)?;

    let mut run = |archive: Option<&Path>, lines: &mut Vec<String>| -> Result<(), JobError> {
        let args = download::args_into(url, stage.path(), archive, ffmpeg, &spec.options.download)
            .map_err(|key| {
                JobError::Plan(crate::plan::PlanError::InvalidValue(tr(key).to_owned()))
            })?;
        process::run(ytdlp, &args, StopMode::Kill, cancel, |line| {
            // A long recording prints progress for hours, so it is not kept.
            let Some(progress) = download::parse_progress(line) else {
                lines.push(line.to_owned());
                return;
            };
            if let Some(fraction) = progress.fraction {
                on_progress(fraction);
            }
            on_detail(progress.detail);
        })
        .map_err(|e| match e {
            RunError::Failed { .. } => JobError::DownloadFailed(e),
            e => JobError::Run(e),
        })
    };

    let mut lines = Vec::new();
    let mut result = run(Some(&stage.archive()), &mut lines);
    let mut finished = download_finished(&stage, &result, &lines)?;
    // The archive can skip a video whose file was later deleted. Fetch it again.
    let skipped = download::download_was_archived(&lines) || stage.archive().is_file();
    if result.is_ok() && finished.is_empty() && skipped {
        lines.clear();
        result = run(None, &mut lines);
        finished = download_finished(&stage, &result, &lines)?;
    }
    // One failed video does not make the next try fetch the others again.
    let complete = result.is_ok() && !finished.is_empty();
    stage.save_archive(complete).map_err(JobError::Io)?;
    result?;
    if finished.is_empty() {
        return Err(JobError::NoOutput);
    }
    stage.remove();
    Ok(())
}

/// Moves what the run finished into the destination, and says which files are
/// there now.
fn download_finished(
    stage: &DownloadStage,
    result: &Result<(), JobError>,
    lines: &[String],
) -> Result<Vec<PathBuf>, JobError> {
    let (stage, out) = (stage.path(), stage.out());
    if matches!(result, Err(JobError::Run(RunError::Cancelled))) {
        // Half made files can carry a finished name, so only files yt-dlp
        // called done leave the stage. The rest waits there for the next try.
        let done = printed_files(lines);
        return download::publish_download_outputs(stage, out, &|path| done.contains(path))
            .map_err(JobError::Io);
    }
    download::unveil_hidden_downloads(stage).map_err(JobError::Io)?;
    let staged = download::collect_download_outputs(stage).map_err(JobError::Io)?;
    if !staged.is_empty() {
        return download::publish_download_outputs(stage, out, &|_| true).map_err(JobError::Io);
    }
    // An archive skip leaves the earlier published file in the destination.
    let ids = download::archived_skip_ids(lines);
    let existing = download::existing_downloads_for_ids(out, &ids).map_err(JobError::Io)?;
    if !existing.is_empty() {
        return Ok(existing);
    }
    // A skipped re-download can also print the path of the file already saved.
    let mut finished = Vec::new();
    for line in lines {
        if let Some(path) = download::parse_finished_path(line)
            && path_is_inside(&path, out)
            && !path_is_inside(&path, stage)
            && download::is_finished_download(&path)
        {
            finished.push(path);
        }
    }
    Ok(finished)
}

fn path_is_inside(path: &Path, dir: &Path) -> bool {
    let Ok(path) = std::path::absolute(path) else {
        return false;
    };
    let Ok(dir) = std::path::absolute(dir) else {
        return false;
    };
    path.starts_with(&dir)
}

fn first_input(spec: &JobSpec) -> Result<&Path, JobError> {
    spec.inputs
        .first()
        .map(PathBuf::as_path)
        .ok_or(JobError::Plan(PlanError::WrongInputCount {
            needed: 1,
            got: 0,
        }))
}

/// Runs an external program that reports no progress.
fn run_plain(program: &Path, args: &[OsString], cancel: &AtomicBool) -> Result<(), JobError> {
    process::run(program, args, StopMode::Kill, cancel, |_| {}).map_err(JobError::Run)
}

/// Dispatches a job to its native implementation or an external program.
/// Reports progress and details through the supplied callbacks.
fn run_tool(
    spec: &JobSpec,
    toolbox: &Toolbox,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(f32),
    on_detail: &mut dyn FnMut(String),
) -> Result<(), JobError> {
    let opts = &spec.options;
    let out = spec.output.as_path();
    let ffmpeg_path = toolbox.get(External::Ffmpeg);
    let bench = imaging::Bench {
        ffmpeg: ffmpeg_path,
        cancel,
    };
    let run = |external, args: &[OsString]| run_plain(need(toolbox, external)?, args, cancel);
    match spec.tool {
        Tool::ToImage(format) => {
            imaging::convert(first_input(spec)?, out, format, opts, bench).map_err(JobError::Image)
        }
        Tool::RemoveImageMetadata => {
            imaging::remove_metadata(first_input(spec)?, out, cancel).map_err(JobError::Image)
        }
        Tool::JoinImages => imaging::join(
            &spec.inputs,
            out,
            opts.join_layout,
            opts,
            bench,
            on_progress,
        )
        .map_err(JobError::Image),
        Tool::DiscToIso => {
            disc::copy_image(first_input(spec)?, out, cancel, on_progress).map_err(JobError::Cso)
        }
        Tool::PdfToExcel => pdf_to_excel(spec, toolbox, cancel),
        Tool::ToAudio(AudioFormat::Ape) => to_ape(spec, toolbox, cancel, on_progress),
        Tool::ImagesToPdf => imaging::images_to_pdf(&spec.inputs, out, opts, bench, on_progress)
            .map_err(JobError::Image),
        Tool::IsoToCso => {
            cso::compress(first_input(spec)?, out, opts.cso_level, cancel, on_progress)
                .map_err(JobError::Cso)
        }
        Tool::CsoToIso => {
            cso::decompress(first_input(spec)?, out, cancel, on_progress).map_err(JobError::Cso)
        }
        Tool::PdfToImages => {
            std::fs::create_dir_all(out).map_err(JobError::Io)?;
            let args =
                docs::pdf_to_images(first_input(spec)?, out, opts.pdf_dpi, opts.pdf_image_format);
            run(External::Pdftoppm, &args)
        }
        Tool::PdfToText => run(
            External::Pdftotext,
            &docs::pdf_to_text(first_input(spec)?, out),
        ),
        Tool::PdfToHtml => run(
            External::Pdftohtml,
            &docs::pdf_to_html(first_input(spec)?, out),
        ),
        Tool::PdfMerge => run(External::Pdfunite, &docs::pdf_merge(&spec.inputs, out)),
        Tool::PdfSplit => {
            std::fs::create_dir_all(out).map_err(JobError::Io)?;
            run(
                External::Pdfseparate,
                &docs::pdf_split(first_input(spec)?, out),
            )
        }
        Tool::PdfCompress => run(
            External::Ghostscript,
            &docs::pdf_compress(first_input(spec)?, out, opts.quality),
        ),
        Tool::OfficeToPdf => office_to_pdf(spec, toolbox, cancel),
        Tool::PdfToWord => pdf_to_word(spec, toolbox, cancel),
        Tool::ToEbook(format) => ebook_convert(spec, format, toolbox, cancel),
        Tool::FolderToIso => {
            let folder = first_input(spec)?;
            let is_dvd = folder.join("VIDEO_TS").is_dir();
            let args = docs::folder_to_iso(folder, out, &opts.iso_label, is_dvd);
            process::run_watching(
                need(toolbox, External::Xorriso)?,
                &args,
                StopMode::Kill,
                Watch::Stderr,
                cancel,
                |line| {
                    if let Some(p) = docs::xorriso_progress(line) {
                        on_progress(p);
                    }
                },
            )
            .map_err(JobError::Run)
        }
        Tool::Download => run_download(spec, toolbox, cancel, on_progress, on_detail),
        Tool::Screenshot => {
            take_screenshot(
                out,
                &opts.screenshot,
                need(toolbox, External::Ffmpeg)?,
                cancel,
                on_detail,
            )?;
            if out.is_file() {
                Ok(())
            } else {
                Err(JobError::NoOutput)
            }
        }
        Tool::RecordAudio => {
            let ffmpeg = need(toolbox, External::Ffmpeg)?;
            let rec = &spec.options.sound_record;
            let devices = capture::detect(Some(ffmpeg));
            let sounds = devices.sound_inputs(rec.audio);
            let expected = usize::from(rec.audio.microphone()) + usize::from(rec.audio.system());
            if sounds.is_empty() || sounds.len() != expected {
                return Err(JobError::Recorder(tr("record.no_audio").to_owned()));
            }
            countdown(record_wait(rec), false, cancel, on_detail)?;
            let plan = plan::record_audio(out, &spec.options, &sounds);
            process::run(
                ffmpeg,
                &live_args(ffmpeg, &plan.args),
                plan.stop,
                cancel,
                recording_lines(None, on_detail),
            )
            .map_err(JobError::Run)?;
            if out.is_file() {
                Ok(())
            } else {
                Err(JobError::NoOutput)
            }
        }
        Tool::Record => {
            record_screen(
                out,
                &opts.record,
                need(toolbox, External::Ffmpeg)?,
                cancel,
                on_detail,
            )?;
            if out.is_file() {
                Ok(())
            } else {
                Err(JobError::NoOutput)
            }
        }
        Tool::CdToAudio => rip_cd(spec, need(toolbox, External::Ffmpeg)?, cancel, on_progress),
        tool => {
            if tool == Tool::EditTags
                && let Some(cover) = &opts.media_tools.cover
            {
                crate::tagging::validate_cover(cover)?;
            }
            let ffmpeg = need(toolbox, External::Ffmpeg)?;
            let demuxer = match tool {
                Tool::DvdToVideo => Some(DVD_DEMUXER),
                Tool::BluRayToVideo => Some(BLURAY_PROTOCOL),
                _ => None,
            };
            let inputs = spec
                .inputs
                .iter()
                .map(|path| {
                    let probe_path = if tool == Tool::DvdToVideo {
                        plan::dvd_root(path)
                    } else {
                        path.clone()
                    };
                    let info =
                        ffmpeg::probe(ffmpeg, &probe_path, demuxer).map_err(JobError::Run)?;
                    Ok(Input {
                        path: path.clone(),
                        info,
                    })
                })
                .collect::<Result<Vec<_>, JobError>>()?;
            let mut job_options = opts.clone();
            if tool == Tool::Slideshow {
                job_options.slide_random_seed = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos() as u64;
            }
            let subtitle = readable_subtitle(opts.edit.subtitle.as_deref())?;
            if let Some(copy) = &subtitle {
                job_options.edit.subtitle = Some(copy.path().to_path_buf());
            }
            let plan = plan::build(tool, &inputs, out, &job_options)?;
            if matches!(tool, Tool::ExtractFrames | Tool::Split) {
                std::fs::create_dir_all(out).map_err(JobError::Io)?;
            }
            ffmpeg::run(ffmpeg, &plan, cancel, on_progress).map_err(JobError::Run)?;
            if tool == Tool::EditTags && ffmpeg::sibling_ffprobe(ffmpeg).is_some() {
                let saved = ffmpeg::probe(ffmpeg, out, None).map_err(JobError::Run)?;
                crate::tagging::verify_saved(&inputs[0].info, &saved, &opts.media_tools)?;
            }
            Ok(())
        }
    }
}
