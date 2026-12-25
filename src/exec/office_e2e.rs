use super::*;
use crate::options::Options;
use std::io::Write as _;

fn zip_with(path: &Path, files: &[(&str, &str)]) {
    let file = std::fs::File::create(path).expect("create");
    let mut zip = zip::ZipWriter::new(file);
    for (name, body) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .expect("entry");
        zip.write_all(body.as_bytes()).expect("write");
    }
    zip.finish().expect("finish");
}

fn fixtures(dir: &Path) -> Vec<(PathBuf, &'static str)> {
    let docx = dir.join("report.docx");
    crate::office::write_docx(
        &[vec!["Docx heading text".into(), "Second paragraph".into()]],
        &docx,
    )
    .expect("docx");
    let xlsx = dir.join("sheet.xlsx");
    let mut wb = rust_xlsxwriter::Workbook::new();
    let ws = wb.add_worksheet();
    ws.write_string(0, 0, "Fruit").expect("cell");
    ws.write_string(1, 0, "Mango").expect("cell");
    ws.write_number(1, 1, 42.0).expect("cell");
    wb.save(&xlsx).expect("xlsx");
    let pptx = dir.join("deck.pptx");
    zip_with(
        &pptx,
        &[(
            "ppt/slides/slide1.xml",
            r#"<p:sld xmlns:p="p" xmlns:a="a"><a:p><a:r><a:t>Slide title</a:t></a:r></a:p><a:p><a:r><a:t>Bullet one</a:t></a:r></a:p></p:sld>"#,
        )],
    );
    let odt = dir.join("letter.odt");
    zip_with(
        &odt,
        &[(
            "content.xml",
            r#"<office:document-content xmlns:office="o" xmlns:text="t"><office:body><office:text><text:h text:outline-level="1">Odt heading</text:h><text:p>Dear reader</text:p></office:text></office:body></office:document-content>"#,
        )],
    );
    let csv = dir.join("data.csv");
    std::fs::write(&csv, "name,qty\nwidget,7\n").expect("csv");
    let html = dir.join("page.html");
    std::fs::write(&html, "<h1>Html heading</h1><p>Body &amp; soul</p>").expect("html");
    let md = dir.join("notes.md");
    std::fs::write(&md, "# Notes\n\n- remember milk\n").expect("md");
    vec![
        (docx, "Docx heading text"),
        (xlsx, "Mango"),
        (pptx, "Slide title"),
        (odt, "Odt heading"),
        (csv, "widget"),
        (html, "Body & soul"),
        (md, "remember milk"),
    ]
}

#[test]
fn office_documents_convert_without_helpers() {
    let dir = tempfile::tempdir().expect("tempdir");
    let empty = Toolbox::default();
    let pdftotext = Toolbox::detect(None)
        .get(External::Pdftotext)
        .map(Path::to_path_buf);
    for (input, needle) in fixtures(dir.path()) {
        let output = input.with_extension("pdf");
        let spec = JobSpec {
            tool: Tool::OfficeToPdf,
            inputs: vec![input.clone()],
            url: None,
            output: output.clone(),
            options: Options::default(),
        };
        execute(&spec, &empty, &AtomicBool::new(false), |_| {})
            .unwrap_or_else(|e| panic!("{}: {e}", input.display()));
        let bytes = std::fs::read(&output).expect("pdf");
        assert!(bytes.starts_with(b"%PDF-"), "{}", input.display());
        if let Some(tool) = &pdftotext {
            let out = std::process::Command::new(tool)
                .arg(&output)
                .arg("-")
                .output()
                .expect("pdftotext");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(
                text.contains(needle),
                "{}: {needle:?} not in {text:?}",
                input.display()
            );
        }
    }
}

#[test]
fn legacy_doc_without_libreoffice_explains_itself() {
    let dir = tempfile::tempdir().expect("tempdir");
    let input = dir.path().join("old.doc");
    std::fs::write(&input, b"\xd0\xcf\x11\xe0").expect("doc");
    let spec = JobSpec {
        tool: Tool::OfficeToPdf,
        inputs: vec![input],
        url: None,
        output: dir.path().join("old.pdf"),
        options: Options::default(),
    };
    let err = execute(&spec, &Toolbox::default(), &AtomicBool::new(false), |_| {})
        .expect_err("needs LibreOffice");
    assert!(err.to_string().contains("LibreOffice"), "{err}");
}

#[test]
fn pdf_to_word_round_trip() {
    let Some(_) = Toolbox::detect(None).get(External::Pdftotext) else {
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let pdf = dir.path().join("in.pdf");
    crate::pdfgen::render(
        &[crate::pdfgen::Block::Paragraph(vec![
            crate::pdfgen::Span::plain("Round trip words"),
        ])],
        &pdf,
    )
    .expect("pdf");
    let docx = dir.path().join("out.docx");
    let spec = JobSpec {
        tool: Tool::PdfToWord,
        inputs: vec![pdf],
        url: None,
        output: docx.clone(),
        options: Options::default(),
    };
    execute(
        &spec,
        &Toolbox::detect(None),
        &AtomicBool::new(false),
        |_| {},
    )
    .expect("pdf to word");
    let text = format!(
        "{:?}",
        crate::office::read_document(&docx).expect("read docx")
    );
    assert!(text.contains("Round trip words"), "{text}");
}
