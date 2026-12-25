//! Writes laid out pages as a PDF file. The fonts are embedded and every glyph
//! knows the letters it stands for, so text can be searched and copied.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;

use flate2::Compression;
use flate2::write::ZlibEncoder;

use crate::pdfgen::{PAGE_H, PAGE_W, PdfError};
use crate::pdftext::{Face, Fonts, Run};

/// Moves smaller than this, in 1/1000 em, are not worth writing.
const MIN_MOVE: f32 = 0.5;

/// The glyphs of one font in order of first use; the place is the code in the PDF.
#[derive(Default)]
struct Codes {
    list: Vec<(u16, String)>,
    /// For each glyph, where in `list` it is.
    known: HashMap<u16, Vec<u16>>,
}

impl Codes {
    /// The code of a glyph. The same shape can stand for several letters (the
    /// Arabic ones share theirs, with separate dots), so each has its own code.
    fn code(&mut self, id: u16, text: &str) -> u16 {
        let known = self.known.entry(id).or_default();
        let same = known.iter().find(|n| self.list[usize::from(**n)].1 == text);
        // Code 0 means "missing" to some readers, so counting starts at 1.
        if let Some(n) = same {
            return n + 1;
        }
        let n = self.list.len();
        let Some(n) = u16::try_from(n).ok().filter(|n| *n < u16::MAX) else {
            return 0;
        };
        self.list.push((id, text.to_owned()));
        known.push(n);
        n + 1
    }
}

/// Every glyph the pages use, by font.
pub struct Glyphs(Vec<Codes>);

impl Glyphs {
    pub fn new(fonts: &Fonts) -> Self {
        Self(fonts.faces.iter().map(|_| Codes::default()).collect())
    }

    /// The operators that draw `run`, a part of the line `text`.
    pub fn show(&mut self, fonts: &Fonts, run: &Run, text: &str, size: f32) -> String {
        let face = &fonts.faces[run.face];
        let codes = &mut self.0[run.face];
        let mut out = String::from("[");
        // How far the pen is behind the place of the next glyph.
        let mut behind = 0.0;
        let mut rise = 0.0;
        for glyph in &run.glyphs {
            behind += glyph.x;
            if (glyph.y - rise).abs() > MIN_MOVE {
                rise = glyph.y;
                let _ = write!(out, "] TJ {:.2} Ts [", rise * size / 1000.0);
            }
            if behind.abs() > MIN_MOVE {
                let _ = write!(out, "{:.0} ", -behind);
                behind = 0.0;
            }
            let letters = &text[glyph.source.clone()];
            let _ = write!(out, "<{:04X}>", codes.code(glyph.id, letters));
            behind += glyph.advance - face.advance(glyph.id) - glyph.x;
        }
        out.push_str("] TJ");
        if rise != 0.0 {
            out.push_str(" 0 Ts");
        }
        out
    }
}

fn zlib(data: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(data)?;
    enc.finish()
}

/// Counts bytes so xref offsets are exact.
struct Out<W: Write> {
    inner: W,
    pos: usize,
    offsets: Vec<usize>,
}

impl<W: Write> Out<W> {
    fn raw(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.inner.write_all(bytes)?;
        self.pos += bytes.len();
        Ok(())
    }

    /// Writes the next object, numbered from 1.
    fn object(&mut self, body: &str) -> std::io::Result<()> {
        self.offsets.push(self.pos);
        let n = self.offsets.len();
        self.raw(format!("{n} 0 obj\n{body}\nendobj\n").as_bytes())
    }

    /// Writes the next object as a compressed stream.
    fn stream(&mut self, dict: &str, data: &[u8]) -> std::io::Result<()> {
        let data = zlib(data)?;
        self.offsets.push(self.pos);
        let n = self.offsets.len();
        let length = data.len();
        self.raw(
            format!("{n} 0 obj\n<< {dict} /Filter /FlateDecode /Length {length} >>\nstream\n")
                .as_bytes(),
        )?;
        self.raw(&data)?;
        self.raw(b"\nendstream\nendobj\n")
    }

    /// Writes one font as [`FONT_OBJECTS`] objects.
    fn font(&mut self, face: &Face, codes: &Codes) -> std::io::Result<()> {
        let first = self.offsets.len() + 1;
        let name = face.name;
        let widths: Vec<String> = codes
            .list
            .iter()
            .map(|(id, _)| format!("{:.0}", face.advance(*id)))
            .collect();
        self.object(&format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H \
             /DescendantFonts [{} 0 R] /ToUnicode {} 0 R >>",
            first + 1,
            first + 4
        ))?;
        self.object(&format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} \
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
             /FontDescriptor {} 0 R /DW 500 /W [1 [{}]] /CIDToGIDMap {} 0 R >>",
            first + 2,
            widths.join(" "),
            first + 5
        ))?;
        let scale = 1000.0 / face.units;
        let bbox = face.metrics.global_bounding_box();
        self.object(&format!(
            "<< /Type /FontDescriptor /FontName /{name} /Flags 32 \
             /FontBBox [{:.0} {:.0} {:.0} {:.0}] /ItalicAngle 0 /Ascent {:.0} /Descent {:.0} \
             /CapHeight {:.0} /StemV 80 /FontFile2 {} 0 R >>",
            f32::from(bbox.x_min) * scale,
            f32::from(bbox.y_min) * scale,
            f32::from(bbox.x_max) * scale,
            f32::from(bbox.y_max) * scale,
            f32::from(face.metrics.ascender()) * scale,
            f32::from(face.metrics.descender()) * scale,
            f32::from(face.metrics.capital_height().unwrap_or(700)) * scale,
            first + 3
        ))?;
        self.stream(&format!("/Length1 {}", face.data.len()), face.data)?;
        self.stream("", to_unicode_cmap(codes).as_bytes())?;
        let mut glyph_of_code = vec![0, 0];
        glyph_of_code.extend(codes.list.iter().flat_map(|(id, _)| id.to_be_bytes()));
        self.stream("", &glyph_of_code)
    }

    /// Writes the table of objects that ends the file.
    fn end(&mut self) -> std::io::Result<()> {
        let xref_at = self.pos;
        let size = self.offsets.len() + 1;
        let mut xref = format!("xref\n0 {size}\n0000000000 65535 f \n");
        for offset in &self.offsets {
            let _ = writeln!(xref, "{offset:010} 00000 n ");
        }
        let _ = write!(
            xref,
            "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n"
        );
        self.raw(xref.as_bytes())?;
        self.inner.flush()
    }
}

/// How many objects [`Out::font`] writes.
const FONT_OBJECTS: usize = 6;

fn to_unicode_cmap(codes: &Codes) -> String {
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    let entries: Vec<_> = codes.list.iter().enumerate().collect();
    for chunk in entries.chunks(100) {
        let _ = writeln!(cmap, "{} beginbfchar", chunk.len());
        for (n, (_, text)) in chunk {
            let units: String = text.encode_utf16().map(|u| format!("{u:04X}")).collect();
            let _ = writeln!(cmap, "<{:04X}> <{units}>", n + 1);
        }
        cmap.push_str("endbfchar\n");
    }
    cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    cmap
}

/// Writes `pages` to `output` atomically.
pub fn write_pdf(
    fonts: &Fonts,
    pages: &[String],
    glyphs: &Glyphs,
    output: &Path,
) -> Result<(), PdfError> {
    let dir = output.parent().unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    let mut out = Out {
        inner: std::io::BufWriter::new(tmp.as_file_mut()),
        pos: 0,
        offsets: Vec::new(),
    };
    out.raw(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n")?;
    let used: Vec<_> = (1..)
        .zip(fonts.faces.iter().zip(&glyphs.0))
        .filter(|(_, (_, codes))| !codes.list.is_empty())
        .collect();
    // Objects: 1 catalog, 2 page tree, the fonts, then each page and its content.
    let first_font = 3;
    let first_page = first_font + used.len() * FONT_OBJECTS;
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", first_page + 2 * i))
        .collect();
    out.object("<< /Type /Catalog /Pages 2 0 R >>")?;
    out.object(&format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        pages.len()
    ))?;
    let mut names = String::new();
    for (i, (n, (face, codes))) in used.iter().enumerate() {
        let _ = write!(names, "/F{n} {} 0 R ", first_font + i * FONT_OBJECTS);
        out.font(face, codes)?;
    }
    for (i, content) in pages.iter().enumerate() {
        out.object(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {PAGE_W} {PAGE_H}] \
             /Resources << /Font << {names}>> >> /Contents {} 0 R >>",
            first_page + 2 * i + 1
        ))?;
        out.stream("", format!("0 g 0 G\n{content}").as_bytes())?;
    }
    out.end()?;
    drop(out);
    tmp.persist(output).map_err(|e| PdfError::Io(e.error))?;
    Ok(())
}
