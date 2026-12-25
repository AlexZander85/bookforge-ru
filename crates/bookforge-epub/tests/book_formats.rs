use bookforge_core::ir::{BlockKind, BookFormat};
use bookforge_core::segment::BlockTranslation;
use bookforge_epub::{
    Fb2WriteOptions, RebuildOptions, ebook_format_for_path, parse_fb2_bytes, parse_text_bytes,
    read_book, read_docx, read_fb2, read_fb2_zip, read_markdown, read_txt, write_book_translations,
    write_docx, write_fb2, write_fb2_zip, write_plain_text,
};
use quick_xml::Reader;
use quick_xml::events::Event;
use std::fs;
use std::io::Write;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const FB2_FIXTURE: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0" xmlns:l="http://www.w3.org/1999/xlink">
<description><title-info>
<genre>sf</genre>
<author><first-name>Ivan</first-name><last-name>Petrov</last-name></author>
<book-title>Test FB2</book-title><lang>en</lang>
<annotation><p>Annotation text.</p></annotation>
</title-info></description>
<body>
<section id="ch1">
<title><p>Chapter One</p></title>
<p>Hello <emphasis>world</emphasis> and <strong>bold</strong> text.</p>
<p>Footnote link <a l:href="#n1" type="note">1</a> here.</p>
<p>See <image l:href="#cover.jpg"/> here.</p>
</section>
</body>
<body name="notes">
<section id="n1"><title><p>1</p></title><p>Footnote text.</p></section>
</body>
<binary id="cover.jpg" content-type="image/jpeg">QUJDRA==</binary>
</FictionBook>"##;

const DOCX_DOCUMENT: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Heading One</w:t></w:r></w:p>
<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Bold</w:t></w:r><w:r><w:t xml:space="preserve"> plain </w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>Italic</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Cell A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Cell B</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
<w:sectPr/>
</w:body></w:document>"#;

const DOCX_STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
</w:styles>"#;

fn tmp_path(name: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join(name);
    (dir, path)
}

fn assert_xml_valid(xml: &str, label: &str) {
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event() {
            Ok(Event::Eof) => return,
            Ok(_) => {}
            Err(err) => panic!("{label} is invalid XML: {err}"),
        }
    }
}

fn build_docx_bytes() -> Vec<u8> {
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut out);
        for (name, content) in [
            (
                "[Content_Types].xml",
                r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/></Types>"#,
            ),
            (
                "_rels/.rels",
                r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
            ),
            (
                "docProps/core.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>DOCX Fixture</dc:title><dc:creator>Author X</dc:creator></cp:coreProperties>"#,
            ),
            ("word/styles.xml", DOCX_STYLES),
            ("word/document.xml", DOCX_DOCUMENT),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }
    out.into_inner()
}

#[test]
fn n8_07_fb2_roundtrip_preserves_formatting_footnotes_and_binary() {
    let (_dir, path) = tmp_path("book.fb2");
    fs::write(&path, FB2_FIXTURE).unwrap();
    let book = read_fb2(&path).expect("read fb2");
    assert_eq!(book.format, BookFormat::Fb2);
    assert_eq!(book.metadata.title.as_deref(), Some("Test FB2"));
    assert_eq!(book.metadata.creators, vec!["Ivan Petrov"]);
    assert_eq!(book.metadata.language.as_deref(), Some("en"));
    assert_eq!(
        book.metadata.annotation.as_deref(),
        Some("Annotation text.")
    );
    assert_eq!(book.manifest.len(), 1, "binary image preserved");
    assert!(book.manifest[0].href.starts_with("data:image/jpeg;base64,"));
    assert!(book.sections.len() >= 2, "body + notes sections");

    let marks: Vec<String> = book
        .blocks
        .iter()
        .flat_map(|block| block.inline_marks.iter().map(|m| m.kind.clone()))
        .collect();
    assert!(marks.iter().any(|k| k == "emphasis"), "{marks:?}");
    assert!(marks.iter().any(|k| k == "strong"), "{marks:?}");
    assert!(marks.iter().any(|k| k.starts_with("a:")), "{marks:?}");
    assert!(marks.iter().any(|k| k.starts_with("image:")), "{marks:?}");
    let all_text = book
        .blocks
        .iter()
        .flat_map(|b| b.text_runs.iter().map(|r| r.text.clone()))
        .collect::<Vec<_>>()
        .join("");
    assert!(all_text.contains("Footnote text."), "{all_text}");

    let output = path.with_file_name("out.fb2");
    write_fb2(&book, &[], &output, &Fb2WriteOptions::default()).expect("write fb2");
    let xml = fs::read_to_string(&output).unwrap();
    assert_xml_valid(&xml, "FB2 output");
    for needle in [
        "Test FB2",
        "<annotation><p>Annotation text.</p></annotation>",
        "<emphasis>world</emphasis>",
        "<strong>bold</strong>",
        "<a l:href=\"#n1\">",
        "<binary id=\"cover.jpg\"",
        "<image l:href=\"#cover.jpg\"/>",
        "Footnote text.",
    ] {
        assert!(xml.contains(needle), "missing {needle} in {xml}");
    }
    let reread = read_fb2(&output).expect("reread fb2");
    assert_eq!(reread.metadata.title, book.metadata.title);
    assert_eq!(reread.metadata.creators, book.metadata.creators);
    assert_eq!(reread.sections.len(), book.sections.len());
    assert_eq!(reread.manifest.len(), 1);
    let reread_marks: Vec<String> = reread
        .blocks
        .iter()
        .flat_map(|b| b.inline_marks.iter().map(|m| m.kind.clone()))
        .collect();
    assert!(reread_marks.iter().any(|k| k == "emphasis"));
    assert!(reread_marks.iter().any(|k| k == "strong"));

    // `.fb2.zip` read + export roundtrip.
    let zip_input = path.with_file_name("book.fb2.zip");
    {
        let file = fs::File::create(&zip_input).unwrap();
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.start_file("book.fb2", opts).unwrap();
        zip.write_all(FB2_FIXTURE.as_bytes()).unwrap();
        zip.finish().unwrap();
    }
    let zipped_book = read_fb2_zip(&zip_input).expect("read fb2.zip");
    assert_eq!(zipped_book.metadata.title.as_deref(), Some("Test FB2"));
    let zip_output = path.with_file_name("roundtrip.fb2.zip");
    write_fb2_zip(&zipped_book, &[], &zip_output, &Fb2WriteOptions::default())
        .expect("write fb2.zip");
    let mut archive = ZipArchive::new(fs::File::open(&zip_output).unwrap()).unwrap();
    assert_eq!(archive.len(), 1);
    let mut entry = archive.by_index(0).unwrap();
    assert!(entry.name().unwrap().ends_with(".fb2"));
    let mut inner = String::new();
    std::io::Read::read_to_string(&mut entry, &mut inner).unwrap();
    assert_xml_valid(&inner, "FB2 in zip");
    assert!(inner.contains("<binary id=\"cover.jpg\""));
}

#[test]
fn n8_07_fb2_windows_1251_is_decoded() {
    let xml = FB2_FIXTURE
        .replace("encoding=\"UTF-8\"", "encoding=\"windows-1251\"")
        .replace("Test FB2", "Тестовая книга")
        .replace("Hello", "Привет");
    let (encoded, _, _) = encoding_rs::WINDOWS_1251.encode(&xml);
    let book = parse_fb2_bytes(&encoded).expect("windows-1251 FB2");
    assert_eq!(book.metadata.title.as_deref(), Some("Тестовая книга"));
    let text = book
        .blocks
        .iter()
        .flat_map(|b| b.text_runs.iter().map(|r| r.text.clone()))
        .collect::<Vec<_>>()
        .join("");
    assert!(text.contains("Привет"), "{text}");
}

#[test]
fn n8_08_txt_and_markdown_roundtrip_with_code_block_skipped() {
    let (_dir, path) = tmp_path("book.txt");
    let fixture = "Chapter 1\nFirst chapter paragraph.\n\nSecond paragraph.\n\nChapter 2\nSecond chapter paragraph.\n\n* * *\nAfter divider paragraph.\n";
    fs::write(&path, fixture).unwrap();
    let book = read_txt(&path).expect("read txt");
    assert_eq!(book.format, BookFormat::Txt);
    assert_eq!(book.sections.len(), 3, "two chapters + divider split");
    assert_eq!(book.blocks.len(), 6);
    let txt_out = path.with_file_name("out.txt");
    write_plain_text(&book, &[], &txt_out, false).expect("write txt");
    let written = fs::read_to_string(&txt_out).unwrap();
    assert!(written.contains("Chapter 1"));
    assert!(written.contains("Chapter 2"));
    assert!(written.contains("* * *"), "{written}");
    let reread = read_txt(&txt_out).expect("reread txt");
    assert_eq!(reread.sections.len(), 3);
    assert_eq!(reread.blocks.len(), 6);

    let (_md_dir, md_path) = tmp_path("book.md");
    let md_fixture = "# Chapter One\n\nFirst paragraph with **bold** text.\n\n```rust\nfn main() { println!(\"hi\"); }\n```\n\n## Section\n\nSecond paragraph.\n";
    fs::write(&md_path, md_fixture).unwrap();
    let md_book = read_markdown(&md_path).expect("read md");
    assert_eq!(md_book.format, BookFormat::Markdown);
    let code_block = md_book
        .blocks
        .iter()
        .find(|b| matches!(b.kind, BlockKind::Code))
        .expect("code block present");
    assert!(
        code_block
            .text_runs
            .iter()
            .any(|r| r.text.contains("fn main"))
    );
    let mut translations = vec![BlockTranslation {
        block_id: code_block.id.clone(),
        text: "НЕ ДОЛЖНО ПОПАСТЬ".to_string(),
    }];
    for block in &md_book.blocks {
        if !matches!(block.kind, BlockKind::Code) && !matches!(block.kind, BlockKind::Heading(_)) {
            translations.push(BlockTranslation {
                block_id: block.id.clone(),
                text: "Переведённый абзац.".to_string(),
            });
        }
    }
    let md_out = md_path.with_file_name("out.md");
    write_plain_text(&md_book, &translations, &md_out, true).expect("write md");
    let md_written = fs::read_to_string(&md_out).unwrap();
    assert!(md_written.contains("```"), "{md_written}");
    assert!(md_written.contains("fn main"), "{md_written}");
    assert!(!md_written.contains("НЕ ДОЛЖНО ПОПАСТЬ"), "{md_written}");
    assert!(md_written.contains("Переведённый абзац."), "{md_written}");
    let md_reread = read_markdown(&md_out).expect("reread md");
    assert!(
        md_reread
            .blocks
            .iter()
            .any(|b| matches!(b.kind, BlockKind::Code))
    );

    // parse_text_bytes parity for uploads.
    let parsed = parse_text_bytes(b"Hello.\n\nWorld.\n", "Upload".into(), false).unwrap();
    assert_eq!(parsed.blocks.len(), 2);
}

#[test]
fn n8_08_docx_roundtrip_preserves_styles_tables_and_translates_text() {
    let (_dir, path) = tmp_path("fixture.docx");
    fs::write(&path, build_docx_bytes()).unwrap();
    let book = read_docx(&path).expect("read docx");
    assert_eq!(book.format, BookFormat::Docx);
    assert_eq!(book.metadata.title.as_deref(), Some("DOCX Fixture"));
    assert_eq!(book.metadata.creators, vec!["Author X"]);
    assert!(matches!(book.blocks[0].kind, BlockKind::Heading(1)));
    assert!(
        book.blocks
            .iter()
            .any(|b| matches!(b.kind, BlockKind::TableCell))
    );
    let paragraph = &book.blocks[1];
    let para_marks: Vec<&str> = paragraph
        .inline_marks
        .iter()
        .map(|m| m.kind.as_str())
        .collect();
    assert!(para_marks.contains(&"b"), "{para_marks:?}");
    assert!(para_marks.contains(&"i"), "{para_marks:?}");

    let mut translations = Vec::new();
    for block in &book.blocks {
        let text = match block.kind {
            BlockKind::Heading(_) => "Переведённый заголовок".to_string(),
            BlockKind::TableCell => "Переведённая ячейка".to_string(),
            _ => {
                // Preserve the run markers so bold/italic runs get translated
                // into their original slots.
                let id_b = block
                    .inline_marks
                    .iter()
                    .find(|m| m.kind == "b")
                    .map(|m| m.id.clone())
                    .unwrap_or_default();
                let id_i = block
                    .inline_marks
                    .iter()
                    .find(|m| m.kind == "i")
                    .map(|m| m.id.clone())
                    .unwrap_or_default();
                format!("<{id_b}>Жирный</{id_b}> обычный <{id_i}>Курсив</{id_i}>")
            }
        };
        translations.push(BlockTranslation {
            block_id: block.id.clone(),
            text,
        });
    }
    let output = path.with_file_name("translated.docx");
    write_docx(&book, &translations, &output).expect("write docx");
    let bytes = fs::read(&output).unwrap();
    let mut archive = ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut document = String::new();
    {
        let mut entry = archive.by_name("word/document.xml").unwrap();
        std::io::Read::read_to_string(&mut entry, &mut document).unwrap();
    }
    assert_xml_valid(&document, "DOCX document.xml");
    for needle in [
        "<w:pStyle w:val=\"Heading1\"/>",
        "<w:b/>",
        "<w:i/>",
        "<w:tbl>",
        "Переведённый заголовок",
        "Жирный",
        "Курсив",
        "Переведённая ячейка",
    ] {
        assert!(document.contains(needle), "missing {needle} in {document}");
    }
    // Non-document parts survive byte-for-byte (styles/core).
    assert!(archive.by_name("word/styles.xml").is_ok());
    assert!(archive.by_name("docProps/core.xml").is_ok());

    let reread = read_docx(&output).expect("reread docx");
    assert!(matches!(reread.blocks[0].kind, BlockKind::Heading(1)));
    let all_text = reread
        .blocks
        .iter()
        .flat_map(|b| b.text_runs.iter().map(|r| r.text.clone()))
        .collect::<Vec<_>>()
        .join(" ");
    assert!(all_text.contains("Жирный"), "{all_text}");
    assert!(all_text.contains("Курсив"), "{all_text}");
    assert!(all_text.contains("Переведённая ячейка"), "{all_text}");
}

#[test]
fn n8_07_08_dispatch_and_cross_format_export_to_epub() {
    let (_dir, path) = tmp_path("book.fb2");
    fs::write(&path, FB2_FIXTURE).unwrap();
    assert_eq!(
        ebook_format_for_path(&path),
        Some(bookforge_epub::EbookFormat::Fb2)
    );
    let book = read_book(&path).expect("read_book fb2");
    let epub_out = path.with_file_name("book.epub");
    write_book_translations(&book, &[], &epub_out, &RebuildOptions::default())
        .expect("fb2 -> epub");
    let epub_book = bookforge_epub::read_epub(&epub_out).expect("generated epub readable");
    assert!(!epub_book.blocks.is_empty());

    let fb2_out = path.with_file_name("from-epub.fb2");
    write_book_translations(&epub_book, &[], &fb2_out, &RebuildOptions::default())
        .expect("epub IR -> fb2");
    let fb2_book = read_fb2(&fb2_out).expect("re-read exported fb2");
    assert!(!fb2_book.blocks.is_empty());

    // Generated TXT/MD/DOCX from the same IR are readable again.
    let out_txt = path.with_file_name("out.txt");
    write_book_translations(&book, &[], &out_txt, &RebuildOptions::default()).unwrap();
    assert!(read_book(&out_txt).is_ok());
    let md_out = path.with_file_name("out.md");
    write_book_translations(&book, &[], &md_out, &RebuildOptions::default()).unwrap();
    assert!(read_book(&md_out).is_ok());
    let docx_out = path.with_file_name("out.docx");
    write_book_translations(&book, &[], &docx_out, &RebuildOptions::default()).unwrap();
    let docx_book = read_docx(&docx_out).expect("generated docx readable");
    assert!(!docx_book.blocks.is_empty());
}
