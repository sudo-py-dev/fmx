//! Documents, books and subtitles.
use super::*;

/// A UTF-8 copy of a subtitle file in an old encoding, which ffmpeg takes for
/// UTF-8. None when the file can be used as it is.
pub(super) fn readable_subtitle(
    path: Option<&Path>,
) -> Result<Option<tempfile::NamedTempFile>, JobError> {
    const TEXT_SUBTITLES: [&str; 4] = ["srt", "ass", "ssa", "vtt"];
    let Some(path) = path else { return Ok(None) };
    let ext = office::extension(path);
    if !TEXT_SUBTITLES.contains(&ext.as_str()) {
        return Ok(None);
    }
    let text = office::read_text(path).map_err(JobError::Office)?;
    if std::fs::read(path).map_err(JobError::Io)? == text.as_bytes() {
        return Ok(None);
    }
    let copy = tempfile::Builder::new()
        .suffix(&format!(".{ext}"))
        .tempfile()
        .map_err(JobError::Io)?;
    std::fs::write(copy.path(), text).map_err(JobError::Io)?;
    Ok(Some(copy))
}

/// Renders a document to PDF natively. Old binary .doc/.ppt files need
/// LibreOffice, which is used only if it happens to be installed.
pub(super) fn office_to_pdf(
    spec: &JobSpec,
    toolbox: &Toolbox,
    cancel: &AtomicBool,
) -> Result<(), JobError> {
    let input = first_input(spec)?;
    let ext = office::extension(input);
    if !office::NATIVE_EXTENSIONS.contains(&ext.as_str())
        && toolbox.get(External::Soffice).is_some()
    {
        return office(spec, toolbox, cancel);
    }
    let blocks = office::read_document(input).map_err(JobError::Office)?;
    pdfgen::render(&blocks, &spec.output).map_err(|e| JobError::Io(e.into()))
}

/// Converts natively when FMX reads the input and writes the format (see
/// `ebook`), and with Calibre otherwise.
pub(super) fn ebook_convert(
    spec: &JobSpec,
    format: EbookFormat,
    toolbox: &Toolbox,
    cancel: &AtomicBool,
) -> Result<(), JobError> {
    let input = first_input(spec)?;
    if format.is_native() && ebook::can_read(input) {
        let book = ebook::read(input).map_err(JobError::Office)?;
        let name = input
            .file_stem()
            .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        return ebook::write(&book, format, &name, &spec.output).map_err(JobError::Io);
    }
    run_plain(
        need(toolbox, External::EbookConvert)?,
        &docs::ebook_convert(input, &spec.output),
        cancel,
    )
}

/// Extracts laid-out PDF text for Word and Excel conversion.
pub(super) fn pdf_text(
    spec: &JobSpec,
    toolbox: &Toolbox,
    cancel: &AtomicBool,
) -> Result<String, JobError> {
    let input = first_input(spec)?;
    let parent = spec.output.parent().unwrap_or(Path::new("."));
    let text_file = tempfile::Builder::new()
        .suffix(".txt")
        .tempfile_in(parent)
        .map_err(JobError::Io)?;
    run_plain(
        need(toolbox, External::Pdftotext)?,
        &docs::pdf_to_text(input, text_file.path()),
        cancel,
    )?;
    office::read_text(text_file.path()).map_err(JobError::Office)
}

/// Lays out the PDF's text with Poppler and writes it as a Word document.
pub(super) fn pdf_to_word(
    spec: &JobSpec,
    toolbox: &Toolbox,
    cancel: &AtomicBool,
) -> Result<(), JobError> {
    let text = pdf_text(spec, toolbox, cancel)?;
    office::write_docx(&office::text_pages(&text), &spec.output).map_err(JobError::Office)
}

/// Lays out the PDF's text with Poppler, then writes one sheet per page.
pub(super) fn pdf_to_excel(
    spec: &JobSpec,
    toolbox: &Toolbox,
    cancel: &AtomicBool,
) -> Result<(), JobError> {
    let text = pdf_text(spec, toolbox, cancel)?;
    let parent = spec.output.parent().unwrap_or(Path::new("."));
    let pages = sheet::parse_pages(&text);
    let staging = tempfile::Builder::new()
        .suffix(".xlsx")
        .tempfile_in(parent)
        .map_err(JobError::Io)?;
    sheet::write_xlsx(&pages, staging.path(), |n| {
        crate::i18n::trf("sheet.page", &[("n", &n)])
    })
    .map_err(|e| JobError::Io(std::io::Error::other(e.to_string())))?;
    staging
        .persist(&spec.output)
        .map_err(|e| JobError::Io(e.error))?;
    Ok(())
}

pub(super) fn office(
    spec: &JobSpec,
    toolbox: &Toolbox,
    cancel: &AtomicBool,
) -> Result<(), JobError> {
    let input = first_input(spec)?;
    let soffice = need(toolbox, External::Soffice)?;
    let parent = spec.output.parent().unwrap_or(Path::new("."));
    let staging = tempfile::tempdir_in(parent).map_err(JobError::Io)?;
    let profile = tempfile::tempdir().map_err(JobError::Io)?;
    let args = docs::office_to_pdf(input, staging.path(), profile.path());
    run_plain(soffice, &args, cancel)?;
    let ext = "pdf";
    let stem = input.file_stem().ok_or(JobError::NoOutput)?;
    // LibreOffice replaces only the last extension: "a.v2.doc" becomes "a.v2.pdf".
    let mut name = stem.to_os_string();
    name.push(".");
    name.push(ext);
    let produced = staging.path().join(name);
    if !produced.is_file() {
        return Err(JobError::NoOutput);
    }
    std::fs::rename(&produced, &spec.output).map_err(JobError::Io)
}
