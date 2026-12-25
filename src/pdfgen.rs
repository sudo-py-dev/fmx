//! Native document rendering to PDF: a small layout engine (wrapped text,
//! headings, lists, tables, page breaks). [`crate::pdfwrite`] writes the file.

use std::fmt::Write as _;
use std::path::Path;

use crate::i18n::tr;
use crate::pdftext::{Fonts, Line, direction, line_text, runs_width};
use crate::pdfwrite::{Glyphs, write_pdf};

pub const PAGE_W: f32 = 595.0;
pub const PAGE_H: f32 = 842.0;
const MARGIN: f32 = 56.0;
const BODY_SIZE: f32 = 10.5;
const TABLE_SIZE: f32 = 9.0;
const LINE_GAP: f32 = 1.38;
const PARA_GAP: f32 = 6.0;
const LIST_INDENT: f32 = 18.0;
const CELL_PAD: f32 = 4.0;
const ITALIC_SKEW: f32 = 0.2;
// Include absent cells: ragged tables are rendered as rectangular grids.
const MAX_TABLE_COLUMNS: usize = 256;
const MAX_TABLE_ROWS: usize = 500_000;
const MAX_TABLE_CELLS: usize = 500_000;
const MAX_TABLE_BUFFER_BYTES: usize = 128 << 20;

/// Check the entire document before any rectangular scans or allocations.
fn check_tables(blocks: &[Block]) -> Result<(), PdfError> {
    let mut remaining = MAX_TABLE_CELLS;
    for block in blocks {
        if let Block::Table(rows) = block {
            if rows.len() > MAX_TABLE_ROWS {
                return Err(PdfError::TooLarge);
            }
            let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
            if cols > MAX_TABLE_COLUMNS {
                return Err(PdfError::TooLarge);
            }
            let cells = rows.len().checked_mul(cols).ok_or(PdfError::TooLarge)?;
            remaining = remaining.checked_sub(cells).ok_or(PdfError::TooLarge)?;
        }
    }
    Ok(())
}
/// Line width for the "fill and stroke" render mode that fakes bold.
const BOLD_STROKE: f32 = 0.035;

/// A run of text with one style.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
}

impl Span {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            bold: false,
            italic: false,
        }
    }
}

/// Document content in reading order.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(u8, String),
    Paragraph(Vec<Span>),
    ListItem(Vec<Span>),
    Table(Vec<Vec<String>>),
    PageBreak,
}

#[derive(Debug)]
pub enum PdfError {
    Font,
    /// More table cells than one PDF can hold.
    TooLarge,
    Io(std::io::Error),
}

impl From<PdfError> for std::io::Error {
    fn from(e: PdfError) -> Self {
        match e {
            PdfError::Io(e) => e,
            PdfError::Font => Self::other("the PDF font could not be read"),
            PdfError::TooLarge => Self::other(tr("error.table_too_large")),
        }
    }
}

impl From<std::io::Error> for PdfError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// A word (or forced break) ready for line breaking.
#[derive(Clone, Debug)]
enum Token {
    Word {
        text: String,
        bold: bool,
        italic: bool,
    },
    Break,
}

impl Token {
    fn text(&self) -> &str {
        match self {
            Self::Word { text, .. } => text,
            Self::Break => "",
        }
    }
}

fn tokenize(spans: &[Span]) -> Vec<Token> {
    let mut tokens = Vec::new();
    for span in spans {
        let text = span.text.replace('\t', "    ");
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                tokens.push(Token::Break);
            }
            for word in line.split(' ').filter(|w| !w.is_empty()) {
                tokens.push(Token::Word {
                    text: word.to_owned(),
                    bold: span.bold,
                    italic: span.italic,
                });
            }
        }
    }
    tokens
}

/// Greedy line breaking; words longer than a line are split by characters.
fn wrap(font: &Fonts, tokens: &[Token], size: f32, max_width: f32) -> Vec<Line> {
    let space = font.width(" ", size);
    let mut lines: Vec<Line> = vec![Vec::new()];
    let mut used = 0.0f32;
    for token in tokens {
        let Token::Word { text, bold, italic } = token else {
            lines.push(Vec::new());
            used = 0.0;
            continue;
        };
        let w = font.width(text, size);
        let line = lines.last_mut().expect("at least one line");
        let needed = if line.is_empty() { w } else { used + space + w };
        if needed <= max_width {
            used = needed;
            line.push((text.clone(), *bold, *italic));
            continue;
        }
        if !line.is_empty() {
            lines.push(Vec::new());
        }
        if w <= max_width {
            lines
                .last_mut()
                .unwrap()
                .push((text.clone(), *bold, *italic));
            used = w;
            continue;
        }
        // Scan the original word forwards. Never measure or copy a shrinking
        // suffix: each character is visited only a constant number of times.
        let mut start = 0;
        let mut acc = 0.0;
        for (idx, c) in text.char_indices() {
            let advance = font.char_width(c, size);
            if acc + advance > max_width && idx > start {
                lines
                    .last_mut()
                    .unwrap()
                    .push((text[start..idx].to_owned(), *bold, *italic));
                lines.push(Vec::new());
                start = idx;
                acc = 0.0;
            }
            acc += advance;
        }
        let tail = &text[start..];
        lines
            .last_mut()
            .unwrap()
            .push((tail.to_owned(), *bold, *italic));
        used = font.width(tail, size);
        // Even a line narrower than one glyph must make progress.
        if used > max_width {
            lines.push(Vec::new());
            used = 0.0;
        }
    }
    lines
}

/// Whether a document, paragraph or table runs from right to left.
fn runs_rtl<'a>(texts: impl IntoIterator<Item = &'a str>) -> Option<bool> {
    texts.into_iter().find_map(direction)
}

/// The direction of the whole document, for text that does not say its own.
fn document_rtl(blocks: &[Block]) -> bool {
    blocks
        .iter()
        .find_map(|block| match block {
            Block::Heading(_, text) => direction(text),
            Block::Paragraph(spans) | Block::ListItem(spans) => {
                runs_rtl(spans.iter().map(|s| s.text.as_str()))
            }
            Block::Table(rows) => runs_rtl(rows.iter().flatten().map(String::as_str)),
            Block::PageBreak => None,
        })
        .unwrap_or(false)
}

/// Builds page content streams and records which glyphs were used.
struct Layout<'f> {
    font: &'f Fonts,
    pages: Vec<String>,
    page: String,
    completed_bytes: usize,
    y: f32,
    glyphs: Glyphs,
    rtl: bool,
}

impl<'f> Layout<'f> {
    fn new(font: &'f Fonts, rtl: bool) -> Self {
        Self {
            font,
            pages: Vec::new(),
            page: String::new(),
            completed_bytes: 0,
            y: PAGE_H - MARGIN,
            glyphs: Glyphs::new(font),
            rtl,
        }
    }

    fn content_width() -> f32 {
        PAGE_W - 2.0 * MARGIN
    }

    fn new_page(&mut self) {
        self.completed_bytes = self.completed_bytes.saturating_add(self.page.len());
        self.pages.push(std::mem::take(&mut self.page));
        self.y = PAGE_H - MARGIN;
    }

    fn ensure(&mut self, height: f32) {
        if self.y - height < MARGIN && !self.page.is_empty() {
            self.new_page();
        }
    }

    /// Writes a line that starts at `edge`: its right end when `rtl`, else its left.
    fn line(&mut self, edge: f32, y: f32, size: f32, line: &Line, rtl: bool) {
        let text = line_text(line);
        let runs = self.font.place(line, rtl);
        let mut x = edge;
        if rtl {
            x -= runs_width(&runs, size);
        }
        for run in &runs {
            let skew = if run.italic { ITALIC_SKEW } else { 0.0 };
            let (mode, stroke) = if run.bold {
                (2, size * BOLD_STROKE)
            } else {
                (0, 0.0)
            };
            let shown = self.glyphs.show(self.font, run, &text, size);
            let _ = writeln!(
                self.page,
                "BT /F{} {size:.2} Tf {mode} Tr {stroke:.3} w 1 0 {skew:.2} 1 {x:.2} {y:.2} Tm {shown} ET",
                run.face + 1
            );
            x += runs_width(std::slice::from_ref(run), size);
        }
    }

    fn line_height(size: f32) -> f32 {
        size * LINE_GAP
    }

    fn paragraph(&mut self, spans: &[Span], size: f32, indent: f32, bullet: bool) {
        let mut rtl = runs_rtl(spans.iter().map(|s| s.text.as_str())).unwrap_or(self.rtl);
        let tokens = tokenize(spans);
        for (n, part) in tokens.split(|t| matches!(t, Token::Break)).enumerate() {
            // Each line of a poem or an address runs its own way.
            rtl = runs_rtl(part.iter().map(Token::text)).unwrap_or(rtl);
            self.part(part, size, indent, bullet && n == 0, rtl);
        }
        self.y -= PARA_GAP;
    }

    /// Lines without a forced break between them.
    fn part(&mut self, tokens: &[Token], size: f32, indent: f32, bullet: bool, rtl: bool) {
        let lines = wrap(self.font, tokens, size, Self::content_width() - indent);
        let lh = Self::line_height(size);
        // The distance from the side where the text begins.
        let from_start = |distance: f32| {
            if rtl {
                PAGE_W - MARGIN - distance
            } else {
                MARGIN + distance
            }
        };
        for (i, line) in lines.iter().enumerate() {
            self.ensure(lh);
            self.y -= lh;
            if bullet && i == 0 {
                let dot = vec![("•".to_owned(), false, false)];
                let edge = from_start(indent - LIST_INDENT * 0.7);
                self.line(edge, self.y, size, &dot, rtl);
            }
            self.line(from_start(indent), self.y, size, line, rtl);
        }
    }

    fn heading(&mut self, level: u8, text: &str) {
        let size = match level {
            1 => 20.0,
            2 => 16.0,
            3 => 13.5,
            _ => 12.0,
        };
        // Keep a heading together with at least two lines that follow it.
        self.ensure(Self::line_height(size) + 2.0 * Self::line_height(BODY_SIZE) + 8.0);
        self.y -= 6.0;
        self.paragraph(
            &[Span {
                text: text.to_owned(),
                bold: true,
                italic: false,
            }],
            size,
            0.0,
            false,
        );
    }

    /// Shares the page width by each column's longest text, with a floor.
    fn column_widths(&self, rows: &[Vec<String>], cols: usize) -> Vec<f32> {
        let total = Self::content_width();
        let longest: Vec<f32> = (0..cols)
            .map(|c| {
                rows.iter()
                    .filter_map(|r| r.get(c))
                    .map(|t| self.font.width(t, TABLE_SIZE))
                    .fold(24.0f32, f32::max)
                    .min(total)
            })
            .collect();
        let sum: f32 = longest.iter().sum();
        let floor = (total / cols as f32 * 0.35).min(40.0);
        let mut widths: Vec<f32> = longest
            .iter()
            .map(|w| (w / sum * total).max(floor))
            .collect();
        let scale = total / widths.iter().sum::<f32>();
        widths.iter_mut().for_each(|w| *w *= scale);
        widths
    }

    fn table(&mut self, rows: &[Vec<String>]) -> Result<(), PdfError> {
        let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
        if cols == 0 {
            return Ok(());
        }
        let rtl = runs_rtl(rows.iter().flatten().map(String::as_str)).unwrap_or(self.rtl);
        let widths = self.column_widths(rows, cols);
        let lh = Self::line_height(TABLE_SIZE);
        let max_lines = ((PAGE_H - 2.0 * MARGIN - 2.0 * CELL_PAD) / lh)
            .floor()
            .max(1.0) as usize;
        for row in rows {
            let cells: Vec<(Vec<Line>, bool)> = (0..cols)
                .map(|c| {
                    let text = row.get(c).map_or("", String::as_str);
                    let tokens = tokenize(&[Span::plain(text)]);
                    let width = widths[c] - 2.0 * CELL_PAD;
                    let lines = wrap(self.font, &tokens, TABLE_SIZE, width);
                    (lines, direction(text).unwrap_or(rtl))
                })
                .collect();
            let tallest = cells.iter().map(|(lines, _)| lines.len()).max();
            // A row taller than a page goes on in the next one.
            for from in (0..tallest.unwrap_or(1).max(1)).step_by(max_lines) {
                self.row_part(&cells, &widths, from, max_lines, rtl);
                // Completed page streams must not accumulate without a bound.
                if self.completed_bytes.saturating_add(self.page.len()) > MAX_TABLE_BUFFER_BYTES {
                    return Err(PdfError::TooLarge);
                }
            }
        }
        self.y -= PARA_GAP * 2.0;
        Ok(())
    }

    /// Draws up to `max_lines` lines of a table row, beginning at line `from`.
    fn row_part(
        &mut self,
        cells: &[(Vec<Line>, bool)],
        widths: &[f32],
        from: usize,
        max_lines: usize,
        rtl: bool,
    ) {
        let lh = Self::line_height(TABLE_SIZE);
        let parts: Vec<&[Line]> = cells
            .iter()
            .map(|(lines, _)| &lines[from.min(lines.len())..(from + max_lines).min(lines.len())])
            .collect();
        let tallest = parts.iter().map(|p| p.len()).max().unwrap_or(1).max(1);
        let height = tallest as f32 * lh + 2.0 * CELL_PAD;
        self.ensure(height);
        let top = self.y;
        let mut used = 0.0;
        for (c, lines) in parts.iter().enumerate() {
            let width = widths[c];
            let x = if rtl {
                PAGE_W - MARGIN - used - width
            } else {
                MARGIN + used
            };
            let _ = writeln!(
                self.page,
                "0.6 G 0.5 w {x:.2} {:.2} {width:.2} {height:.2} re S",
                top - height
            );
            let cell_rtl = cells[c].1;
            let edge = if cell_rtl {
                x + width - CELL_PAD
            } else {
                x + CELL_PAD
            };
            let mut y = top - CELL_PAD;
            for line in *lines {
                y -= lh;
                self.line(edge, y + lh * 0.25, TABLE_SIZE, line, cell_rtl);
            }
            used += width;
        }
        self.y = top - height;
    }

    fn finish(mut self) -> (Vec<String>, Glyphs) {
        if !self.page.is_empty() || self.pages.is_empty() {
            self.pages.push(std::mem::take(&mut self.page));
        }
        (self.pages, self.glyphs)
    }
}

/// Lays out `blocks` on A4 pages and writes the PDF to `output` atomically.
pub fn render(blocks: &[Block], output: &Path) -> Result<(), PdfError> {
    check_tables(blocks)?;
    let font = Fonts::load()?;
    let mut layout = Layout::new(&font, document_rtl(blocks));
    for block in blocks {
        match block {
            Block::Heading(level, text) => layout.heading(*level, text),
            Block::Paragraph(spans) => layout.paragraph(spans, BODY_SIZE, 0.0, false),
            Block::ListItem(spans) => layout.paragraph(spans, BODY_SIZE, LIST_INDENT, true),
            Block::Table(rows) => layout.table(rows)?,
            Block::PageBreak => layout.new_page(),
        }
    }
    let (pages, glyphs) = layout.finish();
    write_pdf(&font, &pages, &glyphs, output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<Block> {
        vec![
            Block::Heading(1, "Quarterly report".into()),
            Block::Paragraph(vec![
                Span::plain("Sales rose in "),
                Span {
                    text: "every".into(),
                    bold: true,
                    italic: false,
                },
                Span::plain(" region - including Zürich and Москва."),
            ]),
            Block::ListItem(vec![Span::plain("First point")]),
            Block::Table(vec![
                vec!["Region".into(), "Total".into()],
                vec!["North".into(), "1,200".into()],
            ]),
            Block::PageBreak,
            Block::Paragraph(vec![Span::plain("x".repeat(400))]),
        ]
    }

    #[test]
    fn rejects_ragged_expansion_without_replacing_output() {
        // About 5 KB of CSV would otherwise expand to 500,200 cells.
        let csv = format!("{}\n{}", ",".repeat(199), "x\n".repeat(2_500));
        let rows = crate::office::parse_delimited(&csv, ',');
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("existing.pdf");
        std::fs::write(&out, b"existing").unwrap();
        assert!(matches!(
            render(&[Block::Table(rows)], &out),
            Err(PdfError::TooLarge)
        ));
        assert_eq!(std::fs::read(out).unwrap(), b"existing");
    }

    #[test]
    fn table_limits_include_all_tables_and_empty_rows() {
        let table = Block::Table(vec![vec![String::new(); 100]; 2_500]);
        assert!(check_tables(&[table.clone(), table.clone()]).is_ok());
        assert!(check_tables(&[table.clone(), table.clone(), table]).is_err());
        assert!(check_tables(&[Block::Table(vec![vec![]; MAX_TABLE_ROWS + 1])]).is_err());
        assert!(
            check_tables(&[Block::Table(vec![vec![
                String::new();
                MAX_TABLE_COLUMNS + 1
            ]])])
            .is_err()
        );
        assert!(check_tables(&[Block::Table(vec![])]).is_ok());
    }

    #[test]
    fn table_buffer_limit_counts_completed_pages() {
        let font = Fonts::load().unwrap();
        let mut layout = Layout::new(&font, false);
        layout.page = " ".repeat(MAX_TABLE_BUFFER_BYTES);
        layout.new_page();
        assert!(layout.table(&[vec!["cell".into()]]).is_err());
    }

    #[test]
    fn small_ragged_table_preserves_rectangular_borders() {
        let font = Fonts::load().unwrap();
        let mut layout = Layout::new(&font, false);
        layout
            .table(&[vec!["a".into(), "b".into()], vec!["c".into()]])
            .unwrap();
        let (pages, _) = layout.finish();
        assert_eq!(pages[0].matches(" re S").count(), 4);
    }

    #[test]
    fn wraps_and_splits_long_words() {
        let font = Fonts::load().expect("font");
        let lines = wrap(
            &font,
            &tokenize(&[Span::plain("a ".repeat(200))]),
            10.0,
            200.0,
        );
        assert!(lines.len() > 1);
        let long = wrap(
            &font,
            &tokenize(&[Span::plain("w".repeat(300))]),
            10.0,
            100.0,
        );
        assert!(long.len() > 3, "an overlong word is broken up");
        assert!(
            long.iter()
                .all(|l| l.iter().map(|(w, _, _)| font.width(w, 10.0)).sum::<f32>() <= 100.5)
        );
    }

    #[test]
    fn long_unicode_word_preserves_text_and_style_at_narrow_widths() {
        let font = Fonts::load().expect("font");
        let text = "éЖ界".repeat(20_000);
        let tokens = tokenize(&[Span {
            text: text.clone(),
            bold: true,
            italic: true,
        }]);
        for width in [100.0, 0.0, -1.0] {
            let lines = wrap(&font, &tokens, BODY_SIZE, width);
            let mut restored = String::new();
            for line in &lines {
                for (chunk, bold, italic) in line {
                    assert!(*bold && *italic);
                    assert!(!chunk.is_empty());
                    if width <= 0.0 {
                        assert_eq!(chunk.chars().count(), 1);
                    } else {
                        assert!(font.width(chunk, BODY_SIZE) <= width + 0.001);
                    }
                    restored.push_str(chunk);
                }
            }
            assert_eq!(restored, text);
        }
    }

    #[test]
    fn wrapping_keeps_breaks_and_fills_the_last_split_line() {
        let font = Fonts::load().expect("font");
        let width = font.width("www", 10.0) + 0.01;
        let lines = wrap(
            &font,
            &tokenize(&[Span::plain("wwww i\n\nend")]),
            10.0,
            width,
        );
        assert_eq!(lines[0][0].0, "www");
        assert_eq!(
            lines[1].iter().map(|w| w.0.as_str()).collect::<Vec<_>>(),
            ["w", "i"]
        );
        assert!(lines[2].is_empty());
        assert_eq!(lines[3][0].0, "end");
    }

    #[test]
    fn writes_valid_pdf_with_correct_xref() {
        let dir = tempfile::tempdir().expect("tempdir");
        let out = dir.path().join("doc.pdf");
        render(&sample(), &out).expect("render");
        let bytes = std::fs::read(&out).expect("read");
        assert!(bytes.starts_with(b"%PDF-1.7"));
        let text = String::from_utf8_lossy(&bytes);
        let xref_at: usize = text
            .rsplit("startxref\n")
            .next()
            .and_then(|t| t.lines().next())
            .and_then(|n| n.parse().ok())
            .expect("startxref");
        let table = String::from_utf8_lossy(&bytes[xref_at..]);
        for (n, line) in table
            .lines()
            .skip(3)
            .take_while(|l| l.len() >= 18 && l.ends_with('n'))
            .enumerate()
        {
            let offset: usize = line[..10].parse().expect("offset");
            assert!(
                bytes[offset..].starts_with(format!("{} 0 obj", n + 1).as_bytes()),
                "object {}",
                n + 1
            );
        }
        assert!(text.contains("/Count 2"), "page break makes two pages");
    }

    /// With Poppler available, the embedded text must extract back as written.
    #[test]
    fn text_round_trips_through_pdftotext() {
        let Some(pdftotext) = crate::externals::Toolbox::detect(None)
            .get(crate::externals::External::Pdftotext)
            .map(Path::to_path_buf)
        else {
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let pdf = dir.path().join("doc.pdf");
        render(&sample(), &pdf).expect("render");
        let txt = dir.path().join("doc.txt");
        // UTF-8 like the PDF → TXT tool; Windows builds default to Latin-1.
        let status = std::process::Command::new(pdftotext)
            .args(["-enc", "UTF-8"])
            .arg(&pdf)
            .arg(&txt)
            .status()
            .expect("pdftotext");
        assert!(status.success());
        let extracted = std::fs::read_to_string(&txt).expect("text");
        for needle in [
            "Quarterly report",
            "Sales rose in every region",
            "Zürich",
            "Москва",
            "North",
            "1,200",
        ] {
            assert!(
                extracted.contains(needle),
                "missing {needle:?} in {extracted:?}"
            );
        }
    }

    /// The text Poppler reads back from `blocks`, without direction marks.
    fn extracted(blocks: &[Block]) -> Option<String> {
        let tools = crate::externals::Toolbox::detect(None);
        let pdftotext = tools.get(crate::externals::External::Pdftotext)?;
        let dir = tempfile::tempdir().expect("tempdir");
        let pdf = dir.path().join("doc.pdf");
        render(blocks, &pdf).expect("render");
        let run = std::process::Command::new(pdftotext)
            .args(["-enc", "UTF-8"])
            .arg(&pdf)
            .arg("-")
            .output()
            .expect("pdftotext");
        assert!(run.status.success());
        let mut text = String::from_utf8(run.stdout).expect("UTF-8");
        text.retain(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'));
        Some(text)
    }

    #[test]
    fn hebrew_and_arabic_can_be_read_and_searched() {
        let Some(text) = extracted(&[
            Block::Heading(1, "דוח רבעוני".into()),
            Block::Paragraph(vec![Span::plain("המחיר עלה ב-25 אחוז (USB) ← בשנת 2024.")]),
            Block::ListItem(vec![Span::plain("مرحبا بالعالم")]),
            Block::Paragraph(vec![Span::plain("السلام جديد")]),
            Block::Table(vec![vec!["שם".into(), "סכום".into()]]),
        ]) else {
            return;
        };
        for needle in [
            "דוח רבעוני",
            "המחיר עלה",
            "25",
            "USB",
            "←",
            "2024",
            "مرحبا",
            "بالعالم",
            "السلام",
            "جديد",
            "שם",
            "סכום",
        ] {
            assert!(text.contains(needle), "missing {needle:?} in {text:?}");
        }
        assert!(!text.contains('?'), "{text:?}");
    }

    #[test]
    fn a_table_row_taller_than_a_page_keeps_all_its_text() {
        let long: Vec<String> = (0..3_000).map(|n| format!("w{n}")).collect();
        let Some(text) = extracted(&[Block::Table(vec![vec![long.join(" "), "b".into()]])]) else {
            return;
        };
        assert!(text.contains("w0 "), "{text:?}");
        assert!(text.contains("w2999"), "the end of the cell is lost");
    }
}
