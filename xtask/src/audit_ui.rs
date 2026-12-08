//! `cargo xtask audit-ui`: fast, read-only FMX UI audit. Lexes Rust and
//! balances calls; findings are review candidates, not proof of GNOME
//! compliance or accessibility.

use regex::Regex;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

/// (text, start byte, end byte).
pub type Token = (String, usize, usize);

fn next_char_len(s: &str, i: usize) -> usize {
    s[i..].chars().next().map_or(1, char::len_utf8)
}

pub fn lex(source: &str) -> Vec<Token> {
    let raw_re = Regex::new(r#"^(?:br|r)(#*)""#).expect("regex");
    let char_re = Regex::new(r"^'(?:\\.|[^'\\\n])'").expect("regex");
    let word_re = Regex::new(r"^(?:[A-Za-z_][A-Za-z_0-9]*|[0-9]+(?:\.[0-9]+)?)").expect("regex");
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < source.len() {
        let c = source[i..].chars().next().unwrap_or(' ');
        if c.is_whitespace() {
            i += c.len_utf8();
            continue;
        }
        let start = i;
        if source[i..].starts_with("//") {
            i = source[i..].find('\n').map_or(source.len(), |e| i + e);
            continue;
        }
        if source[i..].starts_with("/*") {
            let mut depth = 1;
            i += 2;
            while i < source.len() && depth > 0 {
                if source[i..].starts_with("/*") {
                    depth += 1;
                    i += 2;
                } else if source[i..].starts_with("*/") {
                    depth -= 1;
                    i += 2;
                } else {
                    i += next_char_len(source, i);
                }
            }
            continue;
        }
        if let Some(raw) = raw_re.captures(&source[i..]) {
            let closing = format!("\"{}", &raw[1]);
            let from = i + raw[0].len();
            i = source[from..]
                .find(&closing)
                .map_or(source.len(), |e| from + e + closing.len());
        } else if bytes[i] == b'"' {
            i += 1;
            while i < source.len() {
                if bytes[i] == b'\\' {
                    i += 1;
                    if i < source.len() {
                        i += next_char_len(source, i);
                    }
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += next_char_len(source, i);
                }
            }
        } else {
            let rest = &source[i..];
            i += char_re
                .find(rest)
                .or_else(|| word_re.find(rest))
                .map_or(c.len_utf8(), |m| m.end());
        }
        let end = i.min(source.len());
        tokens.push((source[start..end].to_string(), start, end));
    }
    tokens
}

pub fn balanced(tokens: &[Token]) -> HashMap<usize, usize> {
    let mut stack: Vec<usize> = Vec::new();
    let mut pairs = HashMap::new();
    for (i, (value, _, _)) in tokens.iter().enumerate() {
        match value.as_str() {
            "(" | "[" | "{" => stack.push(i),
            ")" | "]" | "}" => {
                if let Some(opening) = stack.pop() {
                    let want = match value.as_str() {
                        ")" => "(",
                        "]" => "[",
                        _ => "{",
                    };
                    if tokens[opening].0 == want {
                        pairs.insert(opening, i);
                    }
                }
            }
            _ => {}
        }
    }
    pairs
}

/// Token ranges of the comma-separated arguments inside the bracket at `opening`.
pub fn args(
    tokens: &[Token],
    opening: usize,
    pairs: &HashMap<usize, usize>,
) -> Vec<(usize, usize)> {
    let mut result = Vec::new();
    let Some(&end) = pairs.get(&opening) else {
        return result;
    };
    let (mut start, mut i) = (opening + 1, opening + 1);
    while i < end {
        if let Some(&close) = pairs.get(&i) {
            i = close + 1;
        } else if tokens[i].0 == "," {
            result.push((start, i));
            i += 1;
            start = i;
        } else {
            i += 1;
        }
    }
    if start < end {
        result.push((start, end));
    }
    result
}

/// A locale file as ordered (key, value) pairs, so duplicate keys are visible.
struct Pairs(Vec<(String, String)>);

impl<'de> Deserialize<'de> for Pairs {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Pairs;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object of strings")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Pairs, A::Error> {
                let mut out = Vec::new();
                while let Some(entry) = map.next_entry::<String, String>()? {
                    out.push(entry);
                }
                Ok(Pairs(out))
            }
        }
        d.deserialize_map(V)
    }
}

fn placeholders(text: &str) -> BTreeMap<String, usize> {
    let re = Regex::new(r"\{([A-Za-z_][A-Za-z_0-9]*)\}").expect("regex");
    let mut counts = BTreeMap::new();
    for c in re.captures_iter(text) {
        *counts.entry(c[1].to_string()).or_insert(0) += 1;
    }
    counts
}

struct Finding {
    rule: &'static str,
    file: String,
    line: usize,
    severity: &'static str,
    message: String,
}

pub fn audit(root: &Path) -> Result<Value, String> {
    let mut findings: Vec<Finding> = Vec::new();
    let mut inventory = Map::new();
    let mut referenced: BTreeSet<String> = BTreeSet::new();
    let rel = |p: &Path| {
        p.strip_prefix(root)
            .unwrap_or(p)
            .display()
            .to_string()
            .replace('\\', "/")
    };

    let mut files: Vec<PathBuf> = fs::read_dir(root.join("src"))
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "rs"))
        .collect();
    files.sort();

    for path in &files {
        let source = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let tokens = lex(&source);
        let pairs = balanced(&tokens);
        let vals: Vec<&str> = tokens.iter().map(|t| t.0.as_str()).collect();
        let newlines: Vec<usize> = source.match_indices('\n').map(|(i, _)| i).collect();
        let line = |index: usize| newlines.partition_point(|&n| n < tokens[index].1) + 1;
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut add = |rule: &'static str, line: usize, note: &str, severity: &'static str| {
            findings.push(Finding {
                rule,
                file: rel(path),
                line,
                severity,
                message: note.to_string(),
            });
        };
        for i in 0..vals.len().saturating_sub(1) {
            let value = vals[i];
            if vals[i + 1] != "(" || !pairs.contains_key(&(i + 1)) {
                continue;
            }
            let end = pairs[&(i + 1)];
            let arguments = args(&tokens, i + 1, &pairs);
            if (value == "tr" || value == "trf") && !arguments.is_empty() {
                let key = vals[arguments[0].0];
                if key.len() >= 2 && key.starts_with('"') && key.ends_with('"') {
                    referenced.insert(key[1..key.len() - 1].to_string());
                }
            }
            if value == "collapsing" {
                add(
                    "rtl-disclosure",
                    line(i),
                    "Native collapsing header: verify RTL placement; use the shared direction-aware expander.",
                    "review",
                );
            }
            if value == "checkbox" && i > 0 && vals[i - 1] == "." && file_name != "dir.rs" {
                add(
                    "rtl-checkbox",
                    line(i),
                    "Use dir::checkbox for mirrored box and label placement.",
                    "review",
                );
            }
            if value == "left_to_right" && file_name != "dir.rs" && file_name != "preview.rs" {
                add(
                    "fixed-direction",
                    line(i),
                    "Review fixed LTR layout; directional transport and raw diagnostics may be intentional.",
                    "review",
                );
            }
            if value == "set_min_size" {
                add(
                    "minimum-size",
                    line(i),
                    "Check minimum size against small windows and zoom; static scan cannot establish clipping.",
                    "review",
                );
            }
            if value == "new" && i >= 3 && vals[i - 3..i] == ["Window", ":", ":"] {
                let mut j = end + 1;
                let mut methods = Vec::new();
                while j + 2 < vals.len()
                    && vals[j] == "."
                    && vals[j + 2] == "("
                    && pairs.contains_key(&(j + 2))
                {
                    methods.push(vals[j + 1]);
                    j = pairs[&(j + 2)] + 1;
                }
                if !methods.contains(&"anchor") {
                    add(
                        "dialog-position",
                        line(i),
                        "Window has no center anchor; review whether it should be a modal.",
                        "review",
                    );
                }
            }
            if value == "button"
                && i >= 3
                && vals[i - 3..i] == ["widgets", ":", ":"]
                && arguments.len() == 5
            {
                let (ts, te) = arguments[2];
                if vals[ts..te] == ["\"\""] {
                    let after: String = source[tokens[end].2..].chars().take(240).collect();
                    if !after.contains("widget_info") {
                        add(
                            "icon-action-name",
                            line(i),
                            "Icon-only button: verify explicit widget_info action label; tooltip alone is insufficient.",
                            "review",
                        );
                    }
                }
            }
        }
        if file_name == "catalog.rs" {
            let start = (0..vals.len().saturating_sub(2))
                .find(|&i| vals[i..i + 3] == ["pub", "enum", "Tool"]);
            let variants = start.and_then(|s| {
                let open = (s..vals.len()).find(|&i| vals[i] == "{")?;
                Some(
                    args(&tokens, open, &pairs)
                        .into_iter()
                        .filter(|(a, b)| a < b)
                        .map(|(a, _)| vals[a].to_string())
                        .collect::<Vec<_>>(),
                )
            });
            inventory.insert("tool_variants".into(), json!(variants.unwrap_or_default()));
        }
    }

    let mut locales: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut duplicates: Vec<(String, String)> = Vec::new();
    let mut locale_files: Vec<PathBuf> = fs::read_dir(root.join("locales"))
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    locale_files.sort();
    for path in &locale_files {
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let Pairs(items) =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut map = BTreeMap::new();
        for (k, v) in items {
            if map.insert(k.clone(), v).is_some() {
                duplicates.push((rel(path), k));
            }
        }
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        locales.insert(stem, map);
    }
    let english = locales
        .get("en")
        .cloned()
        .ok_or("locales/en.json is missing")?;
    for (lang, strings) in &locales {
        let file = format!("locales/{lang}.json");
        for key in english.keys().filter(|k| !strings.contains_key(*k)) {
            findings.push(Finding {
                rule: "missing-translation",
                file: file.clone(),
                line: 1,
                severity: "error",
                message: key.clone(),
            });
        }
        for key in strings.keys().filter(|k| !english.contains_key(*k)) {
            findings.push(Finding {
                rule: "extra-translation-key",
                file: file.clone(),
                line: 1,
                severity: "review",
                message: key.clone(),
            });
        }
        for (key, text) in strings {
            let Some(base) = english.get(key) else {
                continue;
            };
            if placeholders(text) != placeholders(base) {
                findings.push(Finding {
                    rule: "translation-placeholders",
                    file: file.clone(),
                    line: 1,
                    severity: "error",
                    message: key.clone(),
                });
            }
            if text.trim().is_empty() {
                findings.push(Finding {
                    rule: "empty-translation",
                    file: file.clone(),
                    line: 1,
                    severity: "error",
                    message: key.clone(),
                });
            }
        }
    }
    for (file, key) in duplicates {
        findings.push(Finding {
            rule: "duplicate-translation",
            file,
            line: 1,
            severity: "error",
            message: key,
        });
    }
    for key in referenced.iter().filter(|k| !english.contains_key(*k)) {
        findings.push(Finding {
            rule: "unknown-ui-string",
            file: "locales/en.json".into(),
            line: 1,
            severity: "error",
            message: key.clone(),
        });
    }
    inventory.insert("rust_files".into(), json!(files.len()));
    inventory.insert(
        "languages".into(),
        json!(locales.keys().collect::<Vec<_>>()),
    );
    inventory.insert("literal_translation_keys".into(), json!(referenced.len()));

    let mut counts = Map::new();
    for f in &findings {
        let n = counts.get(f.rule).and_then(Value::as_u64).unwrap_or(0);
        counts.insert(f.rule.to_string(), json!(n + 1));
    }
    let items: Vec<Value> = findings
        .iter()
        .map(|f| json!({"rule": f.rule, "file": f.file, "line": f.line, "severity": f.severity, "message": f.message}))
        .collect();
    Ok(json!({
        "inventory": inventory,
        "counts": counts,
        "findings": items,
        "limitations": "Heuristic static review only. Cannot verify rendered layout, contrast, keyboard navigation, dynamic translation keys, or full tool behavior.",
    }))
}

pub fn run(args_in: &[String]) -> Result<u8, String> {
    let mut root: Option<PathBuf> = None;
    let mut json_out: Option<PathBuf> = None;
    let mut it = args_in.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json_out = Some(PathBuf::from(it.next().ok_or("--json needs a file")?)),
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            s => root = Some(PathBuf::from(s)),
        }
    }
    let root =
        fs::canonicalize(root.unwrap_or_else(crate::repo_root)).map_err(|e| e.to_string())?;
    let started = std::time::Instant::now();
    let mut report = audit(&root)?;
    let elapsed = (started.elapsed().as_secs_f64() * 1000.0).round() / 1000.0;
    report["elapsed_seconds"] = json!(elapsed);
    if let Some(path) = json_out {
        let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())? + "\n";
        fs::write(path, text).map_err(|e| e.to_string())?;
    }
    let mut summary = report.clone();
    if let Some(m) = summary.as_object_mut() {
        m.remove("findings");
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())?
    );
    let findings = report["findings"].as_array().cloned().unwrap_or_default();
    for f in &findings {
        println!(
            "{}:{} [{}] {}",
            f["file"].as_str().unwrap_or(""),
            f["line"],
            f["rule"].as_str().unwrap_or(""),
            f["message"].as_str().unwrap_or("")
        );
    }
    Ok(u8::from(findings.iter().any(|f| f["severity"] == "error")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balanced_calls_ignore_comments_and_raw_strings() {
        let source = "/* outer /* ui.collapsing( */ nested */\n// ui.checkbox(false)\nlet sample = r##\"fake ui.collapsing( { [ )\"##;\nwidgets::button(ui, Some(icon), \"\", Kind::Ghost, Size::Small)\n    .on_hover_text(tr(\"label\"));";
        let tokens = lex(source);
        let pairs = balanced(&tokens);
        let values: Vec<&str> = tokens.iter().map(|t| t.0.as_str()).collect();
        assert!(!values.contains(&"collapsing"));
        let opening = values.iter().position(|v| *v == "button").expect("button") + 1;
        assert_eq!(args(&tokens, opening, &pairs).len(), 5);
    }

    #[test]
    fn cross_file_translation_and_direction_rules() {
        let dir = tempfile::tempdir().expect("tmp");
        let root = dir.path();
        fs::create_dir_all(root.join("src")).expect("mkdir");
        fs::create_dir_all(root.join("locales")).expect("mkdir");
        let source = "fn draw() {\n    dir::checkbox(ui, checked, \"\");\n    ui.checkbox(checked, \"\");\n    ui.collapsing(tr(\"details\"), |ui| { ui.label(\"}\"); });\n}";
        let path = root.join("src/app.rs");
        fs::write(&path, source).expect("write");
        fs::write(
            root.join("locales/en.json"),
            r#"{"details": "Details {count} {count}", "missing": "Required"}"#,
        )
        .expect("write");
        fs::write(
            root.join("locales/he.json"),
            r#"{"details":"Details {count}", "details":"Details {count}"}"#,
        )
        .expect("write");
        let report = audit(root).expect("audit");
        let counts = &report["counts"];
        assert_eq!(counts["rtl-checkbox"], 1);
        assert_eq!(counts["rtl-disclosure"], 1);
        assert_eq!(counts["translation-placeholders"], 1);
        assert_eq!(counts["duplicate-translation"], 1);
        assert_eq!(counts["missing-translation"], 1);
        assert_eq!(
            fs::read_to_string(&path).expect("read"),
            source,
            "the scanner is read-only"
        );
    }

    #[test]
    fn the_real_repository_has_no_audit_errors() {
        let report = audit(&crate::repo_root()).expect("audit");
        let errors: Vec<_> = report["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .filter(|f| f["severity"] == "error")
            .collect();
        assert!(errors.is_empty(), "{errors:?}");
    }
}
