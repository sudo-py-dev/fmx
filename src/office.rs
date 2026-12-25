//! Native reading of office documents into [`Block`]s, and writing DOCX.
//! No office suite is needed: DOCX, ODT, PPTX, ODP, spreadsheets (via
//! calamine), CSV, TXT, Markdown, HTML and RTF are parsed in pure Rust.

use std::fmt;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;

use crate::i18n::{tr, trf};
use crate::pdfgen::{Block, Span};

/// Largest XML part read from a document package (guards against zip bombs).
const MAX_PART_BYTES: u64 = 64 << 20;
/// Cumulative decompressed slide XML retained as text in a presentation.
const MAX_PPTX_CONTENT_BYTES: usize = 128 << 20;
/// Largest plain-text input read whole.
const MAX_TEXT_BYTES: u64 = 32 << 20;
/// Bound nested DOCX and ODF table state and total bytes copied while flattening tables.
const MAX_DOCX_TABLE_DEPTH: usize = 32;
const MAX_DOCX_TABLE_COPY_BYTES: usize = 64 << 20;

#[derive(Debug)]
pub enum OfficeError {
    Io(std::io::Error),
    Corrupt(String),
    Unsupported(String),
}

impl fmt::Display for OfficeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => f.write_str(&trf("error.io", &[("error", e)])),
            Self::Corrupt(detail) => f.write_str(&trf("error.bad_document", &[("detail", detail)])),
            Self::Unsupported(ext) => f.write_str(&trf("error.legacy_office", &[("ext", ext)])),
        }
    }
}

impl std::error::Error for OfficeError {}

impl From<std::io::Error> for OfficeError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

pub(crate) fn corrupt(e: impl fmt::Display) -> OfficeError {
    OfficeError::Corrupt(e.to_string())
}

/// Formats FMX reads without any external program.
pub const NATIVE_EXTENSIONS: &[&str] = &[
    "docx", "odt", "pptx", "odp", "xlsx", "xlsm", "xls", "ods", "csv", "tsv", "txt", "md", "html",
    "htm", "rtf",
];

/// Reads a document into blocks, choosing the parser by extension.
pub fn read_document(path: &Path) -> Result<Vec<Block>, OfficeError> {
    let ext = extension(path);
    match ext.as_str() {
        "docx" => docx_blocks(&zip_part(path, "word/document.xml")?),
        "odt" => odf_blocks(&zip_part(path, "content.xml")?),
        "odp" => odf_blocks(&zip_part(path, "content.xml")?),
        "pptx" => pptx_blocks(path),
        "xlsx" | "xlsm" | "xls" | "xlsb" | "ods" => crate::spreadsheet::blocks(path),
        "csv" => Ok(vec![Block::Table(parse_delimited(&read_text(path)?, ','))]),
        "tsv" => Ok(vec![Block::Table(parse_delimited(&read_text(path)?, '\t'))]),
        "md" => Ok(markdown_blocks(&read_text(path)?)),
        "html" | "htm" => Ok(html_blocks(&read_html(path)?)),
        "rtf" => Ok(text_blocks(&rtf_text(&read_text(path)?))),
        "txt" => Ok(text_blocks(&read_text(path)?)),
        other => Err(OfficeError::Unsupported(other.to_owned())),
    }
}

/// Lowercase extension used by native document readers and conversion dispatch.
pub(crate) fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Reads everything, or fails when there is more than `limit` bytes; callers
/// retain their format's decoding rules.
pub(crate) fn read_bytes(reader: impl Read, limit: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(std::io::Error::other(tr("error.document_too_large")));
    }
    Ok(bytes)
}

pub(crate) fn read_text(path: &Path) -> Result<String, OfficeError> {
    let bytes = read_bytes(File::open(path)?, MAX_TEXT_BYTES)?;
    Ok(crate::encoding::decode(&bytes, None))
}

/// Like [`read_text`], for pages that can name their own encoding.
fn read_html(path: &Path) -> Result<String, OfficeError> {
    let bytes = read_bytes(File::open(path)?, MAX_TEXT_BYTES)?;
    let named = crate::encoding::named_in_html(&bytes);
    Ok(crate::encoding::decode(&bytes, named))
}

/// Reads a size-limited XML entry from an Office or EPUB package.
pub(crate) fn zip_bytes(
    archive: &mut zip::ZipArchive<File>,
    name: &str,
) -> Result<Vec<u8>, OfficeError> {
    Ok(read_bytes(
        archive.by_name(name).map_err(corrupt)?,
        MAX_PART_BYTES,
    )?)
}

fn zip_part(path: &Path, name: &str) -> Result<String, OfficeError> {
    let mut archive = zip::ZipArchive::new(File::open(path)?).map_err(corrupt)?;
    String::from_utf8(zip_bytes(&mut archive, name)?).map_err(corrupt)
}

pub(crate) fn attr(e: &BytesStart<'_>, local: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == local)
        .and_then(|a| {
            a.normalized_value(XmlVersion::Implicit1_0)
                .ok()
                .map(|v| v.into_owned())
        })
}

/// `<w:b/>` turns bold on unless its value says off.
fn toggle_on(e: &BytesStart<'_>) -> bool {
    !matches!(
        attr(e, "val").as_deref(),
        Some("0" | "false" | "off" | "none")
    )
}

pub(crate) fn entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        _ => {
            let num = name.strip_prefix('#')?;
            let code = match num.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => num.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

fn heading_level(style: &str) -> Option<u8> {
    let lower = style.to_ascii_lowercase();
    if lower == "title" {
        return Some(1);
    }
    let digits = lower
        .strip_prefix("heading")?
        .trim_start_matches(['_', ' ']);
    digits.parse::<u8>().ok().map(|n| n.clamp(1, 4))
}

fn spans_text(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

/// Collects paragraphs, runs and tables from WordprocessingML.
#[derive(Default)]
struct DocxState {
    blocks: Vec<Block>,
    spans: Vec<Span>,
    style: Option<String>,
    numbered: bool,
    bold: bool,
    italic: bool,
    in_text: bool,
    page_break: bool,
    tables: Vec<Vec<Vec<String>>>,
    row: Vec<String>,
    cell: String,
    /// The enclosing row and cell, saved while a nested table is read.
    outer: Vec<(Vec<String>, String)>,
    table_copy_bytes: usize,
}

/// Appends `text` to a table cell, charging `copied` before any byte is copied.
fn append_budgeted(cell: &mut String, copied: &mut usize, text: &str) -> Result<(), OfficeError> {
    *copied = copied
        .checked_add(text.len())
        .filter(|&bytes| bytes <= MAX_DOCX_TABLE_COPY_BYTES)
        .ok_or_else(|| corrupt("nested table copy limit exceeded"))?;
    cell.push_str(text);
    Ok(())
}

/// Appends a nested table to its parent cell as text: cells joined with ` | `,
/// rows with line breaks. Every copied byte, including separators, is charged
/// before allocation; the budget is shared across the entire document.
fn append_nested_rows(
    cell: &mut String,
    copied: &mut usize,
    rows: &[Vec<String>],
) -> Result<(), OfficeError> {
    for (row_index, row) in rows.iter().enumerate() {
        if row_index > 0 {
            append_budgeted(cell, copied, "\n")?;
        }
        for (cell_index, text) in row.iter().enumerate() {
            if cell_index > 0 {
                append_budgeted(cell, copied, " | ")?;
            }
            append_budgeted(cell, copied, text)?;
        }
    }
    Ok(())
}

impl DocxState {
    fn append_nested_text(&mut self, text: &str) -> Result<(), OfficeError> {
        append_budgeted(&mut self.cell, &mut self.table_copy_bytes, text)
    }

    fn append_nested_table(&mut self, rows: &[Vec<String>]) -> Result<(), OfficeError> {
        append_nested_rows(&mut self.cell, &mut self.table_copy_bytes, rows)
    }

    fn push_text(&mut self, text: &str) {
        match self.spans.last_mut() {
            Some(last) if last.bold == self.bold && last.italic == self.italic => {
                last.text.push_str(text)
            }
            _ => self.spans.push(Span {
                text: text.to_owned(),
                bold: self.bold,
                italic: self.italic,
            }),
        }
    }

    fn end_paragraph(&mut self) {
        let spans = std::mem::take(&mut self.spans);
        if !self.tables.is_empty() {
            self.page_break = false;
            if !self.cell.is_empty() {
                self.cell.push('\n');
            }
            self.cell.push_str(&spans_text(&spans));
            return;
        }
        let level = self.style.as_deref().and_then(heading_level);
        let block = match level {
            Some(n) => Block::Heading(n, spans_text(&spans)),
            None if self.numbered => Block::ListItem(spans),
            None => Block::Paragraph(spans),
        };
        self.blocks.push(block);
        if std::mem::take(&mut self.page_break) {
            self.blocks.push(Block::PageBreak);
        }
    }
}

fn docx_blocks(xml: &str) -> Result<Vec<Block>, OfficeError> {
    let mut reader = Reader::from_str(xml);
    let mut st = DocxState::default();
    loop {
        match reader.read_event().map_err(corrupt)? {
            Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                "p" => {
                    st.style = None;
                    st.numbered = false;
                }
                "pStyle" => st.style = attr(&e, "val"),
                "numPr" => st.numbered = true,
                "r" => {
                    st.bold = false;
                    st.italic = false;
                }
                "b" => st.bold = toggle_on(&e),
                "i" => st.italic = toggle_on(&e),
                "t" => st.in_text = true,
                "tab" => st.push_text("\t"),
                "br" | "cr" => {
                    if attr(&e, "type").as_deref() == Some("page") {
                        st.page_break = true;
                    } else {
                        st.push_text("\n");
                    }
                }
                "tbl" => {
                    if st.tables.len() >= MAX_DOCX_TABLE_DEPTH {
                        return Err(corrupt("DOCX table nesting limit exceeded"));
                    }
                    if !st.tables.is_empty() {
                        let saved = (std::mem::take(&mut st.row), std::mem::take(&mut st.cell));
                        st.outer.push(saved);
                    }
                    st.tables.push(Vec::new());
                }
                "tr" => st.row.clear(),
                "tc" => st.cell.clear(),
                _ => {}
            },
            Event::Text(t) if st.in_text => st.push_text(&t.xml_content(XmlVersion::Implicit1_0)),
            Event::GeneralRef(r) if st.in_text => {
                if let Some(c) = entity(&r.xml_content(XmlVersion::Implicit1_0)) {
                    st.push_text(&c.to_string());
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                "t" => st.in_text = false,
                "p" => st.end_paragraph(),
                "tc" => {
                    let cell = std::mem::take(&mut st.cell);
                    st.row.push(cell);
                }
                "tr" => {
                    let row = std::mem::take(&mut st.row);
                    if let Some(table) = st.tables.last_mut() {
                        table.push(row);
                    }
                }
                "tbl" => {
                    if let Some(rows) = st.tables.pop() {
                        if st.tables.is_empty() {
                            st.blocks.push(Block::Table(rows));
                        } else {
                            if let Some((row, cell)) = st.outer.pop() {
                                st.row = row;
                                st.cell = cell;
                            }
                            if !st.cell.is_empty() {
                                st.append_nested_text("\n")?;
                            }
                            // A nested table becomes text inside its parent cell.
                            st.append_nested_table(&rows)?;
                        }
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(st.blocks)
}

/// OpenDocument text and presentations: headings, paragraphs, lists, tables.
fn odf_blocks(xml: &str) -> Result<Vec<Block>, OfficeError> {
    let mut reader = Reader::from_str(xml);
    let mut blocks = Vec::new();
    let mut text = String::new();
    let mut depth_text = 0usize;
    let mut heading: Option<u8> = None;
    let mut list_depth = 0usize;
    let mut tables: Vec<Vec<Vec<String>>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    // The enclosing row and cell, saved while a nested table is read.
    let mut outer: Vec<(Vec<String>, String)> = Vec::new();
    let mut copied = 0usize;
    loop {
        match reader.read_event().map_err(corrupt)? {
            Event::Start(e) => match e.local_name().as_ref() {
                "h" => {
                    depth_text += 1;
                    heading = attr(&e, "outline-level")
                        .and_then(|l| l.parse().ok())
                        .or(Some(1));
                }
                "p" => depth_text += 1,
                "list" => list_depth += 1,
                "table" => {
                    if tables.len() >= MAX_DOCX_TABLE_DEPTH {
                        return Err(corrupt("ODF table nesting limit exceeded"));
                    }
                    if !tables.is_empty() {
                        outer.push((std::mem::take(&mut row), std::mem::take(&mut cell)));
                    }
                    tables.push(Vec::new());
                }
                "table-row" => row.clear(),
                "table-cell" => cell.clear(),
                "page" if !blocks.is_empty() => blocks.push(Block::PageBreak),
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                "s" => {
                    let n: usize = attr(&e, "c").and_then(|c| c.parse().ok()).unwrap_or(1);
                    text.push_str(&" ".repeat(n.min(64)));
                }
                "tab" => text.push('\t'),
                "line-break" => text.push('\n'),
                _ => {}
            },
            Event::Text(t) if depth_text > 0 => {
                text.push_str(&t.xml_content(XmlVersion::Implicit1_0))
            }
            Event::GeneralRef(r) if depth_text > 0 => {
                text.extend(entity(&r.xml_content(XmlVersion::Implicit1_0)))
            }
            Event::End(e) => match e.local_name().as_ref() {
                "h" | "p" => {
                    depth_text = depth_text.saturating_sub(1);
                    if depth_text > 0 {
                        continue;
                    }
                    let content = std::mem::take(&mut text);
                    if !tables.is_empty() {
                        heading = None;
                        if !cell.is_empty() {
                            cell.push('\n');
                        }
                        cell.push_str(&content);
                    } else if let Some(level) = heading.take() {
                        blocks.push(Block::Heading(level.clamp(1, 4), content));
                    } else if list_depth > 0 {
                        blocks.push(Block::ListItem(vec![Span::plain(content)]));
                    } else {
                        blocks.push(Block::Paragraph(vec![Span::plain(content)]));
                    }
                }
                "list" => list_depth = list_depth.saturating_sub(1),
                "table-cell" => row.push(std::mem::take(&mut cell)),
                "table-row" => {
                    let r = std::mem::take(&mut row);
                    if let Some(t) = tables.last_mut() {
                        t.push(r);
                    }
                }
                "table" => {
                    if let Some(rows) = tables.pop() {
                        if tables.is_empty() {
                            blocks.push(Block::Table(rows));
                        } else if let Some((outer_row, outer_cell)) = outer.pop() {
                            // A nested table becomes text inside its parent cell.
                            (row, cell) = (outer_row, outer_cell);
                            if !cell.is_empty() {
                                append_budgeted(&mut cell, &mut copied, "\n")?;
                            }
                            append_nested_rows(&mut cell, &mut copied, &rows)?;
                        }
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(blocks)
}

/// One page per slide; the first text box becomes the slide's heading.
fn pptx_blocks(path: &Path) -> Result<Vec<Block>, OfficeError> {
    pptx_blocks_with_limit(path, MAX_PPTX_CONTENT_BYTES)
}

fn pptx_blocks_with_limit(path: &Path, mut remaining: usize) -> Result<Vec<Block>, OfficeError> {
    let mut archive = zip::ZipArchive::new(File::open(path)?).map_err(corrupt)?;
    let mut slides: Vec<(u32, String)> = archive
        .file_names()
        .filter_map(|n| {
            let n = n.ok()?;
            let num = n.strip_prefix("ppt/slides/slide")?.strip_suffix(".xml")?;
            Some((num.parse().ok()?, n.to_string()))
        })
        .collect();
    slides.sort();
    let mut blocks = Vec::new();
    for (i, (_, name)) in slides.iter().enumerate() {
        let mut xml = String::new();
        archive
            .by_name(name)
            .map_err(corrupt)?
            // Read one extra byte to detect exhaustion without decompressing an
            // entire additional slide. Keep the existing per-part limit.
            .take(MAX_PART_BYTES.min(remaining as u64 + 1))
            .read_to_string(&mut xml)?;
        remaining = remaining
            .checked_sub(xml.len())
            .ok_or_else(|| corrupt("PPTX decoded content limit exceeded"))?;
        if i > 0 {
            blocks.push(Block::PageBreak);
        }
        let paragraphs = drawingml_paragraphs(&xml)?;
        for (j, p) in paragraphs
            .into_iter()
            .filter(|p| !p.trim().is_empty())
            .enumerate()
        {
            blocks.push(if j == 0 {
                Block::Heading(2, p)
            } else {
                Block::ListItem(vec![Span::plain(p)])
            });
        }
    }
    Ok(blocks)
}

fn drawingml_paragraphs(xml: &str) -> Result<Vec<String>, OfficeError> {
    let mut reader = Reader::from_str(xml);
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_text = false;
    loop {
        match reader.read_event().map_err(corrupt)? {
            Event::Start(e) if e.local_name().as_ref() == "t" => in_text = true,
            Event::End(e) if e.local_name().as_ref() == "t" => in_text = false,
            Event::End(e) if e.local_name().as_ref() == "p" => {
                out.push(std::mem::take(&mut current))
            }
            Event::Empty(e) if e.local_name().as_ref() == "br" => current.push('\n'),
            Event::Text(t) if in_text => current.push_str(&t.xml_content(XmlVersion::Implicit1_0)),
            Event::GeneralRef(r) if in_text => {
                current.extend(entity(&r.xml_content(XmlVersion::Implicit1_0)))
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

/// Paragraphs separated by blank lines; single newlines are kept.
fn text_blocks(text: &str) -> Vec<Block> {
    text.replace("\r\n", "\n")
        .split("\n\n")
        .map(|p| p.trim_end_matches('\n'))
        .filter(|p| !p.trim().is_empty())
        .map(|p| Block::Paragraph(vec![Span::plain(p)]))
        .collect()
}

fn markdown_blocks(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut para: Vec<String> = Vec::new();
    let flush = |para: &mut Vec<String>, blocks: &mut Vec<Block>| {
        if !para.is_empty() {
            blocks.push(Block::Paragraph(vec![Span::plain(para.join(" "))]));
            para.clear();
        }
    };
    for line in text.lines() {
        let trimmed = line.trim();
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            flush(&mut para, &mut blocks);
            blocks.push(Block::Heading(
                hashes.min(4) as u8,
                trimmed[hashes..].trim().to_owned(),
            ));
        } else if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            flush(&mut para, &mut blocks);
            blocks.push(Block::ListItem(vec![Span::plain(item)]));
        } else if trimmed.is_empty() {
            flush(&mut para, &mut blocks);
        } else {
            para.push(trimmed.to_owned());
        }
    }
    flush(&mut para, &mut blocks);
    blocks
}

/// A tolerant HTML reader: headings, paragraphs, list items and tables.
pub(crate) fn html_blocks(html: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut text = String::new();
    let mut heading: Option<u8> = None;
    let mut in_item = false;
    let mut skip = 0usize;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut in_table = false;
    let mut rest = html;
    let flush_text =
        |text: &mut String, heading: &mut Option<u8>, in_item: bool, blocks: &mut Vec<Block>| {
            let content = text.split_whitespace().collect::<Vec<_>>().join(" ");
            text.clear();
            if content.is_empty() {
                return;
            }
            blocks.push(match heading.take() {
                Some(n) => Block::Heading(n, content),
                None if in_item => Block::ListItem(vec![Span::plain(content)]),
                None => Block::Paragraph(vec![Span::plain(content)]),
            });
        };
    while let Some(lt) = rest.find('<') {
        if skip == 0 {
            text.push_str(&decode_entities(&rest[..lt]));
        }
        let Some(gt) = rest[lt..].find('>') else {
            break;
        };
        let tag = rest[lt + 1..lt + gt].trim().to_ascii_lowercase();
        rest = &rest[lt + gt + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        match (name.as_str(), closing) {
            ("script" | "style" | "head", false) => skip += 1,
            ("script" | "style" | "head", true) => skip = skip.saturating_sub(1),
            _ if skip > 0 => {}
            ("table", false) => {
                flush_text(&mut text, &mut heading, in_item, &mut blocks);
                in_table = true;
            }
            ("table", true) => {
                in_table = false;
                blocks.push(Block::Table(std::mem::take(&mut rows)));
            }
            ("tr", true) if in_table => rows.push(std::mem::take(&mut row)),
            ("td" | "th", true) if in_table => {
                row.push(text.split_whitespace().collect::<Vec<_>>().join(" "));
                text.clear();
            }
            // Inside a table a heading is just cell text.
            (h, false)
                if !in_table
                    && h.len() == 2
                    && h.starts_with('h')
                    && h[1..].parse::<u8>().is_ok() =>
            {
                flush_text(&mut text, &mut heading, in_item, &mut blocks);
                heading = h[1..].parse::<u8>().ok().map(|n| n.clamp(1, 4));
            }
            // A heading in a cell still ends a word: `<h2>A</h2><h2>B</h2>` is "A B".
            (h, _)
                if in_table
                    && h.len() == 2
                    && h.starts_with('h')
                    && h[1..].parse::<u8>().is_ok() =>
            {
                text.push(' ');
                heading = None;
            }
            (h, true) if h.len() == 2 && h.starts_with('h') && h[1..].parse::<u8>().is_ok() => {
                flush_text(&mut text, &mut heading, in_item, &mut blocks);
                // An empty heading must not turn the next paragraph into one.
                heading = None;
            }
            ("li", false) => {
                flush_text(&mut text, &mut heading, in_item, &mut blocks);
                in_item = true;
            }
            ("br", _) => text.push('\n'),
            ("p" | "div" | "li" | "ul" | "ol", _) if !in_table => {
                flush_text(&mut text, &mut heading, in_item, &mut blocks);
                if name == "li" && closing {
                    in_item = false;
                }
            }
            _ => {}
        }
    }
    if skip == 0 {
        text.push_str(&decode_entities(rest));
    }
    flush_text(&mut text, &mut heading, in_item, &mut blocks);
    blocks
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        // Entity names are at most 10 bytes. Bound the search before scanning;
        // bytes also let the window end inside UTF-8 without slicing a str.
        match after
            .bytes()
            .take(11)
            .position(|b| b == b';')
            .and_then(|i| entity(&after[..i]).map(|c| (c, i)))
        {
            Some((c, i)) => {
                out.push(c);
                rest = &after[i + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The text encoding an RTF `\ansicpgN` names; `None` keeps the current one.
fn rtf_codepage(n: u32) -> Option<&'static encoding_rs::Encoding> {
    let label = match n {
        874 => "windows-874".to_owned(),
        932 => "shift_jis".to_owned(),
        936 => "gbk".to_owned(),
        949 => "euc-kr".to_owned(),
        950 => "big5".to_owned(),
        1250..=1258 => format!("windows-{n}"),
        10000 => "macintosh".to_owned(),
        65001 => "utf-8".to_owned(),
        _ => return None,
    };
    encoding_rs::Encoding::for_label(label.as_bytes())
}

/// RTF control words that stand for one character.
const RTF_SYMBOLS: &[(&str, char)] = &[
    ("lquote", '\u{2018}'),
    ("rquote", '\u{2019}'),
    ("ldblquote", '\u{201C}'),
    ("rdblquote", '\u{201D}'),
    ("endash", '\u{2013}'),
    ("emdash", '\u{2014}'),
    ("bullet", '\u{2022}'),
];

fn rtf_symbol(word: &str) -> Option<char> {
    RTF_SYMBOLS
        .iter()
        .find(|(w, _)| *w == word)
        .map(|(_, c)| *c)
}

/// Whether the last `\'hh` byte read is the lead byte of a double-byte
/// character whose trail byte is still to come. Only East Asian code pages
/// have trail bytes that can be plain ASCII letters.
fn awaits_trail_byte(bytes: &[u8], codepage: &'static encoding_rs::Encoding) -> bool {
    let is_lead: fn(u8) -> bool = if codepage == encoding_rs::SHIFT_JIS {
        |b| matches!(b, 0x81..=0x9F | 0xE0..=0xFC)
    } else if [encoding_rs::GBK, encoding_rs::EUC_KR, encoding_rs::BIG5].contains(&codepage) {
        |b| matches!(b, 0x81..=0xFE)
    } else {
        return false;
    };
    let mut i = 0;
    while i < bytes.len() {
        i += if is_lead(bytes[i]) { 2 } else { 1 };
    }
    i > bytes.len()
}

/// Decodes the `\'hh` bytes read so far, so multi-byte characters stay whole.
fn flush_rtf_bytes(
    out: &mut String,
    bytes: &mut Vec<u8>,
    codepage: &'static encoding_rs::Encoding,
) {
    if !bytes.is_empty() {
        out.push_str(&codepage.decode_without_bom_handling(bytes).0);
        bytes.clear();
    }
}

/// Plain text from RTF: drops control words and groups such as font tables.
fn rtf_text(rtf: &str) -> String {
    const SKIP_GROUPS: &[&str] = &["fonttbl", "colortbl", "stylesheet", "info", "pict", "*"];
    let mut out = String::new();
    let mut chars = rtf.chars().peekable();
    // Brace depth at which an ignored group started, if any.
    let mut skip_from: Option<usize> = None;
    let mut depth = 0usize;
    // Fallback units after each `\uN` (`\ucN`, scoped to its group; default 1).
    let mut uc = 1usize;
    let mut outer_uc: Vec<usize> = Vec::new();
    // `\'hh` bytes are in the document's code page (`\ansicpgN`, default 1252).
    let mut codepage = encoding_rs::WINDOWS_1252;
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(c) = chars.next() {
        // An escaped lead byte may be followed by a plain ASCII trail byte
        // (`\'83n` is one Shift-JIS character); it joins the pending bytes.
        if matches!(c, '\x40'..='\x7E')
            && !matches!(c, '\\' | '{' | '}')
            && awaits_trail_byte(&bytes, codepage)
        {
            bytes.push(c as u8);
            continue;
        }
        // Consecutive hex escapes form one character in multi-byte code
        // pages, and source line breaks are not text, so neither splits them.
        if !(c == '\\' && chars.peek() == Some(&'\'')) && !matches!(c, '\r' | '\n') {
            flush_rtf_bytes(&mut out, &mut bytes, codepage);
        }
        match c {
            '{' => {
                depth += 1;
                outer_uc.push(uc);
            }
            '}' => {
                if skip_from == Some(depth) {
                    skip_from = None;
                }
                depth = depth.saturating_sub(1);
                uc = outer_uc.pop().unwrap_or(1);
            }
            '\\' => {
                let mut word = String::new();
                while let Some(&n) = chars.peek() {
                    if n.is_ascii_alphabetic() {
                        word.push(n);
                        chars.next();
                    } else {
                        break;
                    }
                }
                if word.is_empty() {
                    match chars.next() {
                        Some('*') if skip_from.is_none() => skip_from = Some(depth),
                        Some('\'') => {
                            let hex: String = chars.by_ref().take(2).collect();
                            if skip_from.is_none()
                                && let Ok(b) = u8::from_str_radix(&hex, 16)
                            {
                                bytes.push(b);
                            }
                        }
                        Some('~') if skip_from.is_none() => out.push('\u{00A0}'),
                        Some('_') if skip_from.is_none() => out.push('\u{2011}'),
                        // An optional hyphen is only a line-break hint.
                        Some('-') => {}
                        Some(other) if skip_from.is_none() && !other.is_alphanumeric() => {
                            out.push(other)
                        }
                        _ => {}
                    }
                    continue;
                }
                // Optional numeric parameter and one delimiting space.
                let mut param = String::new();
                while let Some(&n) = chars.peek() {
                    if n.is_ascii_digit() || (n == '-' && param.is_empty()) {
                        param.push(n);
                        chars.next();
                    } else {
                        break;
                    }
                }
                if chars.peek() == Some(&' ') {
                    chars.next();
                }
                if word == "uc" {
                    uc = param.parse().unwrap_or(1);
                }
                if word == "ansicpg"
                    && let Some(encoding) = param.parse().ok().and_then(rtf_codepage)
                {
                    codepage = encoding;
                }
                if SKIP_GROUPS.contains(&word.as_str()) && skip_from.is_none() {
                    skip_from = Some(depth);
                }
                if skip_from.is_none() {
                    match word.as_str() {
                        "par" | "line" => out.push('\n'),
                        "tab" => out.push('\t'),
                        symbol if rtf_symbol(symbol).is_some() => {
                            out.extend(rtf_symbol(symbol));
                        }
                        "u" => {
                            if let Some(ch) = param
                                .parse::<i32>()
                                .ok()
                                .and_then(|n| char::from_u32(n.rem_euclid(65_536) as u32))
                            {
                                out.push(ch);
                            }
                            // Skip the `\ucN` fallback units that follow a Unicode
                            // escape: each is one character, one `\'hh` escape (what
                            // Word writes), one escaped symbol such as `\{`, or one
                            // symbol word such as `\bullet`. `\uc0` means there is none.
                            for _ in 0..uc {
                                match chars.peek() {
                                    Some('\\') => {
                                        let mut ahead = chars.clone();
                                        ahead.next();
                                        let len = match ahead.peek() {
                                            Some('\'') => 4,
                                            Some(c) if !c.is_ascii_alphabetic() => 2,
                                            _ => {
                                                let word: String = ahead
                                                    .by_ref()
                                                    .take_while(char::is_ascii_alphabetic)
                                                    .collect();
                                                // Other control words, such as `\par`
                                                // or formatting, end the fallback.
                                                if rtf_symbol(&word).is_none() {
                                                    break;
                                                }
                                                // The backslash, the word, and the space
                                                // that delimits it (`take_while` ate it).
                                                let delimiter =
                                                    chars.clone().nth(1 + word.len()) == Some(' ');
                                                1 + word.len() + usize::from(delimiter)
                                            }
                                        };
                                        chars.by_ref().take(len).for_each(drop);
                                    }
                                    Some('{' | '}') | None => break,
                                    Some(_) => {
                                        chars.next();
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            '\r' | '\n' => {}
            _ if skip_from.is_none() => out.push(c),
            _ => {}
        }
    }
    flush_rtf_bytes(&mut out, &mut bytes, codepage);
    out
}

/// Splits CSV/TSV text, honouring double-quoted fields.
pub fn parse_delimited(text: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            ('"', true) => quoted = false,
            ('"', false) if field.is_empty() => quoted = true,
            (d, false) if d == delimiter => row.push(std::mem::take(&mut field)),
            ('\n', false) => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            ('\r', false) => {}
            _ => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // Control characters other than tab/newline are invalid in XML 1.0.
            c if c.is_control() && c != '\t' && c != '\n' => {}
            c => out.push(c),
        }
    }
    out
}

/// Writes a Word document: one paragraph per text paragraph, page breaks kept.
pub fn write_docx(pages: &[Vec<String>], output: &Path) -> Result<(), OfficeError> {
    let mut body = String::new();
    for (i, paragraphs) in pages.iter().enumerate() {
        if i > 0 {
            body.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
        }
        for p in paragraphs {
            body.push_str("<w:p>");
            for (j, line) in p.split('\n').enumerate() {
                if j > 0 {
                    body.push_str("<w:r><w:br/></w:r>");
                }
                body.push_str(&format!(
                    r#"<w:r><w:t xml:space="preserve">{}</w:t></w:r>"#,
                    xml_escape(line)
                ));
            }
            body.push_str("</w:p>");
        }
    }
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1134" w:right="1134" w:bottom="1134" w:left="1134" w:header="709" w:footer="709" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    );
    let parts: [(&str, &str); 3] = [
        (
            "[Content_Types].xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        ),
        ("word/document.xml", &document),
    ];
    let dir = output.parent().unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    {
        let mut zip = zip::ZipWriter::new(tmp.as_file_mut());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, content) in parts {
            zip.start_file(name, options).map_err(corrupt)?;
            zip.write_all(content.as_bytes())?;
        }
        zip.finish().map_err(corrupt)?;
    }
    tmp.persist(output).map_err(|e| OfficeError::Io(e.error))?;
    Ok(())
}

/// Splits `pdftotext -layout` output into pages of paragraphs.
pub fn text_pages(text: &str) -> Vec<Vec<String>> {
    let mut pages: Vec<Vec<String>> = text
        .split('\u{c}')
        .map(|page| {
            page.split("\n\n")
                .map(|p| {
                    p.lines()
                        .map(str::trim_end)
                        .collect::<Vec<_>>()
                        .join("\n")
                        .trim_matches('\n')
                        .to_owned()
                })
                .filter(|p| !p.trim().is_empty())
                .collect()
        })
        .collect();
    while pages.last().is_some_and(Vec::is_empty) && pages.len() > 1 {
        pages.pop();
    }
    pages
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Half a document must never pass for the whole one.
    #[test]
    fn a_document_over_the_limit_is_refused_not_cut_short() {
        assert_eq!(read_bytes(&b"four"[..], 4).unwrap(), b"four");
        let error = read_bytes(&b"five!"[..], 4).unwrap_err();
        assert_eq!(error.to_string(), tr("error.document_too_large"));
    }

    #[test]
    fn pptx_content_budget_counts_all_slides() {
        let file = tempfile::Builder::new().suffix(".pptx").tempfile().unwrap();
        let slide = "<p><t>Hello</t></p>";
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for number in [2, 1] {
            zip.start_file(format!("ppt/slides/slide{number}.xml"), options)
                .unwrap();
            zip.write_all(slide.as_bytes()).unwrap();
        }
        zip.finish().unwrap();

        let expected = vec![
            Block::Heading(2, "Hello".into()),
            Block::PageBreak,
            Block::Heading(2, "Hello".into()),
        ];
        assert_eq!(read_document(file.path()).unwrap(), expected);
        assert_eq!(
            pptx_blocks_with_limit(file.path(), slide.len() * 2).unwrap(),
            expected
        );
        for budget in [0, slide.len(), slide.len() * 2 - 1] {
            assert!(matches!(
                pptx_blocks_with_limit(file.path(), budget),
                Err(OfficeError::Corrupt(message))
                    if message == "PPTX decoded content limit exceeded"
            ));
        }
    }

    fn spreadsheet_fixture(xml: &str, ext: &str) -> tempfile::NamedTempFile {
        let file = tempfile::Builder::new().suffix(ext).tempfile().unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        for (name, content) in [
            (
                "_rels/.rels",
                r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
            ),
            (
                "xl/workbook.xml",
                r#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Sheet" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            ("xl/worksheets/sheet1.xml", xml),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        file
    }

    #[test]
    fn spreadsheet_rejects_sparse_area_before_allocation() {
        // The dimension is deliberately false (or absent); only actual cells count.
        for dimension in ["", r#"<dimension ref="A1"/>"#] {
            for cells in [
                r#"<c r="A1"><v>1</v></c><c r="XFD1048576"><v>2</v></c>"#,
                r#"<c r="XFD1048576"><v>2</v></c><c r="A1"><v>1</v></c>"#,
                r#"<c r="A1"><v>1</v></c><c r="GS5000"><v>2</v></c>"#,
            ] {
                for ext in [".xlsx", ".xlsm"] {
                    let xml = format!(
                        "<worksheet>{dimension}<sheetData><row>{cells}</row></sheetData></worksheet>"
                    );
                    let file = spreadsheet_fixture(&xml, ext);
                    let error = read_document(file.path()).unwrap_err();
                    assert!(
                        matches!(error, OfficeError::Corrupt(ref s) if s.contains("cell allocation limit")),
                        "{error}"
                    );
                }
            }
        }
    }

    #[test]
    fn spreadsheet_preserves_offsets_gaps_and_values() {
        let file = spreadsheet_fixture(
            r#"<worksheet><dimension ref="A1:XFD1048576"/><sheetData>
            <row r="3"><c r="C3"><v>42</v></c><c r="E3" t="inlineStr"><is><t>hello</t></is></c></row>
            <row r="5"><c r="D5"><v>1.5</v></c></row>
            </sheetData></worksheet>"#,
            ".xlsx",
        );
        assert_eq!(
            read_document(file.path()).unwrap(),
            vec![
                Block::Heading(2, "Sheet".into()),
                Block::Table(vec![
                    vec!["42".into(), "".into(), "hello".into()],
                    vec!["".into(), "1.5".into(), "".into()],
                ]),
            ]
        );
    }

    #[test]
    fn spreadsheet_keeps_every_row() {
        let file = spreadsheet_fixture(
            r#"<worksheet><sheetData><row><c r="A1"><v>1</v></c></row>
            <row><c r="A5001"><v>2</v></c></row></sheetData></worksheet>"#,
            ".xlsx",
        );
        assert_eq!(
            read_document(file.path()).unwrap(),
            vec![
                Block::Heading(2, "Sheet".into()),
                Block::Table(vec![vec!["1".into()], vec!["2".into()]]),
            ]
        );
    }

    #[test]
    fn spreadsheet_cells_read_as_shown() {
        use rust_xlsxwriter::{Format, Workbook};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("book.xlsx");
        let mut book = Workbook::new();
        let sheet = book.add_worksheet();
        // Serial 46000 is 9 December 2025.
        for (col, (value, format)) in [
            (46_000.0, "dd/mm/yyyy"),
            (46_000.562_5, "dd/mm/yyyy hh:mm"),
            (0.5625, "hh:mm"),
            (1.25, "[h]:mm:ss"),
            (0.25, "0%"),
            (0.1234, "0.00%"),
            (-0.5, "0%;[Red]-0%"),
            (25.0, "0\"%\""),
            (0.25, "0.00"),
        ]
        .into_iter()
        .enumerate()
        {
            let format = Format::new().set_num_format(format);
            sheet
                .write_with_format(0, col as u16, value, &format)
                .unwrap();
        }
        book.save(&file).unwrap();
        let blocks = read_document(&file).unwrap();
        let Block::Table(rows) = &blocks[1] else {
            panic!("{blocks:?}")
        };
        assert_eq!(
            rows[0],
            [
                "2025-12-09",
                "2025-12-09 13:30",
                "13:30",
                "30:00:00",
                "25%",
                "12.34%",
                "-50%",
                "25",
                "0.25",
            ]
        );
    }

    #[test]
    fn old_and_utf16_text_files_read_correctly() {
        let hebrew = "שלום לכולם, זהו קובץ טקסט ישן שנשמר בעורך של חלונות.";
        let russian = "Привет, это старый текстовый файл, сохранённый в Windows.";
        let utf16 = |text: &str, bom: bool, big: bool| -> Vec<u8> {
            let units = bom.then_some(0xFEFF).into_iter().chain(text.encode_utf16());
            units
                .flat_map(|u| {
                    if big {
                        u.to_be_bytes()
                    } else {
                        u.to_le_bytes()
                    }
                })
                .collect()
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        let english = "Plain text saved as UTF-16.";
        for (bytes, expected) in [
            (
                encoding_rs::WINDOWS_1255.encode(hebrew).0.into_owned(),
                hebrew,
            ),
            (
                encoding_rs::WINDOWS_1251.encode(russian).0.into_owned(),
                russian,
            ),
            (
                encoding_rs::WINDOWS_1252
                    .encode("Größe: 5 €, naïve café")
                    .0
                    .into_owned(),
                "Größe: 5 €, naïve café",
            ),
            (utf16(hebrew, true, false), hebrew),
            (utf16(hebrew, true, true), hebrew),
            (utf16(english, false, false), english),
            (utf16(english, false, true), english),
            ([b"\xEF\xBB\xBF", hebrew.as_bytes()].concat(), hebrew),
            (hebrew.as_bytes().to_vec(), hebrew),
        ] {
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(read_text(&path).unwrap(), expected);
        }
        // A page says its own encoding.
        let page =
            "<html><head><meta charset=\"windows-1255\"></head><body><p>אב</p></body></html>";
        let path = dir.path().join("a.html");
        std::fs::write(&path, encoding_rs::WINDOWS_1255.encode(page).0).unwrap();
        assert_eq!(
            read_document(&path).unwrap(),
            [Block::Paragraph(vec![Span::plain("אב")])]
        );
    }

    const DOCX_XML: &str = r#"<w:document xmlns:w="w"><w:body>
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Title &amp; more</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">Plain </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>bold</w:t></w:r><w:r><w:rPr><w:b w:val="0"/></w:rPr><w:t> not</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/></w:numPr></w:pPr><w:r><w:t>item</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body></w:document>"#;

    #[test]
    fn docx_headings_styles_lists_tables_and_breaks() {
        let blocks = docx_blocks(DOCX_XML).expect("parse");
        assert_eq!(blocks[0], Block::Heading(1, "Title & more".into()));
        assert_eq!(
            blocks[1],
            Block::Paragraph(vec![
                Span::plain("Plain "),
                Span {
                    text: "bold".into(),
                    bold: true,
                    italic: false
                },
                Span::plain(" not")
            ])
        );
        assert_eq!(blocks[2], Block::ListItem(vec![Span::plain("item")]));
        assert_eq!(blocks[3], Block::PageBreak);
        assert_eq!(
            blocks[4],
            Block::Table(vec![vec!["A1".into(), "B1".into()]])
        );
    }

    #[test]
    fn docx_table_depth_is_bounded() {
        let nested = |depth| {
            format!(
                "{}{}",
                "<w:tbl><w:tr><w:tc>".repeat(depth),
                "</w:tc></w:tr></w:tbl>".repeat(depth)
            )
        };
        assert!(docx_blocks(&nested(MAX_DOCX_TABLE_DEPTH)).is_ok());
        assert!(matches!(docx_blocks(&nested(MAX_DOCX_TABLE_DEPTH + 1)),
            Err(OfficeError::Corrupt(message)) if message.contains("nesting limit")));
        // Empty tags take the same start-event path and must also be bounded.
        assert!(docx_blocks(&"<w:tbl/>".repeat(MAX_DOCX_TABLE_DEPTH + 1)).is_err());
    }

    #[test]
    fn docx_nested_payload_hits_copy_budget_below_depth_limit() {
        let xml = format!(
            "{}<w:p><w:r><w:t>{}</w:t></w:r></w:p>{}",
            "<w:tbl><w:tr><w:tc>".repeat(18),
            "x".repeat(4 << 20),
            "</w:tc></w:tr></w:tbl>".repeat(18)
        );
        assert!(matches!(docx_blocks(&xml),
            Err(OfficeError::Corrupt(message)) if message.contains("copy limit")));
    }

    #[test]
    fn docx_nested_table_copy_budget_is_cumulative() {
        let mut st = DocxState {
            table_copy_bytes: MAX_DOCX_TABLE_COPY_BYTES - 8,
            ..DocxState::default()
        };
        let rows = vec![vec!["a".into(), "b".into()], vec!["cd".into()]];
        st.append_nested_table(&rows)
            .expect("exact budget including separators");
        assert_eq!(st.cell, "a | b\ncd");
        assert_eq!(st.table_copy_bytes, MAX_DOCX_TABLE_COPY_BYTES);
        assert!(st.append_nested_table(&[vec!["x".into()]]).is_err());
        assert_eq!(st.cell, "a | b\ncd", "reject before copying");
    }

    #[test]
    fn docx_nested_table_keeps_outer_cells() {
        let xml = r#"<w:document xmlns:w="w"><w:body><w:tbl><w:tr>
<w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
<w:tc><w:p><w:r><w:t>before</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>x</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>y</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:tc>
<w:tc><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc>
</w:tr></w:tbl></w:body></w:document>"#;
        assert_eq!(
            docx_blocks(xml).expect("parse"),
            vec![Block::Table(vec![vec![
                "A".into(),
                "before\nx | y".into(),
                "C".into()
            ]])]
        );
    }

    #[test]
    fn odf_nested_table_keeps_outer_cells() {
        let xml = r#"<office:document-content xmlns:office="o" xmlns:text="t" xmlns:table="b"><office:body><office:text>
<table:table><table:table-row>
<table:table-cell><text:p>A</text:p></table:table-cell>
<table:table-cell><text:p>before</text:p><table:table><table:table-row><table:table-cell><text:p>x</text:p></table:table-cell><table:table-cell><text:p>y</text:p></table:table-cell></table:table-row></table:table></table:table-cell>
<table:table-cell><text:p>C</text:p></table:table-cell>
</table:table-row></table:table>
</office:text></office:body></office:document-content>"#;
        assert_eq!(
            odf_blocks(xml).expect("parse"),
            vec![Block::Table(vec![vec![
                "A".into(),
                "before\nx | y".into(),
                "C".into()
            ]])]
        );
    }

    #[test]
    fn odf_heading_in_a_table_cell_stays_in_the_cell() {
        let xml = r#"<office:document-content xmlns:office="o" xmlns:text="t" xmlns:table="b"><office:body><office:text>
<table:table><table:table-row><table:table-cell><text:h text:outline-level="2">Name</text:h></table:table-cell></table:table-row></table:table>
<text:p>Body</text:p>
</office:text></office:body></office:document-content>"#;
        assert_eq!(
            odf_blocks(xml).expect("parse"),
            vec![
                Block::Table(vec![vec!["Name".into()]]),
                Block::Paragraph(vec![Span::plain("Body")]),
            ]
        );
    }

    #[test]
    fn docx_page_break_in_a_table_cell_does_not_leak_past_the_table() {
        let xml = r#"<w:document xmlns:w="w"><w:body>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>A</w:t><w:br w:type="page"/></w:r></w:p></w:tc></w:tr></w:tbl>
<w:p><w:r><w:t>Body</w:t></w:r></w:p>
</w:body></w:document>"#;
        assert_eq!(
            docx_blocks(xml).expect("parse"),
            vec![
                Block::Table(vec![vec!["A".into()]]),
                Block::Paragraph(vec![Span {
                    text: "Body".into(),
                    bold: false,
                    italic: false,
                }]),
            ]
        );
    }

    #[test]
    fn odf_nested_payload_hits_copy_budget_before_copying() {
        let xml = format!(
            "{}<text:p>{}</text:p>{}",
            "<table:table><table:table-row><table:table-cell>".repeat(18),
            "x".repeat(4 << 20),
            "</table:table-cell></table:table-row></table:table>".repeat(18)
        );
        assert!(matches!(odf_blocks(&xml),
            Err(OfficeError::Corrupt(message)) if message.contains("copy limit")));
    }

    #[test]
    fn odf_reads_headings_spaces_and_tables() {
        let xml = r#"<office:document-content xmlns:office="o" xmlns:text="t" xmlns:table="b"><office:body><office:text>
<text:h text:outline-level="2">Intro</text:h><text:p>a<text:s text:c="2"/>b</text:p>
<text:list><text:list-item><text:p>one</text:p></text:list-item></text:list>
<table:table><table:table-row><table:table-cell><text:p>x</text:p></table:table-cell></table:table-row></table:table>
</office:text></office:body></office:document-content>"#;
        let blocks = odf_blocks(xml).expect("parse");
        assert_eq!(blocks[0], Block::Heading(2, "Intro".into()));
        assert_eq!(blocks[1], Block::Paragraph(vec![Span::plain("a  b")]));
        assert_eq!(blocks[2], Block::ListItem(vec![Span::plain("one")]));
        assert_eq!(blocks[3], Block::Table(vec![vec!["x".into()]]));
    }

    #[test]
    fn csv_handles_quotes_and_commas() {
        let rows = parse_delimited("a,\"b, c\",\"say \"\"hi\"\"\"\n1,2,3\n", ',');
        assert_eq!(
            rows,
            vec![vec!["a", "b, c", "say \"hi\""], vec!["1", "2", "3"]]
        );
    }

    #[test]
    fn entity_decoding_preserves_limits_and_malformed_text() {
        assert_eq!(
            decode_entities("&amp;&lt;&gt;&quot;&apos;&nbsp;&#65;&#x1F600;"),
            "&<>\"'\u{a0}A😀"
        );
        assert_eq!(decode_entities("&#000000065;"), "A"); // 10-byte name
        for text in [
            "&#0000000065;", // 11-byte name
            "&unknown;",
            "&#xD800;",
            "&#1114112;",
            "&amp",
            "&;",
            "&123456789é;",
            "&12345678😀;",
            "&éééééé;",
        ] {
            assert_eq!(decode_entities(text), text);
        }
        assert_eq!(decode_entities("&&amp; &bad;&lt;"), "&& &bad;<");
    }

    #[test]
    fn html_handles_many_unterminated_entities() {
        let text = "&".repeat(1_000_000);
        for suffix in ["", ";", "&amp;"] {
            let html = format!("<p>{text}{suffix}</p>");
            let expected = format!("{text}{}", if suffix == "&amp;" { "&" } else { suffix });
            assert_eq!(
                html_blocks(&html),
                vec![Block::Paragraph(vec![Span::plain(expected)])]
            );
        }
    }

    #[test]
    fn html_and_markdown_structure() {
        let html = "<html><head><title>x</title></head><body><h1>Top</h1><p>One &amp; two</p><ul><li>it</li></ul><table><tr><td>c1</td><td>c2</td></tr></table><script>bad()</script></body></html>";
        let blocks = html_blocks(html);
        assert_eq!(blocks[0], Block::Heading(1, "Top".into()));
        assert_eq!(blocks[1], Block::Paragraph(vec![Span::plain("One & two")]));
        assert_eq!(blocks[2], Block::ListItem(vec![Span::plain("it")]));
        assert_eq!(
            blocks[3],
            Block::Table(vec![vec!["c1".into(), "c2".into()]])
        );
        assert!(!format!("{blocks:?}").contains("bad()"));
        let md = markdown_blocks("# Head\n\nsome\ntext\n\n- point");
        assert_eq!(
            md,
            vec![
                Block::Heading(1, "Head".into()),
                Block::Paragraph(vec![Span::plain("some text")]),
                Block::ListItem(vec![Span::plain("point")])
            ]
        );
    }

    #[test]
    fn html_heading_level_does_not_outlive_its_heading() {
        let body = || Block::Paragraph(vec![Span::plain("Body")]);
        // An empty heading leaves nothing to style.
        assert_eq!(html_blocks("<h2></h2><p>Body</p>"), vec![body()]);
        // A heading in a cell is cell text, and the level stays inside it.
        assert_eq!(
            html_blocks("<p>Intro</p><table><tr><td><h2>Name</h2></td></tr></table><p>Body</p>"),
            vec![
                Block::Paragraph(vec![Span::plain("Intro")]),
                Block::Table(vec![vec!["Name".into()]]),
                body(),
            ]
        );
        // Headings in one cell keep a word break between them.
        assert_eq!(
            html_blocks("<table><tr><td><h2>Name</h2><h2>Value</h2></td></tr></table>"),
            vec![Block::Table(vec![vec!["Name Value".into()]])]
        );
        // Markup inside a heading still keeps it a heading.
        assert_eq!(
            html_blocks("<h3><span>Title</span></h3><p>Body</p>"),
            vec![Block::Heading(3, "Title".into()), body()]
        );
    }

    #[test]
    fn rtf_drops_control_groups() {
        let rtf = r"{\rtf1\ansi{\fonttbl{\f0 Arial;}}\f0 Hello \b world\b0\par caf\'e9 \u8364?}";
        let text = rtf_text(rtf);
        assert!(text.starts_with("Hello world\ncafé €"), "{text:?}");
        assert!(!text.contains("Arial"));
    }

    #[test]
    fn rtf_word_unicode_fallbacks_are_skipped() {
        // Word writes each non-ASCII letter as \uN followed by a \'hh fallback.
        let rtf = r"{\rtf1\ansi\ansicpg1251\uc1 \u1055\'cf\u1088\'f0\u1080\'e8 \u1513\'f9!}";
        assert_eq!(rtf_text(rtf), "При ש!");
    }

    #[test]
    fn rtf_fallback_count_follows_uc_and_its_group() {
        // `\uc0` means no fallback, so the hex escape is real text.
        assert_eq!(rtf_text(r"{\rtf1\ansi\uc0\u945\'42}"), "αB");
        // `\ucN` is scoped to its group and restored when the group ends.
        let rtf = r"{\uc2\u945ab{\uc0\u946\'43}\u947xyZ}";
        assert_eq!(rtf_text(rtf), "αβCγZ");
        // An escaped symbol such as `\{` is one whole fallback unit.
        assert_eq!(rtf_text(r"{\rtf1\ansi\uc2\u945\'61\{Z}"), "αZ");
        // So is a symbol word: `\bullet` as the fallback prints no second bullet.
        assert_eq!(rtf_text(r"{\rtf1\ansi\uc1\u8226\bullet X}"), "•X");
        assert_eq!(rtf_text(r"{\rtf1\ansi\uc1\u8226\bullet\par X}"), "•\nX");
        // Other control words end the fallback and still apply.
        assert_eq!(rtf_text(r"{\rtf1\ansi\uc1\u945\par X}"), "α\nX");
        // Without a fallback, `\bullet` is text.
        assert_eq!(rtf_text(r"{\rtf1\ansi\uc0\u8226\bullet X}"), "••X");
    }

    #[test]
    fn rtf_hex_escapes_follow_the_code_page() {
        // Word writes ANSI characters as bare `\'hh`; 0x80-0x9F are not Latin-1.
        let rtf = r"{\rtf1\ansi\ansicpg1252 \'93Hi\'94 \'96 5\'80\'85}";
        assert_eq!(
            rtf_text(rtf),
            "\u{201C}Hi\u{201D} \u{2013} 5\u{20AC}\u{2026}"
        );
        // Without `\uN`, Cyrillic text is only in the code page.
        assert_eq!(rtf_text(r"{\rtf1\ansi\ansicpg1251 \'cf\'f0\'e8}"), "При");
        // Multi-byte code pages: consecutive escapes are one character.
        assert_eq!(rtf_text(r"{\rtf1\ansi\ansicpg932 \'82\'a0}"), "あ");
        // A source line break inside a character doesn't split it.
        assert_eq!(
            rtf_text("{\\rtf1\\ansi\\ansicpg65001 \\'e2\n\\'82\\'ac}"),
            "€"
        );
        // An escaped lead byte may take a plain ASCII trail byte.
        assert_eq!(rtf_text(r"{\rtf1\ansi\ansicpg932 \'83n}"), "ハ");
        assert_eq!(rtf_text(r"{\rtf1\ansi\ansicpg932 \'83\'6e}"), "ハ");
        // Single-byte code pages never join a plain letter to an escape.
        assert_eq!(rtf_text(r"{\rtf1\ansi\ansicpg1251 \'cfn}"), "Пn");
        // No `\ansicpg` means Windows-1252, as Word assumes.
        assert_eq!(rtf_text(r"{\rtf1\ansi caf\'e9\'92s}"), "café’s");
    }

    #[test]
    fn rtf_symbol_words_and_control_symbols_become_text() {
        let rtf =
            r"{\rtf1\ansi \ldblquote a\rdblquote \lquote b\rquote \endash c\emdash \bullet d}";
        // The space after a control word is its delimiter, not text.
        assert_eq!(rtf_text(rtf), "“a”‘b’–c—•d");
        assert_eq!(
            rtf_text(r"{\rtf1 a\~b\_c co\-op}"),
            "a\u{00A0}b\u{2011}c coop"
        );
    }

    #[test]
    fn docx_round_trip_through_writer_and_reader() {
        let dir = tempfile::tempdir().expect("tempdir");
        let out = dir.path().join("t.docx");
        write_docx(
            &[
                vec!["Hello <world> & co".into(), "line1\nline2".into()],
                vec!["page two".into()],
            ],
            &out,
        )
        .expect("write");
        let blocks = read_document(&out).expect("read back");
        let text = format!("{blocks:?}");
        assert!(
            text.contains("Hello <world> & co") && text.contains("page two"),
            "{text}"
        );
        assert!(blocks.contains(&Block::PageBreak));
    }

    #[test]
    fn layout_text_splits_into_pages_and_paragraphs() {
        let pages = text_pages("Title\n\nBody line 1\nBody line 2\n\u{c}Next page\n\u{c}");
        assert_eq!(
            pages,
            vec![
                vec!["Title".to_owned(), "Body line 1\nBody line 2".to_owned()],
                vec!["Next page".to_owned()]
            ]
        );
    }
}
