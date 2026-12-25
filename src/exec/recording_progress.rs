//! What a running recording shows: time, size and lost frames.
use super::*;

/// Seconds of frames compared at a time to tell whether ffmpeg keeps up.
pub(super) const FRAME_RATE_WINDOW: Duration = Duration::from_secs(2);

/// Below this share of the asked frame rate, the recording is dropping frames.
pub(super) const KEEPING_UP: f64 = 0.8;

pub(super) struct RecordingProgress {
    /// When the recording's first second began, on the clock on the wall.
    /// ffmpeg's own time is that of the frames written, which trails behind
    /// while the encoder works and stutters when frames come unevenly.
    pub(super) started: Option<Instant>,
    pub(super) fps: Option<f64>,
    pub(super) secs: f64,
    pub(super) bytes: f64,
    /// Frames read from the screen: written, less repeats, plus discards.
    pub(super) frames: Option<f64>,
    pub(super) dup: f64,
    pub(super) drop: f64,
    /// The frame count and time the current measuring window began.
    pub(super) window: Option<(Instant, f64)>,
    pub(super) behind: bool,
}

impl RecordingProgress {
    pub(super) fn new(fps: Option<u32>) -> Self {
        Self {
            started: None,
            fps: fps.map(f64::from),
            secs: 0.0,
            bytes: 0.0,
            frames: None,
            dup: 0.0,
            drop: 0.0,
            window: None,
            behind: false,
        }
    }

    pub(super) fn update(&mut self, line: &str) -> Option<String> {
        self.update_at(line, Instant::now())
    }

    pub(super) fn update_at(&mut self, line: &str, now: Instant) -> Option<String> {
        let number = |prefix: &str| line.strip_prefix(prefix)?.trim().parse::<f64>().ok();
        if let Some(secs) = ffmpeg::progress_seconds(line) {
            self.secs = secs.max(0.0);
        } else if let Some(bytes) = number("total_size=") {
            self.bytes = bytes;
        } else if let Some(frames) = number("frame=") {
            self.frames = Some(frames);
        } else if let Some(dup) = number("dup_frames=") {
            self.dup = dup;
        } else if let Some(drop) = number("drop_frames=") {
            self.drop = drop;
        } else if line.starts_with("progress=") {
            let started = *self
                .started
                .get_or_insert_with(|| now - Duration::from_secs_f64(self.secs));
            self.check_frame_rate(now);
            let detail = trf(
                "record.recording",
                &[
                    ("time", &download::clock((now - started).as_secs_f64())),
                    (
                        "size",
                        &crate::i18n::measure(download::human_bytes(self.bytes)),
                    ),
                ],
            );
            return Some(if self.behind {
                format!("{detail} · {}", tr("record.dropping_frames"))
            } else {
                detail
            });
        }
        None
    }

    /// Compares the frames read over the last window with the frame rate
    /// asked for; the verdict holds until the next window ends.
    pub(super) fn check_frame_rate(&mut self, now: Instant) {
        let (Some(fps), Some(written)) = (self.fps, self.frames) else {
            return;
        };
        let read = written - self.dup + self.drop;
        match self.window {
            None => self.window = Some((now, read)),
            Some((since, at_start)) => {
                let span = (now - since).as_secs_f64();
                if span >= FRAME_RATE_WINDOW.as_secs_f64() {
                    self.behind = (read - at_start) / span < fps * KEEPING_UP;
                    self.window = Some((now, read));
                }
            }
        }
    }
}
