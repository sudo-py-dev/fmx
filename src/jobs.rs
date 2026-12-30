//! Job specs, their errors, and turning a selection into jobs with
//! collision-free output names.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::catalog::{InputArity, InputKind, Tool};
use crate::cso::CsoError;
use crate::docs;
use crate::externals::External;
use crate::i18n::{tr, trf};
use crate::imaging::ImageError;
use crate::options::{self, Options};
use crate::plan::{self, PlanError};
use crate::process::RunError;

/// Everything a worker needs to run one job; immutable once queued.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JobSpec {
    pub tool: Tool,
    pub inputs: Vec<PathBuf>,
    /// Source address for the downloader.
    #[serde(default)]
    pub url: Option<String>,
    /// Final file, or the destination directory for multi-file tools.
    pub output: PathBuf,
    pub options: Options,
}

impl JobSpec {
    pub fn validate(&self) -> Result<(), JobError> {
        self.options.validate(self.tool)?;
        if self.tool == Tool::AddSubtitles && self.options.edit.subtitle.is_none() {
            return Err(PlanError::NoSubtitleFile.into());
        }
        if self.tool == Tool::Download {
            let url = self.url.as_deref().ok_or(JobError::BadUrl)?;
            if !docs::is_web_url(url) {
                return Err(JobError::BadUrl);
            }
        } else {
            let count = self.inputs.len();
            let arity = self.tool.arity();
            let count_error =
                |needed| JobError::Plan(PlanError::WrongInputCount { needed, got: count });
            match arity {
                InputArity::EachFile if count != 1 => return Err(count_error(1)),
                InputArity::AllAtLeast(n) if count < n => return Err(count_error(n)),
                InputArity::Exactly(n) if count != n => return Err(count_error(n)),
                _ => {}
            }
            for input in &self.inputs {
                let s = input.to_string_lossy();
                if s.is_empty() || s.contains('\0') || s.chars().any(|c| c.is_control()) {
                    return Err(JobError::Io(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "invalid input path",
                    )));
                }
            }
        }
        let out_str = self.output.to_string_lossy();
        if out_str.is_empty() || out_str.contains('\0') || out_str.chars().any(|c| c.is_control()) {
            return Err(JobError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid output path",
            )));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum JobError {
    Missing(External),
    Plan(PlanError),
    Run(RunError),
    /// yt-dlp failed; most often the site changed and yt-dlp needs updating.
    DownloadFailed(RunError),
    Image(ImageError),
    Cso(CsoError),
    Office(crate::office::OfficeError),
    Io(std::io::Error),
    BadUrl,
    SubtitleMatchMissing(PathBuf),
    SubtitleMatchAmbiguous(PathBuf),
    NoOutput,
    /// The destination folder is gone, so the finished file has nowhere to go.
    OutputMissing(PathBuf),
    /// The destination folder cannot be written to.
    OutputUnwritable(PathBuf),
    /// The screen recorder could not start; the message says why.
    Recorder(String),
    /// A recording ended early, and what it had by then was saved.
    RecordingCut(Box<JobError>),
    /// These CD tracks could not be read; the others were saved.
    TracksFailed(String),
}

impl JobError {
    pub fn is_cancelled(&self) -> bool {
        matches!(
            self,
            Self::Run(RunError::Cancelled)
                | Self::Cso(CsoError::Cancelled)
                | Self::Image(ImageError::Cancelled)
        )
    }
}

impl fmt::Display for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(ext) => {
                f.write_str(&trf("error.missing_program", &[("program", &ext.name())]))
            }
            Self::Plan(e) => e.fmt(f),
            Self::Run(e) => e.fmt(f),
            // The advice comes first: the queue shows only the first line.
            Self::DownloadFailed(e) => write!(f, "{}\n{e}", tr("error.download_failed")),
            Self::Image(e) => e.fmt(f),
            Self::Cso(e) => e.fmt(f),
            Self::Office(e) => e.fmt(f),
            Self::Io(e) => f.write_str(&trf("error.io", &[("error", e)])),
            Self::BadUrl => f.write_str(tr("error.bad_url")),
            Self::SubtitleMatchMissing(path) => f.write_str(&trf(
                "error.subtitle_match_missing",
                &[("file", &path.display())],
            )),
            Self::SubtitleMatchAmbiguous(path) => f.write_str(&trf(
                "error.subtitle_match_ambiguous",
                &[("file", &path.display())],
            )),
            Self::NoOutput => f.write_str(tr("error.no_output")),
            Self::OutputMissing(path) => {
                f.write_str(&trf("error.output_missing", &[("folder", &path.display())]))
            }
            Self::OutputUnwritable(path) => f.write_str(&trf(
                "error.output_unwritable",
                &[("folder", &path.display())],
            )),
            Self::Recorder(e) => f.write_str(e),
            Self::RecordingCut(e) => write!(f, "{}\n{e}", tr("error.recording_cut")),
            Self::TracksFailed(tracks) => {
                f.write_str(&trf("error.tracks_failed", &[("tracks", tracks)]))
            }
        }
    }
}

impl std::error::Error for JobError {}

impl From<PlanError> for JobError {
    fn from(e: PlanError) -> Self {
        Self::Plan(e)
    }
}

/// Whether a tool writes one file (with this extension) or a folder of files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputKind {
    /// Inspection has no destination and cannot be queued.
    None,
    File(&'static str),
    Dir,
    /// The tool names its own files inside the output folder (downloads).
    Into,
}

/// Determines whether the tool writes a file, a directory, or into a directory.
/// `first_input` supplies the source format for tools that preserve it.
pub fn output_kind(tool: Tool, first_input: Option<&Path>, opts: &Options) -> OutputKind {
    let first = first_input.unwrap_or(Path::new(""));
    OutputKind::File(match tool {
        Tool::ToVideo(f) => f.ext(),
        Tool::Reverse | Tool::Fade => {
            let ext = first
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default();
            if crate::catalog::AUDIO_EXTENSIONS
                .iter()
                .any(|a| a.eq_ignore_ascii_case(ext))
            {
                "flac"
            } else {
                "mkv"
            }
        }
        Tool::Stabilize | Tool::Denoise | Tool::Sharpen | Tool::WaveformVideo => "mp4",
        Tool::AudioDenoise | Tool::TrimSilence | Tool::Karaoke => "flac",
        Tool::ThumbnailSheet => "png",
        Tool::EditTags => opts.media_tools.tag_format.ext(),
        Tool::ToDevice(_) => "mp4",
        Tool::ToAudio(f) => f.ext(),
        Tool::RemoveImageMetadata => "png",
        Tool::MediaInfo => return OutputKind::None,
        Tool::JoinImages => "png",
        Tool::PdfToExcel => "xlsx",
        Tool::BluRayToVideo => opts.disc_video_format.ext(),
        Tool::DiscToIso => "iso",
        Tool::AddSubtitles => "mkv",
        Tool::ExtractSubtitles => "srt",
        Tool::Crop => plan::same_format(first).ext(),
        Tool::ToImage(f) => f.ext(),
        Tool::ToEbook(f) => f.ext(),
        Tool::ImagesToPdf | Tool::PdfMerge | Tool::PdfCompress | Tool::OfficeToPdf => "pdf",
        Tool::PdfToText => "txt",
        Tool::PdfToHtml => "html",
        Tool::PdfToWord => "docx",
        Tool::JoinVideo | Tool::Slideshow | Tool::Compress | Tool::VideoMix => "mp4",
        Tool::JoinAudio | Tool::AudioMix => opts.join_audio_format.ext(),
        Tool::Mux | Tool::Repair => "mkv",
        Tool::Record => opts.record.format.ext(),
        Tool::RecordAudio => opts.sound_format.ext(),
        Tool::Screenshot => opts.screenshot.format.ext(),
        Tool::DvdToVideo => opts.disc_video_format.ext(),
        Tool::FolderToIso | Tool::CsoToIso => "iso",
        Tool::IsoToCso => "cso",
        Tool::Rotate | Tool::Speed | Tool::Delogo => plan::same_format(first).ext(),
        // Copy-only tools keep the source container (Matroska holds anything else).
        Tool::Trim | Tool::RemoveAudio | Tool::Normalize | Tool::Volume => {
            plan::copy_container_ext(first)
        }
        Tool::ExtractFrames
        | Tool::Split
        | Tool::PdfToImages
        | Tool::PdfSplit
        | Tool::CdToAudio => {
            return OutputKind::Dir;
        }
        Tool::Download => return OutputKind::Into,
    })
}

/// Returns the default name suffix for output generated by a tool.
fn suffix(tool: Tool) -> &'static str {
    match tool {
        Tool::JoinVideo | Tool::JoinAudio | Tool::PdfMerge => "_joined",
        Tool::Slideshow => "_slideshow",
        Tool::Mux => "_muxed",
        Tool::AudioMix | Tool::VideoMix => "_mix",
        Tool::Trim => "_trim",
        Tool::Split => "_parts",
        Tool::Compress | Tool::PdfCompress => "_small",
        Tool::RemoveAudio => "_noaudio",
        Tool::Delogo => "_delogo",
        Tool::Crop => "_crop",
        Tool::JoinImages => "_joined",
        Tool::AddSubtitles => "_subs",
        Tool::ExtractFrames => "_frames",
        Tool::PdfToImages | Tool::PdfSplit => "_pages",
        Tool::CdToAudio => "_tracks",
        Tool::Rotate => "_rotated",
        Tool::Speed => "_speed",
        Tool::Volume => "_volume",
        Tool::Normalize => "_normalized",
        Tool::Reverse => "_reverse",
        Tool::Fade => "_fade",
        Tool::Stabilize => "_stabilize",
        Tool::Denoise => "_denoise",
        Tool::Sharpen => "_sharpen",
        Tool::AudioDenoise => "_audio_denoise",
        Tool::TrimSilence => "_trim_silence",
        Tool::Karaoke => "_karaoke",
        Tool::ThumbnailSheet => "_thumbnail_sheet",
        Tool::WaveformVideo => "_waveform_video",
        Tool::EditTags => "_edit_tags",
        Tool::RemoveImageMetadata => "_private",
        Tool::Repair => "_fixed",
        _ => "",
    }
}

/// Picks `dir/stem{suffix}.ext`, adding ` (n)` until the name is free on disk
/// and not already claimed by another queued job.
pub fn allocate_output(
    dir: &Path,
    stem: &str,
    suffix: &str,
    ext: Option<&str>,
    claimed: &mut HashSet<PathBuf>,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    OutputAllocator::new(claimed).allocate(dir, stem, suffix, ext, exists)
}

/// Remembers collision searches for one batch. Claims are retained for the
/// entire batch, and every new candidate is still checked against disk.
pub struct OutputAllocator<'a> {
    claimed: &'a mut HashSet<PathBuf>,
    next_suffix: HashMap<(PathBuf, Option<String>), u64>,
    /// The claimed names as [`fold_case`] writes them, on systems whose disks
    /// see "A.mp4" and "a.mp4" as one file.
    folded: Option<HashSet<PathBuf>>,
}

impl<'a> OutputAllocator<'a> {
    pub fn new(claimed: &'a mut HashSet<PathBuf>) -> Self {
        Self::with_case(claimed, cfg!(any(windows, target_os = "macos")))
    }

    fn with_case(claimed: &'a mut HashSet<PathBuf>, ignore_case: bool) -> Self {
        let folded = ignore_case.then(|| claimed.iter().map(|p| fold_case(p)).collect());
        Self {
            claimed,
            next_suffix: HashMap::new(),
            folded,
        }
    }

    fn is_claimed(&self, path: &Path) -> bool {
        match &self.folded {
            Some(names) => names.contains(&fold_case(path)),
            None => self.claimed.contains(path),
        }
    }

    pub fn allocate(
        &mut self,
        dir: &Path,
        stem: &str,
        suffix: &str,
        ext: Option<&str>,
        exists: impl Fn(&Path) -> bool,
    ) -> PathBuf {
        let base = format!("{stem}{suffix}");
        // Names that are one file on the disk also share their counter.
        let family = if self.folded.is_some() {
            (fold_case(&dir.join(&base)), ext.map(str::to_lowercase))
        } else {
            (dir.join(&base), ext.map(str::to_owned))
        };
        let mut next = self.next_suffix.get(&family).copied().unwrap_or(0);
        loop {
            let counter = if next == 0 {
                String::new()
            } else {
                format!(" ({next})")
            };
            let name = match ext {
                Some(ext) => format!("{base}{counter}.{ext}"),
                None => format!("{base}{counter}"),
            };
            let path = dir.join(name);
            next += 1;
            if !self.is_claimed(&path) && !exists(&path) {
                self.next_suffix.insert(family, next);
                if let Some(names) = &mut self.folded {
                    names.insert(fold_case(&path));
                }
                self.claimed.insert(path.clone());
                return path;
            }
        }
    }
}

/// Gives a loaded or repeated job an output name that is still free.
pub fn fresh_output(spec: &JobSpec, allocator: &mut OutputAllocator<'_>) -> PathBuf {
    if spec.tool == Tool::Download {
        return spec.output.clone();
    }
    let dir = spec.output.parent().unwrap_or(Path::new("."));
    let stem = spec
        .output
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = spec
        .output
        .extension()
        .map(|e| e.to_string_lossy().into_owned());
    allocator.allocate(dir, &stem, "", ext.as_deref(), Path::exists)
}

/// Names for jobs that are tried again. One whose name is taken by now (a file
/// appeared after it was queued, or a newer job took it) gets a fresh name, so
/// Retry cannot hit the same collision forever.
pub fn fresh_outputs<I>(
    jobs: Vec<(I, JobSpec)>,
    mut claimed: HashSet<PathBuf>,
) -> Vec<(I, PathBuf)> {
    let mut allocator = OutputAllocator::new(&mut claimed);
    jobs.into_iter()
        .map(|(id, spec)| (id, fresh_output(&spec, &mut allocator)))
        .collect()
}

/// A path in lower case. It stays a path, so "a/./b" still equals "a/b".
fn fold_case(path: &Path) -> PathBuf {
    path.to_string_lossy().to_lowercase().into()
}

/// Sortable local capture time, with milliseconds and filesystem-safe separators.
/// `allocate_output` also handles captures queued in the same millisecond.
fn capture_stem(prefix: &str, at: &jiff::ZonedDateTime) -> String {
    format!("{prefix}_{}", at.strftime("%Y-%m-%d_%H-%M-%S%.3f"))
}

/// Where tools without a source file (downloads, recordings) save by default.
/// The desktop names these folders, in the person's own language.
fn default_dir(named: Option<PathBuf>, usual: &str) -> PathBuf {
    let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let preferred = named.unwrap_or_else(|| home.join(usual));
    if preferred.is_dir() { preferred } else { home }
}

/// The usual folder name for a tool with no source file. This does not touch
/// the filesystem, so the ready screen can classify a tool while drawing.
pub fn default_output_folder_name(tool: Tool) -> Option<&'static str> {
    Some(match tool {
        Tool::Download => "Downloads",
        Tool::Screenshot => "Pictures",
        Tool::Record | Tool::DiscToIso => "Videos",
        Tool::RecordAudio | Tool::CdToAudio => "Music",
        _ => return None,
    })
}

/// The folder a tool with no source file saves to when no output folder is
/// set, or `None` when the tool saves beside its source files.
pub fn default_output_dir(tool: Tool) -> Option<PathBuf> {
    let usual = default_output_folder_name(tool)?;
    let named = match tool {
        Tool::Download => dirs::download_dir(),
        Tool::Screenshot => dirs::picture_dir(),
        Tool::Record | Tool::DiscToIso => dirs::video_dir(),
        Tool::RecordAudio | Tool::CdToAudio => dirs::audio_dir(),
        _ => return None,
    };
    Some(default_dir(named, usual))
}

/// Whether this tool writes beside a local source file when no folder is chosen.
pub fn saves_beside_source(tool: Tool) -> bool {
    default_output_folder_name(tool).is_none() && tool.input_kind() != InputKind::Device
}

/// The folder one job writes into: the chosen folder, the tool's default
/// folder, or the source file's own folder.
pub fn job_output_dir(
    tool: Tool,
    output_dir: Option<&Path>,
    first_input: Option<&Path>,
) -> Result<PathBuf, JobError> {
    if let Some(dir) = output_dir {
        return Ok(dir.to_path_buf());
    }
    if let Some(dir) = default_output_dir(tool) {
        return Ok(dir);
    }
    let input = first_input.ok_or_else(|| JobError::OutputMissing(PathBuf::from(".")))?;
    let absolute = std::path::absolute(input).unwrap_or_else(|_| input.to_path_buf());
    let input = absolute.as_path();
    let parent = input
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| JobError::OutputMissing(input.to_path_buf()))?;
    if !parent.is_dir() {
        return Err(JobError::OutputMissing(parent.to_path_buf()));
    }
    Ok(parent.to_path_buf())
}

/// Makes sure `dir` can receive finished files. A chosen folder is created
/// when it is missing; a source folder must already exist.
pub fn prepare_output_dir(dir: &Path, create_missing: bool) -> Result<(), JobError> {
    if dir.as_os_str().is_empty() {
        return Err(JobError::OutputMissing(dir.to_path_buf()));
    }
    if !dir.exists() {
        if create_missing {
            std::fs::create_dir_all(dir)
                .map_err(|_| JobError::OutputUnwritable(dir.to_path_buf()))?;
        } else {
            return Err(JobError::OutputMissing(dir.to_path_buf()));
        }
    }
    if !dir.is_dir() {
        return Err(JobError::OutputMissing(dir.to_path_buf()));
    }
    match tempfile::Builder::new()
        .prefix(".fmx-write-")
        .tempfile_in(dir)
    {
        Ok(_) => Ok(()),
        Err(_) => Err(JobError::OutputUnwritable(dir.to_path_buf())),
    }
}

/// What the user selected for one batch.
pub struct Selection<'a> {
    pub tool: Tool,
    pub files: &'a [PathBuf],
    pub url: &'a str,
    pub output_dir: Option<&'a Path>,
    pub options: &'a Options,
}

/// Match exact stems in each video's directory. Multiple formats with the same
/// stem are ambiguous, so never pick a track based on directory iteration order.
fn match_subtitles(files: &[PathBuf]) -> Result<Vec<PathBuf>, JobError> {
    let mut directories: HashMap<PathBuf, HashMap<OsString, Vec<PathBuf>>> = HashMap::new();
    let mut matches = Vec::with_capacity(files.len());
    for video in files {
        let dir = video.parent().unwrap_or(Path::new("."));
        let subtitles = match directories.entry(dir.to_path_buf()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let mut subtitles: HashMap<OsString, Vec<PathBuf>> = HashMap::new();
                for entry in std::fs::read_dir(dir).map_err(JobError::Io)? {
                    let entry = entry.map_err(JobError::Io)?;
                    let path = entry.path();
                    if path.is_file()
                        && path
                            .extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| {
                                ["srt", "ass", "ssa", "vtt"]
                                    .iter()
                                    .any(|supported| supported.eq_ignore_ascii_case(ext))
                            })
                        && let Some(stem) = path.file_stem()
                    {
                        subtitles.entry(stem.to_os_string()).or_default().push(path);
                    }
                }
                entry.insert(subtitles)
            }
        };
        let candidates = video.file_stem().and_then(|stem| subtitles.get(stem));
        match candidates.map(Vec::as_slice) {
            Some([subtitle]) => matches.push(subtitle.clone()),
            Some([_, _, ..]) => return Err(JobError::SubtitleMatchAmbiguous(video.clone())),
            _ => return Err(JobError::SubtitleMatchMissing(video.clone())),
        }
    }
    Ok(matches)
}

/// Groups the selection into job specs according to the tool's arity.
///
/// Allocated output paths are added to `claimed` to avoid name collisions.
/// Recordings use the Music or Videos folder by default when it exists, or the
/// home directory otherwise (or the current directory if no home is found).
/// A download uses its destination directory directly.
///
/// Returns an error for invalid options, a non-web download URL, an invalid
/// input count, or a destination folder that is missing or not writable.
pub fn plan_jobs(
    sel: &Selection<'_>,
    claimed: &mut HashSet<PathBuf>,
) -> Result<Vec<JobSpec>, JobError> {
    if sel.tool == Tool::MediaInfo {
        return Err(PlanError::UnsupportedTool.into());
    }
    sel.options.validate(sel.tool)?;
    let tool = sel.tool;
    let spec = |inputs: Vec<PathBuf>, url: Option<String>, output: PathBuf| JobSpec {
        tool,
        inputs,
        url,
        output,
        options: sel.options.clone(),
    };
    match tool {
        Tool::Download => {
            // Only tools without a source file have a folder of their own.
            let dir = job_output_dir(tool, sel.output_dir, None)?;
            if !docs::is_web_url(sel.url) {
                return Err(JobError::BadUrl);
            }
            prepare_output_dir(&dir, true)?;
            return Ok(vec![spec(Vec::new(), Some(sel.url.trim().to_owned()), dir)]);
        }
        Tool::Screenshot => {
            let dir = job_output_dir(tool, sel.output_dir, None)?;
            prepare_output_dir(&dir, true)?;
            let output = allocate_output(
                &dir,
                &capture_stem("screenshot", &jiff::ZonedDateTime::now()),
                "",
                Some(sel.options.screenshot.format.ext()),
                claimed,
                Path::exists,
            );
            return Ok(vec![spec(Vec::new(), None, output)]);
        }
        Tool::Record | Tool::RecordAudio => {
            let dir = job_output_dir(tool, sel.output_dir, None)?;
            prepare_output_dir(&dir, true)?;
            let audio = sel.tool == Tool::RecordAudio;
            let output = allocate_output(
                &dir,
                &capture_stem(
                    if audio {
                        "sound_recording"
                    } else {
                        "screen_recording"
                    },
                    &jiff::ZonedDateTime::now(),
                ),
                "",
                Some(if audio {
                    sel.options.sound_format.ext()
                } else {
                    sel.options.record.format.ext()
                }),
                claimed,
                Path::exists,
            );
            return Ok(vec![spec(Vec::new(), None, output)]);
        }
        _ => {}
    }
    // Absolute paths can never be mistaken for command-line options.
    let files: Vec<PathBuf> = sel
        .files
        .iter()
        .map(|f| std::path::absolute(f).unwrap_or_else(|_| f.clone()))
        .collect();
    let count_error = |needed| PlanError::WrongInputCount {
        needed,
        got: files.len(),
    };
    let groups: Vec<Vec<PathBuf>> = match tool.arity() {
        InputArity::EachFile if files.is_empty() => return Err(count_error(1).into()),
        InputArity::EachFile => files.iter().map(|f| vec![f.clone()]).collect(),
        InputArity::AllAtLeast(n) if files.len() < n => return Err(count_error(n).into()),
        InputArity::Exactly(n) if files.len() != n => return Err(count_error(n).into()),
        _ => vec![files.clone()],
    };
    // Resolve the entire batch before claiming outputs or queueing any jobs.
    let subtitles = if tool == Tool::AddSubtitles && sel.options.edit.match_subtitles {
        Some(match_subtitles(&files)?)
    } else {
        None
    };
    let mut allocator = OutputAllocator::new(claimed);
    let mut jobs = Vec::with_capacity(groups.len());
    for (index, inputs) in groups.into_iter().enumerate() {
        let first = inputs
            .first()
            .ok_or(PlanError::WrongInputCount { needed: 1, got: 0 })?;
        let dir = job_output_dir(tool, sel.output_dir, Some(first))?;
        prepare_output_dir(&dir, sel.output_dir.is_some())?;
        let stem = match first.file_stem() {
            Some(s) => s.to_string_lossy().into_owned(),
            // Devices and roots such as `/dev/cdrom` or `/` have no usable stem.
            None => "disc".to_owned(),
        };
        let ext = match output_kind(tool, Some(first), sel.options) {
            OutputKind::File(ext) => Some(ext),
            OutputKind::Dir | OutputKind::Into => None,
            OutputKind::None => continue,
        };
        let tag = format!(
            "{}{}",
            suffix(tool),
            options::sanitize_name_tag(&sel.options.name_tag)
        );
        let output = allocator.allocate(&dir, &stem, &tag, ext, Path::exists);
        let mut job = spec(inputs, None, output);
        if let Some(subtitles) = &subtitles {
            job.options.edit.subtitle = Some(subtitles[index].clone());
            job.options.edit.match_subtitles = false;
        }
        jobs.push(job);
    }
    Ok(jobs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{AudioFormat, ImageFormat};

    fn select<'a>(
        tool: Tool,
        files: &'a [PathBuf],
        out: Option<&'a Path>,
        opts: &'a Options,
    ) -> Selection<'a> {
        Selection {
            tool,
            files,
            url: "",
            output_dir: out,
            options: opts,
        }
    }

    fn scratch_file(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, b"x").unwrap();
        path
    }

    /// Run by the next test with its own desktop settings.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "a helper of the next test"]
    fn print_default_folders() {
        for tool in [
            Tool::Download,
            Tool::Screenshot,
            Tool::Record,
            Tool::RecordAudio,
            Tool::CdToAudio,
            Tool::DiscToIso,
        ] {
            println!("[{}]", default_output_dir(tool).unwrap().display());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn default_folders_are_the_ones_the_desktop_names() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".config");
        std::fs::create_dir(&config).unwrap();
        let mut settings = String::new();
        let names = ["הורדות", "תמונות", "סרטונים", "מוזיקה"];
        for (kind, name) in ["DOWNLOAD", "PICTURES", "VIDEOS", "MUSIC"]
            .iter()
            .zip(names)
        {
            settings.push_str(&format!("XDG_{kind}_DIR=\"$HOME/{name}\"\n"));
            std::fs::create_dir(home.path().join(name)).unwrap();
        }
        std::fs::write(config.join("user-dirs.dirs"), settings).unwrap();
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "jobs::tests::print_default_folders"])
            .args(["--ignored", "--nocapture"])
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", &config)
            .output()
            .unwrap();
        let text = String::from_utf8(run.stdout).unwrap();
        for name in names {
            let folder = format!("[{}]", home.path().join(name).display());
            assert!(text.contains(&folder), "{folder} is not in {text}");
        }
    }

    #[test]
    fn sound_recorder_allocates_audio_without_source_files() {
        let opts = Options {
            sound_format: AudioFormat::Flac,
            ..Options::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let jobs = plan_jobs(
            &select(Tool::RecordAudio, &[], Some(dir.path()), &opts),
            &mut HashSet::new(),
        )
        .unwrap();
        assert_eq!(jobs.len(), 1);
        assert!(jobs[0].inputs.is_empty());
        assert_eq!(jobs[0].output.extension().unwrap(), "flac");
        assert!(
            jobs[0]
                .output
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("sound_recording_")
        );
        jobs[0].validate().unwrap();
    }

    #[test]
    fn allocation_skips_existing_and_claimed_names() {
        let mut claimed = HashSet::new();
        let taken = PathBuf::from("/out/clip.mp4");
        let first = allocate_output(
            Path::new("/out"),
            "clip",
            "",
            Some("mp4"),
            &mut claimed,
            |p| p == taken,
        );
        assert_eq!(first, PathBuf::from("/out/clip (1).mp4"));
        let second = allocate_output(
            Path::new("/out"),
            "clip",
            "",
            Some("mp4"),
            &mut claimed,
            |p| p == taken,
        );
        assert_eq!(second, PathBuf::from("/out/clip (2).mp4"));
    }

    /// Windows and macOS disks see "A.mp4" and "a.mp4" as one file.
    #[test]
    fn names_that_differ_only_in_case_collide_where_the_disk_ignores_case() {
        let dir = Path::new("/out");
        for (ignore_case, second) in [(true, "a (1).mp4"), (false, "a.mp4")] {
            let mut claimed = HashSet::new();
            let mut allocator = OutputAllocator::with_case(&mut claimed, ignore_case);
            let mut allocate = |stem| allocator.allocate(dir, stem, "", Some("mp4"), |_| false);
            assert_eq!(allocate("A"), dir.join("A.mp4"));
            assert_eq!(allocate("a"), dir.join(second));
        }
        // A name claimed by an earlier batch counts too.
        let mut claimed = HashSet::from([dir.join("Clip.MP4")]);
        let mut allocator = OutputAllocator::with_case(&mut claimed, true);
        assert_eq!(
            allocator.allocate(dir, "clip", "", Some("mp4"), |_| false),
            dir.join("clip (1).mp4")
        );
        // Two ways to write the same folder are one folder.
        assert_eq!(
            allocator.allocate(Path::new("/./out"), "CLIP", "", Some("mp4"), |_| false),
            Path::new("/out/CLIP (2).mp4")
        );
    }

    #[test]
    fn names_that_differ_in_case_share_one_counter() {
        let mut claimed = HashSet::new();
        let mut allocator = OutputAllocator::with_case(&mut claimed, true);
        let probes = std::cell::Cell::new(0);
        let dir = Path::new("/out");
        for (n, stem) in ["clip", "Clip", "cLip", "CLIP"].into_iter().enumerate() {
            allocator.allocate(dir, stem, "", Some("mp4"), |_| {
                probes.set(probes.get() + 1);
                false
            });
            let family = (dir.join("clip"), Some("mp4".to_owned()));
            assert_eq!(allocator.next_suffix[&family], n as u64 + 1);
        }
        assert_eq!((probes.get(), allocator.next_suffix.len()), (4, 1));
    }

    #[test]
    fn batch_allocation_does_not_rescan_collisions() {
        use std::cell::Cell;

        let mut claimed = HashSet::new();
        let mut allocator = OutputAllocator::new(&mut claimed);
        let dir = Path::new("/out");
        let probes = Cell::new(0);
        let existing: HashSet<_> = std::iter::once(dir.join("clip.mp4"))
            .chain((1..1000).map(|n| dir.join(format!("clip ({n}).mp4"))))
            .collect();
        for n in 1000..2000 {
            let output = allocator.allocate(dir, "clip", "", Some("mp4"), |p| {
                probes.set(probes.get() + 1);
                existing.contains(p)
            });
            assert_eq!(output, dir.join(format!("clip ({n}).mp4")));
        }
        assert_eq!(probes.get(), 2000);
        assert_eq!(claimed.len(), 1000);
    }

    #[test]
    fn batch_allocation_checks_overlapping_families_and_extensions() {
        let dir = Path::new("/out");
        let mut claimed = HashSet::from([dir.join("clip (2).mp4")]);
        let mut allocator = OutputAllocator::new(&mut claimed);
        let mut allocate =
            |stem, suffix, ext| allocator.allocate(dir, stem, suffix, ext, |_| false);
        assert_eq!(
            allocate("clip (1)", "", Some("mp4")),
            dir.join("clip (1).mp4")
        );
        assert_eq!(allocate("clip", "", Some("mp4")), dir.join("clip.mp4"));
        assert_eq!(allocate("cli", "p", Some("mp4")), dir.join("clip (3).mp4"));
        assert_eq!(allocate("clip", "", Some("png")), dir.join("clip.png"));
        assert_eq!(allocate("clip", "", None), dir.join("clip"));
        assert_eq!(
            allocate("clip (3)", "", Some("mp4")),
            dir.join("clip (3) (1).mp4")
        );
        assert_eq!(allocate("clip", "", Some("mp4")), dir.join("clip (4).mp4"));
        assert_eq!(
            allocator.allocate(Path::new("/other"), "clip", "", Some("mp4"), |_| false),
            Path::new("/other/clip.mp4")
        );
    }

    #[test]
    fn capture_names_include_time_and_handle_collisions() {
        let at = "2026-10-30T09:05:07.123+02:00"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .to_zoned_datetime(jiff::tz::TimeZone::system());
        for prefix in ["screen_recording", "screenshot"] {
            let stem = capture_stem(prefix, &at);
            assert_eq!(
                stem,
                format!("{prefix}_{}", at.strftime("%Y-%m-%d_%H-%M-%S%.3f"))
            );
            assert!(stem.ends_with(".123"));
            assert!(!stem.contains(':'));
            let mut claimed = HashSet::new();
            let dir = Path::new("/captures");
            let existing = dir.join(format!("{stem}.mp4"));
            let first =
                allocate_output(dir, &stem, "", Some("mp4"), &mut claimed, |p| p == existing);
            let second =
                allocate_output(dir, &stem, "", Some("mp4"), &mut claimed, |p| p == existing);
            assert_eq!(first, dir.join(format!("{stem} (1).mp4")));
            assert_eq!(second, dir.join(format!("{stem} (2).mp4")));
        }
    }

    #[test]
    fn capture_stem_has_a_fixed_shape() {
        let at = "2026-10-30T09:05:07.123+02:00"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .to_zoned_datetime(jiff::tz::TimeZone::UTC);
        assert_eq!(
            capture_stem("screenshot", &at),
            "screenshot_2026-10-30_07-05-07.123"
        );
    }

    #[test]
    fn each_file_tools_make_one_job_per_file() {
        let src = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let files = vec![
            scratch_file(src.path(), "x.mkv"),
            scratch_file(src.path(), "y.avi"),
        ];
        let opts = Options::default();
        let jobs = plan_jobs(
            &select(
                Tool::ToAudio(AudioFormat::Flac),
                &files,
                Some(out.path()),
                &opts,
            ),
            &mut HashSet::new(),
        )
        .expect("jobs");
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].output, out.path().join("x.flac"));
    }

    #[test]
    fn subtitle_matching_resolves_each_job_and_survives_serialization() {
        let root = tempfile::tempdir().unwrap();
        let subdir = root.path().join("season");
        std::fs::create_dir(&subdir).unwrap();
        let videos = vec![root.path().join("one.mp4"), subdir.join("two.mkv")];
        let subtitles = [root.path().join("one.SRT"), subdir.join("two.ass")];
        for path in videos.iter().chain(subtitles.iter()) {
            std::fs::write(path, b"").unwrap();
        }
        let mut opts = Options::default();
        opts.edit.match_subtitles = true;
        opts.edit.subtitle = Some(root.path().join("manual.srt"));
        let jobs = plan_jobs(
            &select(Tool::AddSubtitles, &videos, None, &opts),
            &mut HashSet::new(),
        )
        .unwrap();
        let restored: Vec<JobSpec> =
            serde_json::from_str(&serde_json::to_string(&jobs).unwrap()).unwrap();
        assert_eq!(restored.len(), 2);
        for (job, subtitle) in restored.iter().zip(subtitles) {
            assert_eq!(job.options.edit.subtitle.as_ref(), Some(&subtitle));
            assert!(!job.options.edit.match_subtitles);
            job.validate().unwrap();
            let input = crate::plan::Input {
                path: job.inputs[0].clone(),
                info: crate::probe::MediaInfo {
                    has_video: true,
                    ..Default::default()
                },
            };
            let plan = crate::plan::build(job.tool, &[input], &job.output, &job.options).unwrap();
            assert!(plan.args.contains(&crate::plan::input_url(&subtitle, None)));
        }
    }

    #[test]
    fn subtitle_matching_rejects_missing_and_ambiguous_without_claiming_outputs() {
        let root = tempfile::tempdir().unwrap();
        let videos = vec![root.path().join("one.mp4"), root.path().join("two.mp4")];
        std::fs::write(root.path().join("one.srt"), b"").unwrap();
        // A different case and a language suffix do not match the stem.
        std::fs::write(root.path().join("Two.srt"), b"").unwrap();
        std::fs::write(root.path().join("two.en.srt"), b"").unwrap();
        let mut opts = Options::default();
        opts.edit.match_subtitles = true;
        let mut claimed = HashSet::new();
        assert!(
            matches!(plan_jobs(&select(Tool::AddSubtitles, &videos, None, &opts), &mut claimed), Err(JobError::SubtitleMatchMissing(path)) if path == videos[1])
        );
        assert!(claimed.is_empty());
        // Remove the case-mismatch fixture first: on case-insensitive filesystems,
        // writing `two.srt` over `Two.srt` preserves the original directory name.
        std::fs::remove_file(root.path().join("Two.srt")).unwrap();
        std::fs::write(root.path().join("two.srt"), b"").unwrap();
        std::fs::write(root.path().join("two.vtt"), b"").unwrap();
        assert!(
            matches!(plan_jobs(&select(Tool::AddSubtitles, &videos, None, &opts), &mut claimed), Err(JobError::SubtitleMatchAmbiguous(path)) if path == videos[1])
        );
        assert!(claimed.is_empty());
    }

    #[test]
    fn manual_subtitle_is_shared_by_all_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let videos = vec![
            scratch_file(dir.path(), "one.mp4"),
            scratch_file(dir.path(), "two.mp4"),
        ];
        let mut opts = Options::default();
        opts.edit.subtitle = Some(dir.path().join("subs.srt"));
        let jobs = plan_jobs(
            &select(Tool::AddSubtitles, &videos, None, &opts),
            &mut HashSet::new(),
        )
        .unwrap();
        assert_eq!(jobs.len(), 2);
        assert!(
            jobs.iter()
                .all(|job| job.options.edit.subtitle == opts.edit.subtitle)
        );
    }

    #[test]
    fn same_stem_inputs_get_distinct_outputs() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let files = vec![
            scratch_file(a.path(), "x.png"),
            scratch_file(b.path(), "x.bmp"),
        ];
        let opts = Options::default();
        let jobs = plan_jobs(
            &select(
                Tool::ToImage(ImageFormat::Webp),
                &files,
                Some(out.path()),
                &opts,
            ),
            &mut HashSet::new(),
        )
        .expect("jobs");
        assert_ne!(jobs[0].output, jobs[1].output);
    }

    #[test]
    fn join_makes_one_job_and_checks_count() {
        let dir = tempfile::tempdir().unwrap();
        let files = vec![
            scratch_file(dir.path(), "1.mp4"),
            scratch_file(dir.path(), "2.mp4"),
        ];
        let opts = Options::default();
        let jobs = plan_jobs(
            &select(Tool::JoinVideo, &files, None, &opts),
            &mut HashSet::new(),
        )
        .expect("jobs");
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].output, dir.path().join("1_joined.mp4"));
        let err = plan_jobs(
            &select(Tool::Mux, &files[..1], None, &opts),
            &mut HashSet::new(),
        );
        assert!(matches!(
            err,
            Err(JobError::Plan(PlanError::WrongInputCount {
                needed: 2,
                got: 1
            }))
        ));
    }

    #[test]
    fn name_tag_is_appended_safely() {
        let src = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let files = vec![scratch_file(src.path(), "x.mkv")];
        let opts = Options {
            name_tag: "_hd/../".into(),
            ..Options::default()
        };
        let jobs = plan_jobs(
            &select(
                Tool::ToAudio(AudioFormat::Mp3),
                &files,
                Some(out.path()),
                &opts,
            ),
            &mut HashSet::new(),
        )
        .expect("jobs");
        assert_eq!(jobs[0].output, out.path().join("x_hd.mp3"));
    }

    #[test]
    fn downloads_require_web_urls() {
        let opts = Options::default();
        let out = tempfile::tempdir().unwrap();
        let mut sel = select(Tool::Download, &[], Some(out.path()), &opts);
        sel.url = "ytsearch:x";
        assert!(matches!(
            plan_jobs(&sel, &mut HashSet::new()),
            Err(JobError::BadUrl)
        ));
        sel.url = " https://example.com/v ";
        let jobs = plan_jobs(&sel, &mut HashSet::new()).expect("jobs");
        assert_eq!(jobs[0].url.as_deref(), Some("https://example.com/v"));
        assert_eq!(jobs[0].output, out.path());
    }

    #[test]
    fn device_inputs_get_a_fallback_stem() {
        let files = vec![PathBuf::from("/")];
        let out = tempfile::tempdir().unwrap();
        let opts = Options::default();
        let jobs = plan_jobs(
            &select(Tool::CdToAudio, &files, Some(out.path()), &opts),
            &mut HashSet::new(),
        )
        .expect("jobs");
        assert_eq!(jobs[0].output, out.path().join("disc_tracks"));
    }

    #[test]
    fn output_kinds() {
        let opts = Options::default();
        assert_eq!(
            output_kind(Tool::Trim, Some(Path::new("a.webm")), &opts),
            OutputKind::File("webm")
        );
        assert_eq!(
            output_kind(Tool::Normalize, Some(Path::new("a.flac")), &opts),
            OutputKind::File("flac")
        );
        assert_eq!(
            output_kind(Tool::Trim, Some(Path::new("a.weird")), &opts),
            OutputKind::File("mkv")
        );
        assert_eq!(
            output_kind(Tool::ExtractFrames, Some(Path::new("a.mp4")), &opts),
            OutputKind::Dir
        );
        assert_eq!(output_kind(Tool::Download, None, &opts), OutputKind::Into);
    }

    #[test]
    fn specs_round_trip_through_json() {
        let dir = tempfile::tempdir().unwrap();
        let files = vec![scratch_file(dir.path(), "x.mkv")];
        let opts = Options::default();
        let jobs = plan_jobs(
            &select(Tool::Trim, &files, None, &opts),
            &mut HashSet::new(),
        )
        .expect("jobs");
        let text = serde_json::to_string(&jobs).expect("serialize");
        let back: Vec<JobSpec> = serde_json::from_str(&text).expect("parse");
        assert_eq!(back[0].output, jobs[0].output);
    }

    #[test]
    fn plan_jobs_rejects_invalid_inputs_and_options() {
        let files = vec![PathBuf::from("/a/x.mkv")];
        let mut opts = Options::default();
        opts.edit.trim_start = "vmm".into();
        let err = plan_jobs(
            &select(Tool::Trim, &files, None, &opts),
            &mut HashSet::new(),
        );
        assert!(matches!(
            err,
            Err(JobError::Plan(PlanError::BadTimestamp(_)))
        ));
    }

    #[test]
    fn job_spec_validate_catches_evil_inputs() {
        let mut spec = JobSpec {
            tool: Tool::Trim,
            inputs: vec![PathBuf::from("/a/x.mkv")],
            url: None,
            output: PathBuf::from("/a/x_trim.mkv"),
            options: Options::default(),
        };
        assert!(spec.validate().is_ok());

        spec.options.edit.trim_start = "vmm".into();
        assert!(spec.validate().is_err());

        spec.options.edit.trim_start.clear();
        spec.inputs = vec![PathBuf::from("/a/x\0evil.mkv")];
        assert!(spec.validate().is_err());

        spec.inputs = vec![PathBuf::from("/a/x.mkv")];
        spec.output = PathBuf::from("/a/x\0out.mkv");
        assert!(spec.validate().is_err());

        spec.output = PathBuf::from("/a/out.mkv");
        spec.tool = Tool::Download;
        spec.url = Some("not-a-url".into());
        assert!(spec.validate().is_err());

        spec.url = Some("https://example.com/video.mp4".into());
        assert!(spec.validate().is_ok());
    }

    #[test]
    fn same_folder_mode_writes_beside_each_source() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let files = vec![
            scratch_file(a.path(), "one.mkv"),
            scratch_file(b.path(), "two.mkv"),
        ];
        let opts = Options::default();
        let jobs = plan_jobs(
            &select(Tool::ToAudio(AudioFormat::Mp3), &files, None, &opts),
            &mut HashSet::new(),
        )
        .expect("jobs");
        assert_eq!(jobs[0].output, a.path().join("one.mp3"));
        assert_eq!(jobs[1].output, b.path().join("two.mp3"));
        assert!(saves_beside_source(Tool::ToAudio(AudioFormat::Mp3)));
        assert!(!saves_beside_source(Tool::Download));
    }

    #[test]
    fn a_relative_source_name_saves_beside_the_current_folder() {
        let dir = job_output_dir(Tool::Trim, None, Some(Path::new("clip.mkv"))).unwrap();
        assert_eq!(dir, std::env::current_dir().unwrap());
    }

    #[test]
    fn missing_inputs_keep_the_input_count_error() {
        let opts = Options::default();
        let err =
            plan_jobs(&select(Tool::Trim, &[], None, &opts), &mut HashSet::new()).unwrap_err();
        assert!(
            matches!(
                err,
                JobError::Plan(PlanError::WrongInputCount { needed: 1, got: 0 })
            ),
            "{err}"
        );
    }

    #[test]
    fn same_format_conversion_never_overwrites_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let input = scratch_file(dir.path(), "clip.mp4");
        let opts = Options::default();
        let jobs = plan_jobs(
            &select(
                Tool::ToVideo(crate::catalog::VideoFormat::Mp4),
                std::slice::from_ref(&input),
                None,
                &opts,
            ),
            &mut HashSet::new(),
        )
        .expect("jobs");
        assert_eq!(jobs[0].output, dir.path().join("clip (1).mp4"));
        assert_ne!(jobs[0].output, input);
    }

    #[test]
    fn existing_output_names_get_a_numbered_copy() {
        let dir = tempfile::tempdir().unwrap();
        let input = scratch_file(dir.path(), "clip.mkv");
        std::fs::write(dir.path().join("clip.mp3"), b"old").unwrap();
        let opts = Options::default();
        let jobs = plan_jobs(
            &select(
                Tool::ToAudio(AudioFormat::Mp3),
                std::slice::from_ref(&input),
                None,
                &opts,
            ),
            &mut HashSet::new(),
        )
        .expect("jobs");
        assert_eq!(jobs[0].output, dir.path().join("clip (1).mp3"));
        assert_eq!(std::fs::read(dir.path().join("clip.mp3")).unwrap(), b"old");
    }

    #[test]
    fn missing_source_folder_is_a_clear_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("gone").join("clip.mkv");
        let opts = Options::default();
        let err = plan_jobs(
            &select(Tool::Trim, std::slice::from_ref(&missing), None, &opts),
            &mut HashSet::new(),
        )
        .unwrap_err();
        assert!(matches!(err, JobError::OutputMissing(_)), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn unwritable_source_folder_is_a_clear_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let input = scratch_file(dir.path(), "clip.mkv");
        let mut perms = std::fs::metadata(dir.path()).unwrap().permissions();
        perms.set_mode(0o555);
        std::fs::set_permissions(dir.path(), perms).unwrap();
        let opts = Options::default();
        let err = plan_jobs(
            &select(Tool::Trim, std::slice::from_ref(&input), None, &opts),
            &mut HashSet::new(),
        );
        let mut restore = std::fs::metadata(dir.path()).unwrap().permissions();
        restore.set_mode(0o755);
        std::fs::set_permissions(dir.path(), restore).unwrap();
        assert!(matches!(err, Err(JobError::OutputUnwritable(_))), "{err:?}");
    }

    #[test]
    fn downloads_fall_back_to_the_downloads_folder() {
        let opts = Options::default();
        let mut sel = select(Tool::Download, &[], None, &opts);
        sel.url = "https://example.com/v";
        let jobs = plan_jobs(&sel, &mut HashSet::new()).expect("jobs");
        assert_eq!(jobs[0].output, default_output_dir(Tool::Download).unwrap());
        assert!(jobs[0].output.is_dir());
    }

    #[test]
    fn chosen_output_folder_is_created_when_missing() {
        let root = tempfile::tempdir().unwrap();
        let input = scratch_file(root.path(), "clip.mkv");
        let out = root.path().join("new-out");
        let opts = Options::default();
        let jobs = plan_jobs(
            &select(Tool::Trim, std::slice::from_ref(&input), Some(&out), &opts),
            &mut HashSet::new(),
        )
        .expect("jobs");
        assert!(out.is_dir());
        assert_eq!(jobs[0].output.parent(), Some(out.as_path()));
    }

    #[test]
    fn disc_tools_do_not_write_beside_the_device() {
        let dir = job_output_dir(Tool::CdToAudio, None, Some(Path::new("/dev/cdrom"))).unwrap();
        assert_ne!(dir, PathBuf::from("/dev"));
        assert_eq!(dir, default_output_dir(Tool::CdToAudio).unwrap());
    }
}

#[cfg(test)]
mod inspection_tests {
    use super::*;
    #[test]
    fn inspection_has_no_output_and_cannot_allocate_a_job() {
        let opts = Options::default();
        assert_eq!(output_kind(Tool::MediaInfo, None, &opts), OutputKind::None);
        let paths = [PathBuf::from("clip.mp4")];
        let selection = Selection {
            tool: Tool::MediaInfo,
            files: &paths,
            url: "",
            output_dir: None,
            options: &opts,
        };
        let mut claimed = HashSet::new();
        assert!(matches!(
            plan_jobs(&selection, &mut claimed),
            Err(JobError::Plan(PlanError::UnsupportedTool))
        ));
        assert!(claimed.is_empty());
        assert_eq!(
            output_kind(
                Tool::RemoveImageMetadata,
                Some(Path::new("photo.jpg")),
                &opts
            ),
            OutputKind::File("png")
        );
        assert!(Tool::RemoveImageMetadata.requires().is_empty());
    }
}
