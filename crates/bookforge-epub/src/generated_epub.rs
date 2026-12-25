//! Synthetic EPUB 3 writer used when the source book is `FB2`, `TXT`/`MD`,
//! `DOCX`, or an EPUB-free IR (`N8-07`/`N8-08`).

use crate::formats_common::{
    MarkerPiece, block_marked_text, translation_map, walk_markers, xml_escape_attr, xml_escape_text,
};
use crate::util::{commit_staged_output, create_sibling_work_file, deterministic_zip_time};
use crate::writer::{RebuildCoverageReport, RebuildOptions};
use bookforge_core::ir::{Block, BlockKind, Book};
use bookforge_core::{BookforgeError, Result};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

fn inline_html(text: &str, block: &Block) -> String {
    let mut out = String::new();
    let mut stack: Vec<Option<&'static str>> = Vec::new();
    walk_markers(text, &block.inline_marks, |piece| match piece {
        MarkerPiece::Text(fragment) => out.push_str(&xml_escape_text(fragment)),
        MarkerPiece::Open { kind, .. } => {
            let base = kind.split(':').next().unwrap_or(kind);
            let tag = match base {
                "emphasis" | "em" | "i" => Some("em"),
                "strong" | "b" => Some("strong"),
                "strikethrough" | "strike" | "s" => Some("s"),
                "u" | "underline" => Some("u"),
                "sub" => Some("sub"),
                "sup" => Some("sup"),
                "code" => Some("code"),
                "a" => Some("a"),
                _ => Some("span"),
            };
            if kind.starts_with("a:") {
                let href = kind.trim_start_matches("a:");
                out.push_str(&format!("<a href=\"{}\">", xml_escape_attr(href)));
            } else if let Some(tag) = tag {
                out.push_str(&format!("<{tag}>"));
            }
            stack.push(tag);
        }
        MarkerPiece::Close => {
            if let Some(Some(tag)) = stack.pop() {
                out.push_str(&format!("</{tag}>"));
            }
        }
        MarkerPiece::Empty { kind, .. } => {
            if kind.starts_with("image:") {
                out.push_str("<span class=\"image\"/>");
            } else {
                out.push_str("<span/>");
            }
        }
    });
    out
}

fn block_xhtml(block: &Block, translation: Option<&str>) -> String {
    let original = block_marked_text(block);
    let text = translation.unwrap_or(&original);
    let inner = inline_html(text, block);
    match block.kind {
        BlockKind::Heading(level) => {
            let level = usize::from(level).clamp(1, 6);
            format!("<h{level}>{inner}</h{level}>")
        }
        BlockKind::Code => format!("<pre>{inner}</pre>"),
        BlockKind::Quote => format!("<blockquote><p>{inner}</p></blockquote>"),
        BlockKind::PageFurniture => String::new(),
        _ => format!("<p>{inner}</p>"),
    }
}

fn chapter_xhtml(title: &str, language: &str, blocks: &[String]) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xml:lang=\"{}\" lang=\"{}\">\n<head><meta charset=\"utf-8\"/><title>{}</title></head>\n<body>\n{}\n</body>\n</html>\n",
        xml_escape_attr(language),
        xml_escape_attr(language),
        xml_escape_text(title),
        blocks.join("\n")
    )
}

fn content_opf(book: &Book, language: &str, creator: Option<&str>, chapter_count: usize) -> String {
    let title = book.metadata.title.as_deref().unwrap_or("Translated book");
    let creators: Vec<String> = if let Some(creator) = creator {
        vec![creator.to_string()]
    } else {
        book.metadata.creators.clone()
    };
    let mut metadata = format!(
        "    <dc:identifier id=\"uid\">bookforge-format-book</dc:identifier>\n    <dc:title>{}</dc:title>\n    <dc:language>{}</dc:language>\n    <meta property=\"dcterms:modified\">2026-01-01T00:00:00Z</meta>\n",
        xml_escape_text(title),
        xml_escape_text(language)
    );
    for creator in &creators {
        metadata.push_str(&format!(
            "    <dc:creator>{}</dc:creator>\n",
            xml_escape_text(creator)
        ));
    }
    let mut manifest = String::new();
    for index in 0..chapter_count {
        manifest.push_str(&format!(
            "    <item id=\"chapter_{index:03}\" href=\"text/chapter_{index:03}.xhtml\" media-type=\"application/xhtml+xml\"/>\n"
        ));
    }
    manifest.push_str("    <item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n");
    let mut spine = String::new();
    for index in 0..chapter_count {
        spine.push_str(&format!("    <itemref idref=\"chapter_{index:03}\"/>\n"));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"uid\">\n  <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n{metadata}  </metadata>\n  <manifest>\n{manifest}  </manifest>\n  <spine>\n{spine}  </spine>\n</package>\n"
    )
}

fn nav_xhtml(title: &str, language: &str, chapter_titles: &[String]) -> String {
    let mut items = String::new();
    for (index, chapter_title) in chapter_titles.iter().enumerate() {
        items.push_str(&format!(
            "      <li><a href=\"text/chapter_{index:03}.xhtml\">{}</a></li>\n",
            xml_escape_text(chapter_title)
        ));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" xml:lang=\"{}\" lang=\"{}\">\n<head><meta charset=\"utf-8\"/><title>{}</title></head>\n<body>\n  <nav epub:type=\"toc\" id=\"toc\">\n    <h1>{}</h1>\n    <ol>\n{items}    </ol>\n  </nav>\n</body>\n</html>\n",
        xml_escape_attr(language),
        xml_escape_attr(language),
        xml_escape_text(title),
        xml_escape_text(title)
    )
}

fn write_zip<W: Write + std::io::Seek>(
    writer: W,
    book: &Book,
    translations: &[bookforge_core::segment::BlockTranslation],
    options: &RebuildOptions,
) -> std::result::Result<RebuildCoverageReport, String> {
    let by_block = translation_map(translations);
    let blocks_by_id: HashMap<&str, &Block> = book
        .blocks
        .iter()
        .map(|block| (block.id.0.as_str(), block))
        .collect();
    let language = options
        .target_language
        .as_deref()
        .or(book.metadata.language.as_deref())
        .unwrap_or("ru");
    let mut sections: Vec<&bookforge_core::ir::Section> = book.sections.iter().collect();
    sections.sort_by_key(|section| section.spine_index);
    if sections.is_empty() {
        return Err("book IR has no sections".to_string());
    }
    let mut chapters: Vec<(String, String)> = Vec::new();
    for section in &sections {
        let mut rendered = Vec::new();
        for block_id in &section.block_ids {
            let Some(block) = blocks_by_id.get(block_id.0.as_str()) else {
                continue;
            };
            let translation = by_block.get(block.id.0.as_str()).copied();
            let xhtml = block_xhtml(block, translation);
            if !xhtml.is_empty() {
                rendered.push(xhtml);
            }
        }
        let title = section
            .title
            .clone()
            .unwrap_or_else(|| format!("Section {}", section.spine_index + 1));
        chapters.push((title.clone(), chapter_xhtml(&title, language, &rendered)));
    }
    let chapter_titles: Vec<String> = chapters.iter().map(|(title, _)| title.clone()).collect();
    let opf = content_opf(book, language, options.creator.as_deref(), chapters.len());
    let nav = nav_xhtml(
        book.metadata.title.as_deref().unwrap_or("Contents"),
        language,
        &chapter_titles,
    );

    let stored = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .last_modified_time(deterministic_zip_time());
    let deflated = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(deterministic_zip_time());
    let mut zip = ZipWriter::new(writer);
    zip.start_file("mimetype", stored)
        .map_err(|err| err.to_string())?;
    zip.write_all(b"application/epub+zip")
        .map_err(|err| err.to_string())?;
    zip.start_file("META-INF/container.xml", deflated)
        .map_err(|err| err.to_string())?;
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#,
    )
    .map_err(|err| err.to_string())?;
    zip.start_file("content.opf", deflated)
        .map_err(|err| err.to_string())?;
    zip.write_all(opf.as_bytes())
        .map_err(|err| err.to_string())?;
    zip.start_file("nav.xhtml", deflated)
        .map_err(|err| err.to_string())?;
    zip.write_all(nav.as_bytes())
        .map_err(|err| err.to_string())?;
    for (index, (_, chapter)) in chapters.iter().enumerate() {
        zip.start_file(format!("text/chapter_{index:03}.xhtml"), deflated)
            .map_err(|err| err.to_string())?;
        zip.write_all(chapter.as_bytes())
            .map_err(|err| err.to_string())?;
    }
    zip.finish().map_err(|err| err.to_string())?;

    let known: std::collections::HashSet<&str> = book
        .blocks
        .iter()
        .map(|block| block.id.0.as_str())
        .collect();
    let applied_blocks = translations
        .iter()
        .filter(|item| known.contains(item.block_id.0.as_str()))
        .count();
    Ok(RebuildCoverageReport {
        total_blocks: book.blocks.len(),
        applied_blocks,
        skipped_blocks: 0,
        excluded_blocks: 0,
        untranslated_blocks: book.blocks.len().saturating_sub(applied_blocks),
        sections: Vec::new(),
        skipped_details: Vec::new(),
    })
}

pub fn write_generated_epub(
    book: &Book,
    translations: &[bookforge_core::segment::BlockTranslation],
    output: &Path,
    options: &RebuildOptions,
) -> Result<RebuildCoverageReport> {
    let (staged, file) = create_sibling_work_file(output, "epub")?;
    let report = match write_zip(file, book, translations, options) {
        Ok(report) => report,
        Err(err) => {
            let _ = fs::remove_file(&staged);
            return Err(BookforgeError::InvalidInput(format!(
                "writing generated EPUB {}: {err}",
                output.display()
            )));
        }
    };
    if let Err(err) = commit_staged_output(&staged, output) {
        let _ = fs::remove_file(&staged);
        return Err(err);
    }
    Ok(report)
}

pub fn generated_epub_bytes(
    book: &Book,
    translations: &[bookforge_core::segment::BlockTranslation],
    options: &RebuildOptions,
) -> Result<Vec<u8>> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    write_zip(&mut cursor, book, translations, options).map_err(BookforgeError::InvalidInput)?;
    Ok(cursor.into_inner())
}

pub fn write_generated_epub_at(
    book: &Book,
    translations: &[bookforge_core::segment::BlockTranslation],
    output: &Path,
    options: &RebuildOptions,
) -> Result<()> {
    write_generated_epub(book, translations, output, options).map(|_| ())
}
