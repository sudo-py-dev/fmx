//! `cargo xtask audit-rust`: heuristic Rust audit. Findings require human
//! review, not automatic fixes. This is a text scanner, not a Rust parser or a
//! replacement for tests and Clippy. Size casts are opt-in because the scanner
//! cannot infer types. Conventional trailing test modules are excluded unless
//! `--include-tests` is set.

use regex::Regex;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};

const SKIP: [&str; 6] = [
    "target",
    "vendor",
    ".git",
    "node_modules",
    ".codex",
    ".agents",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub rule: &'static str,
    pub line: usize,
    pub message: &'static str,
}

fn line_of(text: &str, offset: usize) -> usize {
    text[..offset].matches('\n').count() + 1
}

/// Clamp `i` down to a char boundary.
fn floor(text: &str, mut i: usize) -> usize {
    i = i.min(text.len());
    while !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn window(text: &str, from: usize, to: usize) -> &str {
    &text[floor(text, from)..floor(text, to)]
}

pub fn scan(text: &str, include_tests: bool, include_size_casts: bool) -> Vec<Finding> {
    let mut text = text;
    if !include_tests {
        let tests = Regex::new(r"(?m)^#\[cfg\((?:all\()?test\b").expect("regex");
        if let Some(m) = tests.find(text) {
            text = &text[..m.start()];
        }
    }
    let mut findings: Vec<Finding> = Vec::new();
    let mut emit = |rule: &'static str, offset: usize, message: &'static str| {
        let f = Finding {
            rule,
            line: line_of(text, offset),
            message,
        };
        if !findings.contains(&f) {
            findings.push(f);
        }
    };

    let hard_link = Regex::new(r"\b(?:std::fs::)?hard_link\s*\(").expect("regex");
    let fallback = Regex::new(r"copy|fallback|Unsupported").expect("regex");
    for m in hard_link.find_iter(text) {
        let nearby = window(text, m.start().saturating_sub(200), m.end() + 700);
        if !fallback.is_match(nearby) {
            emit(
                "hard-link-only",
                m.start(),
                "Hard-link publishing may fail on FAT/exFAT; check for an exclusive-copy fallback.",
            );
        }
    }

    let read_dir = Regex::new(r"\bread_dir\s*\(").expect("regex");
    let next_fn = Regex::new(r"(?m)^\s*(?:pub\s+)?fn\s+").expect("regex");
    let read_text = Regex::new(r"read_to_string\s*\(\s*&?\w+\s*\)").expect("regex");
    let filtered =
        Regex::new(r"is_file\s*\(|file_type\s*\(|metadata\s*\(|extension\s*\(").expect("regex");
    for m in read_dir.find_iter(text) {
        let tail = window(text, m.end(), m.end() + 1600);
        let nearby = next_fn.find(tail).map_or(tail, |n| &tail[..n.start()]);
        if read_text.is_match(nearby) && !filtered.is_match(nearby) {
            emit(
                "directory-as-file",
                m.start(),
                "Directory entries reach a text read without a visible file-type filter.",
            );
        }
    }

    let arithmetic =
        Regex::new(r"\(\s*(?:blocks|count|index_len|length|len|size)\s*\+\s*\d+\s*\)\s*\*\s*\d+")
            .expect("regex");
    for m in arithmetic.find_iter(text) {
        emit(
            "unchecked-size-arithmetic",
            m.start(),
            "Size arithmetic can overflow before validation; inspect input provenance and use checked operations.",
        );
    }

    if include_size_casts {
        let cast = Regex::new(r"\bas\s+usize\b").expect("regex");
        for m in cast.find_iter(text) {
            emit(
                "size-cast",
                m.start(),
                "Check source type and bounds: u32 to usize is lossless on 32/64-bit targets; wider integers may truncate.",
            );
        }
    }

    let discarded = Regex::new(r"\blet\s+_\s*=\s*[^;\n]*(?:write_all|flush|finish|persist)\s*\(")
        .expect("regex");
    for m in discarded.find_iter(text) {
        emit(
            "discarded-write-error",
            m.start(),
            "A write/finalization error is discarded; verify that best-effort behavior is intentional.",
        );
    }
    findings
}

pub fn rust_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if root.is_file() {
        if root.extension().is_some_and(|e| e == "rs") {
            out.push(root.to_path_buf());
        }
        return out;
    }
    let Ok(read) = fs::read_dir(root) else {
        return out;
    };
    let mut children: Vec<PathBuf> = read.flatten().map(|e| e.path()).collect();
    children.sort();
    for child in children {
        let name = child
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let is_link = fs::symlink_metadata(&child).is_ok_and(|m| m.file_type().is_symlink());
        if is_link || SKIP.contains(&name.as_str()) || name.starts_with('.') {
            continue;
        }
        if child.is_dir() {
            out.extend(rust_files(&child));
        } else if child.extension().is_some_and(|e| e == "rs") {
            out.push(child);
        }
    }
    out
}

pub fn run(args: &[String]) -> Result<u8, String> {
    let (mut as_json, mut tests, mut casts, mut fail) = (false, false, false, false);
    let mut path: Option<PathBuf> = None;
    for a in args {
        match a.as_str() {
            "--json" => as_json = true,
            "--include-tests" => tests = true,
            "--include-size-casts" => casts = true,
            "--fail-on-findings" => fail = true,
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            s => path = Some(PathBuf::from(s)),
        }
    }
    let root = path.unwrap_or_else(crate::repo_root);
    let mut all = Vec::new();
    for file in rust_files(&root) {
        let text = match fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("Audit failed: {e}");
                return Ok(2);
            }
        };
        for f in scan(&text, tests, casts) {
            all.push((file.clone(), f));
        }
    }
    if as_json {
        let items: Vec<_> = all
            .iter()
            .map(|(p, f)| json!({"path": p.display().to_string(), "rule": f.rule, "line": f.line, "message": f.message}))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&items).map_err(|e| e.to_string())?
        );
    } else {
        for (p, f) in &all {
            println!("{}:{}: [{}] {}", p.display(), f.line, f.rule, f.message);
        }
        println!(
            "{} review candidates; heuristic matches can be false positives.",
            all.len()
        );
    }
    Ok(u8::from(fail && !all.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(source: &str, casts: bool) -> Vec<&'static str> {
        scan(source, false, casts).iter().map(|f| f.rule).collect()
    }

    #[test]
    fn risky_patterns_are_found() {
        let cases = [
            ("hard-link-only", "std::fs::hard_link(source, target)"),
            ("directory-as-file", "read_dir(dir); read_to_string(&path);"),
            (
                "unchecked-size-arithmetic",
                "if (blocks + 1) * 4 > file_len {}",
            ),
            ("size-cast", "let n = size as usize;"),
            ("discarded-write-error", "let _ = enc.write_all(block);"),
        ];
        for (rule, source) in cases {
            assert!(rules(source, true).contains(&rule), "{rule}");
        }
    }

    #[test]
    fn guards_and_test_exclusion_stay_silent() {
        assert!(scan("hard_link(a,b); copy_output_exclusive(a,b);", false, false).is_empty());
        assert!(
            scan(
                "read_dir(dir); if path.is_file() { read_to_string(path); }",
                false,
                false
            )
            .is_empty()
        );
        assert!(
            scan(
                "let n = count.checked_add(1)?.checked_mul(4)?;",
                false,
                false
            )
            .is_empty()
        );
        assert!(
            scan(
                "#[cfg(test)]\nmod tests { let n = size as usize; }",
                false,
                false
            )
            .is_empty()
        );
        assert_eq!(
            scan("// heading\nlet n = size as usize;", false, true)[0].line,
            2
        );
    }

    #[test]
    fn casts_are_opt_in_and_deduplicated() {
        let source = "let size = [w as usize, h as usize];";
        assert!(scan(source, false, false).is_empty());
        assert_eq!(scan(source, false, true).len(), 1);
    }

    #[test]
    fn nested_sources_skip_vendor_and_non_rust() {
        let dir = tempfile::tempdir().expect("tmp");
        let root = dir.path();
        fs::create_dir_all(root.join("src/nested")).expect("mkdir");
        fs::write(root.join("src/nested/mod.rs"), "").expect("write");
        fs::write(root.join("src/notes.txt"), [0xff]).expect("write");
        fs::create_dir(root.join("vendor")).expect("mkdir");
        fs::write(root.join("vendor/ignored.rs"), "").expect("write");
        assert_eq!(rust_files(root), vec![root.join("src/nested/mod.rs")]);
    }
}
