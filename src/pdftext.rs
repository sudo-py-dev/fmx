//! Text for PDF pages: the built-in fonts, line breaking, and the order and
//! shape of the letters. Hebrew and Arabic run from right to left, and Arabic
//! letters join, so a line is a list of placed glyphs rather than of letters.

use std::ops::Range;

use harfrust::{Direction, FontRef, Script, ShapeOptions, ShapePlan, ShaperData, UnicodeBuffer};
use unicode_bidi::{BidiInfo, Level};

use crate::pdfgen::PdfError;

/// The fonts in order of preference, with the script each one shapes.
const FACES: [(&str, &[u8], Script); 4] = [
    (
        "Ubuntu-Light",
        epaint_default_fonts::UBUNTU_LIGHT,
        harfrust::script::COMMON,
    ),
    (
        "NotoSansHebrew",
        crate::icons::HEBREW_FONT,
        harfrust::script::HEBREW,
    ),
    (
        "NotoSansArabic",
        crate::icons::ARABIC_FONT,
        harfrust::script::ARABIC,
    ),
    // Arrows and other signs.
    (
        "Hack-Regular",
        epaint_default_fonts::HACK_REGULAR,
        harfrust::script::COMMON,
    ),
];

/// No letter before this one is written from right to left.
const FIRST_RTL: char = '\u{590}';

pub struct Face {
    pub name: &'static str,
    pub data: &'static [u8],
    pub metrics: ttf_parser::Face<'static>,
    pub units: f32,
    font: FontRef<'static>,
    shaper: ShaperData,
    /// Prepared once: making it takes far longer than shaping a word.
    plan: ShapePlan,
    script: Script,
}

impl Face {
    fn load((name, data, script): (&'static str, &'static [u8], Script)) -> Result<Self, PdfError> {
        let metrics = ttf_parser::Face::parse(data, 0).map_err(|_| PdfError::Font)?;
        let font = FontRef::new(data).map_err(|_| PdfError::Font)?;
        let shaper = ShaperData::new(&font);
        let plan = ShapePlan::new(
            &shaper.shaper(&font).build(),
            Direction::RightToLeft,
            Some(script),
            None,
            &[],
        );
        Ok(Self {
            name,
            data,
            units: f32::from(metrics.units_per_em()),
            metrics,
            font,
            shaper,
            plan,
            script,
        })
    }

    /// Advance width in 1/1000 em.
    pub fn advance(&self, glyph: u16) -> f32 {
        let advance = self
            .metrics
            .glyph_hor_advance(ttf_parser::GlyphId(glyph))
            .unwrap_or(0);
        f32::from(advance) * 1000.0 / self.units
    }

    /// Joins and orders right-to-left text; the glyphs come from left to right.
    fn shape(&self, text: &str, offset: usize) -> Vec<Glyph> {
        let mut buffer = UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.set_direction(Direction::RightToLeft);
        buffer.set_script(self.script);
        let shaper = self.shaper.shaper(&self.font).build();
        let shaped = shaper.shape(buffer, ShapeOptions::new().plan(Some(&self.plan)));
        let scale = 1000.0 / self.units;
        let infos = shaped.glyph_infos();
        // From left to right the clusters go down: each one ends where the
        // cluster before it began.
        let mut end = text.len();
        let mut start = infos.first().map_or(0, |i| i.cluster as usize);
        let mut glyphs: Vec<Glyph> = infos
            .iter()
            .zip(shaped.glyph_positions())
            .map(|(info, place)| {
                let cluster = info.cluster as usize;
                if cluster != start {
                    (end, start) = (start, cluster);
                }
                Glyph {
                    id: u16::try_from(info.glyph_id).unwrap_or(0),
                    advance: place.x_advance as f32 * scale,
                    x: place.x_offset as f32 * scale,
                    y: place.y_offset as f32 * scale,
                    source: offset + start..offset + end.max(start),
                }
            })
            .collect();
        for cluster in glyphs.chunk_by_mut(|a, b| a.source == b.source) {
            name_cluster(cluster);
        }
        glyphs
    }
}

/// Leaves the text of a letter with its widest glyph: the dots and marks around
/// it have none, or readers put spaces between them.
fn name_cluster(cluster: &mut [Glyph]) {
    let widest =
        (0..cluster.len()).max_by(|a, b| cluster[*a].advance.total_cmp(&cluster[*b].advance));
    for (n, glyph) in cluster.iter_mut().enumerate() {
        if Some(n) != widest {
            glyph.source.end = glyph.source.start;
        }
    }
}

/// A placed glyph, in 1/1000 em.
#[derive(Clone, Debug)]
pub struct Glyph {
    pub id: u16,
    pub advance: f32,
    pub x: f32,
    pub y: f32,
    /// The bytes of the line this glyph stands for; none for dots and marks.
    pub source: Range<usize>,
}

/// Glyphs of one font and style, from left to right.
#[derive(Clone, Debug)]
pub struct Run {
    pub face: usize,
    pub bold: bool,
    pub italic: bool,
    pub glyphs: Vec<Glyph>,
}

/// A word with its style.
pub type Word = (String, bool, bool);
pub type Line = Vec<Word>;

/// The words of `line` as one text.
pub fn line_text(line: &[Word]) -> String {
    let words: Vec<&str> = line.iter().map(|(word, _, _)| word.as_str()).collect();
    words.join(" ")
}

/// Which way `text` runs, by its first letter that says so.
pub fn direction(text: &str) -> Option<bool> {
    match unicode_bidi::get_base_direction(text) {
        unicode_bidi::Direction::Ltr => Some(false),
        unicode_bidi::Direction::Rtl => Some(true),
        unicode_bidi::Direction::Mixed => None,
    }
}

/// Characters that steer the text and are never drawn themselves.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2069}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}')
}

pub struct Fonts {
    pub faces: Vec<Face>,
}

impl Fonts {
    pub fn load() -> Result<Self, PdfError> {
        let faces = FACES
            .into_iter()
            .map(Face::load)
            .collect::<Result<_, _>>()?;
        Ok(Self { faces })
    }

    /// The font and glyph for a character, or a `?` when no font has it.
    fn glyph(&self, c: char) -> (usize, u16) {
        let find = |c| {
            self.faces
                .iter()
                .enumerate()
                .find_map(|(n, face)| Some((n, face.metrics.glyph_index(c)?.0)))
        };
        find(c).or_else(|| find('?')).unwrap_or((0, 0))
    }

    /// Width of one character on its own, in points.
    pub fn char_width(&self, c: char, size: f32) -> f32 {
        if is_invisible(c) {
            return 0.0;
        }
        let (face, glyph) = self.glyph(c);
        self.faces[face].advance(glyph) * size / 1000.0
    }

    pub fn width(&self, text: &str, size: f32) -> f32 {
        if text.chars().all(|c| c < FIRST_RTL) {
            return text.chars().map(|c| self.char_width(c, size)).sum();
        }
        let runs = self.place(&[(text.to_owned(), false, false)], false);
        runs_width(&runs, size)
    }

    /// Orders and shapes a line in a paragraph that runs from right to left or not.
    pub fn place(&self, line: &[Word], rtl: bool) -> Vec<Run> {
        let text = line_text(line);
        let mut styles = Vec::with_capacity(line.len());
        let mut end = 0;
        for (word, bold, italic) in line {
            end += word.len() + 1;
            styles.push((end, *bold, *italic));
        }
        let mut runs = Vec::new();
        if !rtl && text.chars().all(|c| c < FIRST_RTL) {
            self.place_level(&text, 0..text.len(), &styles, false, &mut runs);
            return runs;
        }
        let base = if rtl { Level::rtl() } else { Level::ltr() };
        let bidi = BidiInfo::new(&text, Some(base));
        for paragraph in &bidi.paragraphs {
            let (levels, visual) = bidi.visual_runs(paragraph, paragraph.range.clone());
            for range in visual {
                let rtl = levels[range.start].is_rtl();
                self.place_level(&text, range, &styles, rtl, &mut runs);
            }
        }
        runs
    }

    /// Places text that runs one way, split where the font or the style changes.
    fn place_level(
        &self,
        text: &str,
        range: Range<usize>,
        styles: &[(usize, bool, bool)],
        rtl: bool,
        runs: &mut Vec<Run>,
    ) {
        let mut parts: Vec<(Range<usize>, usize, bool, bool)> = Vec::new();
        let mut word = styles.partition_point(|(end, _, _)| *end <= range.start);
        for (at, c) in text[range.clone()].char_indices() {
            let at = range.start + at;
            while word + 1 < styles.len() && at >= styles[word].0 {
                word += 1;
            }
            let (_, bold, italic) = styles[word];
            let next = at + c.len_utf8();
            let last = parts.last_mut();
            // Marks that join or steer letters stay with the letter before them.
            let face = match &last {
                Some(part) if is_invisible(c) => part.1,
                _ => self.glyph(c).0,
            };
            match last {
                Some(part) if (part.1, part.2, part.3) == (face, bold, italic) => part.0.end = next,
                _ => parts.push((at..next, face, bold, italic)),
            }
        }
        if rtl {
            parts.reverse();
        }
        runs.extend(parts.into_iter().map(|(range, face, bold, italic)| {
            let glyphs = if rtl {
                self.faces[face].shape(&text[range.clone()], range.start)
            } else {
                self.plain_glyphs(&text[range.clone()], range.start)
            };
            Run {
                face,
                bold,
                italic,
                glyphs,
            }
        }));
    }

    /// Letters that stand side by side as they are.
    fn plain_glyphs(&self, text: &str, offset: usize) -> Vec<Glyph> {
        text.char_indices()
            .filter(|(_, c)| !is_invisible(*c))
            .map(|(at, c)| {
                let (face, id) = self.glyph(c);
                Glyph {
                    id,
                    advance: self.faces[face].advance(id),
                    x: 0.0,
                    y: 0.0,
                    source: offset + at..offset + at + c.len_utf8(),
                }
            })
            .collect()
    }
}

/// How wide placed text is, in points.
pub fn runs_width(runs: &[Run], size: f32) -> f32 {
    let glyphs = runs.iter().flat_map(|run| &run.glyphs);
    glyphs.map(|glyph| glyph.advance).sum::<f32>() * size / 1000.0
}
