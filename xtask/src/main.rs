//! Developer and packaging tasks for FMX, written in Rust so the repository
//! needs no other language. Run them with `cargo xtask <task>`.

mod audit_rust;
mod audit_ui;
mod bundle;
mod fetch;
mod icons;
mod pins;
mod vendor;

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
Usage: cargo xtask <task> [args]

Tasks:
  fetch-bundled <tools-dir> [linux64|win64|macos-universal]
      Install the pinned FFmpeg and yt-dlp bundle from the FMX release.
  vendor-tools <tools-dir> [linux64|linuxarm64|win64|macos-universal]
      Assemble the bundle from pinned upstream files (maintainers only).
  update-pins [--summary file]
      Move the pinned yt-dlp and FFmpeg inputs to their newest upstream releases
      and rewrite xtask/src/vendor.rs and the bundle tag. Prints what changed.
  bundle-tag
      Print the release tag of the pinned tool bundle.
  pin-bundle <tag> <SHA256SUMS>
      Point xtask/src/fetch.rs at a published FMX tool bundle.
  make-icons
      Redraw the app icon in every size into packaging/icons/.
  audit-ui [repo] [--json report.json]
      Read-only UI review of src/ and locales/.
  audit-rust [path] [--json] [--include-tests] [--include-size-casts] [--fail-on-findings]
      Heuristic Rust review candidates.";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let task = args.next().unwrap_or_default();
    let rest: Vec<String> = args.collect();
    let result = match task.as_str() {
        "fetch-bundled" => fetch::run(&rest),
        "vendor-tools" => vendor::run(&rest),
        "update-pins" => pins::update(&rest),
        "bundle-tag" => {
            println!("{}", vendor::BUNDLE_TAG);
            Ok(0)
        }
        "pin-bundle" => pins::pin_bundle(&rest),
        "make-icons" => icons::run(),
        "audit-ui" => audit_ui::run(&rest),
        "audit-rust" => audit_rust::run(&rest),
        "-h" | "--help" | "help" | "" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        other => Err(format!("unknown task {other:?}\n\n{USAGE}")),
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}

/// The repository root: the parent of this crate's directory.
pub(crate) fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives inside the repository")
        .to_path_buf()
}
