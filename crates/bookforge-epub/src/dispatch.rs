//! Format dispatch for `FB2`/`FB2.ZIP`, `TXT`, Markdown, `DOCX`, and EPUB.

use crate::generated_epub::write_generated_epub;
use crate::writer::{RebuildCoverageReport, RebuildOptions};
use bookforge_core::ir::{Block, Book, BookFormat};
use bookforge_core::{BookforgeError, Result};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EbookFormat {
    Epub,
    Fb2,
    Fb2Zip,
    Txt,
    Markdown,
    Docx,
}

pub fn ebook_format_for_path(path: &Path) -> Option<EbookFormat> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if name.ends_with(".fb2.zip") {
        Some(EbookFormat::Fb2Zip)
    } else if name.ends_with(".fb2") {
        Some(EbookFormat::Fb2)
    } else if name.ends_with(".txt") {
        Some(EbookFormat::Txt)
    } else if name.ends_with(".md") || name.ends_with(".markdown") {
        Some(EbookFormat::Markdown)
    } else if name.ends_with(".docx") {
        Some(EbookFormat::Docx)
    } else if name.ends_with(".epub") {
        Some(EbookFormat::Epub)
    } else {
        None
    }
}

pub fn is_epub_output_path(path: &Path) -> bool {
    matches!(ebook_format_for_path(path), Some(EbookFormat::Epub))
}

pub fn read_book(path: &Path) -> Result<Book> {
    match ebook_format_for_path(path) {
        Some(EbookFormat::Epub) => crate::read_epub(path),
        Some(EbookFormat::Fb2) => crate::fb2::read_fb2(path),
        Some(EbookFormat::Fb2Zip) => crate::fb2::read_fb2_zip(path),
        Some(EbookFormat::Txt) => crate::txt::read_txt(path),
        Some(EbookFormat::Markdown) => crate::txt::read_markdown(path),
        Some(EbookFormat::Docx) => crate::docx::read_docx(path),
        None => Err(BookforgeError::InvalidInput(format!(
            "unsupported book extension: {} (expected .epub, .fb2, .fb2.zip, .txt, .md, or .docx)",
            path.display()
        ))),
    }
}

pub fn read_book_bytes(file_name: &str, bytes: &[u8]) -> Result<Book> {
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".fb2.zip") {
        return crate::fb2::parse_fb2_zip_bytes(bytes);
    }
    if lower.ends_with(".fb2") {
        return crate::fb2::parse_fb2_bytes(bytes);
    }
    if lower.ends_with(".txt") || lower.ends_with(".md") || lower.ends_with(".markdown") {
        let markdown = lower.ends_with(".md") || lower.ends_with(".markdown");
        let stem = Path::new(file_name)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("upload");
        let title = stem
            .trim_end_matches(".md")
            .trim_end_matches(".markdown")
            .trim_end_matches(".txt")
            .trim_end_matches(".MD")
            .trim_end_matches(".TXT")
            .replace(['_', '-'], " ");
        return crate::txt::parse_text_bytes(bytes, title.trim().to_string(), markdown);
    }
    if lower.ends_with(".docx") {
        return crate::docx::parse_docx_bytes(bytes, None);
    }
    Err(BookforgeError::InvalidInput(format!(
        "unsupported upload extension for direct IR parsing: {file_name}"
    )))
}

fn coverage_for(
    book: &Book,
    translations: &[bookforge_core::segment::BlockTranslation],
) -> RebuildCoverageReport {
    let known: HashSet<&str> = book
        .blocks
        .iter()
        .map(|block| block.id.0.as_str())
        .collect();
    let applied_blocks = translations
        .iter()
        .filter(|item| known.contains(item.block_id.0.as_str()))
        .count();
    RebuildCoverageReport {
        total_blocks: book.blocks.len(),
        applied_blocks,
        skipped_blocks: 0,
        excluded_blocks: 0,
        untranslated_blocks: book.blocks.len().saturating_sub(applied_blocks),
        sections: Vec::new(),
        skipped_details: Vec::new(),
    }
}

pub fn write_book_translations(
    book: &Book,
    translations: &[bookforge_core::segment::BlockTranslation],
    output: &Path,
    options: &RebuildOptions,
) -> Result<RebuildCoverageReport> {
    let format = ebook_format_for_path(output).ok_or_else(|| {
        BookforgeError::InvalidInput(format!(
            "unsupported output extension: {} (expected .epub, .fb2, .fb2.zip, .txt, .md, or .docx)",
            output.display()
        ))
    })?;
    match format {
        EbookFormat::Epub => {
            if book.format == BookFormat::Epub
                && book.source_path.as_deref().is_some_and(|path| {
                    path.is_file() && ebook_format_for_path(path) == Some(EbookFormat::Epub)
                })
            {
                crate::rebuild_epub_with_report(book, translations, output, options)
            } else {
                write_generated_epub(book, translations, output, options)
            }
        }
        EbookFormat::Fb2 => {
            let options = crate::fb2::Fb2WriteOptions {
                target_language: options.target_language.clone(),
                creator: options.creator.clone(),
            };
            crate::fb2::write_fb2(book, translations, output, &options)?;
            Ok(coverage_for(book, translations))
        }
        EbookFormat::Fb2Zip => {
            let options = crate::fb2::Fb2WriteOptions {
                target_language: options.target_language.clone(),
                creator: options.creator.clone(),
            };
            crate::fb2::write_fb2_zip(book, translations, output, &options)?;
            Ok(coverage_for(book, translations))
        }
        EbookFormat::Txt => {
            crate::txt::write_plain_text(book, translations, output, false)?;
            Ok(coverage_for(book, translations))
        }
        EbookFormat::Markdown => {
            crate::txt::write_plain_text(book, translations, output, true)?;
            Ok(coverage_for(book, translations))
        }
        EbookFormat::Docx => {
            crate::docx::write_docx(book, translations, output)?;
            Ok(coverage_for(book, translations))
        }
    }
}

pub fn convert_book_to_epub(book: &Book, output: &Path) -> Result<RebuildCoverageReport> {
    write_generated_epub(book, &[], output, &RebuildOptions::default())
}

pub fn convert_bytes_to_epub(
    file_name: &str,
    bytes: &[u8],
    output: &Path,
    options: &RebuildOptions,
) -> Result<()> {
    if matches!(
        ebook_format_for_path(Path::new(file_name)),
        Some(EbookFormat::Epub)
    ) {
        std::fs::write(output, bytes).map_err(|err| {
            BookforgeError::InvalidInput(format!("writing EPUB {}: {err}", output.display()))
        })?;
        return Ok(());
    }
    let book = read_book_bytes(file_name, bytes)?;
    write_generated_epub(&book, &[], output, options)?;
    Ok(())
}

#[allow(dead_code)]
fn _block_type(_: &Block, _: &HashMap<&str, &str>) {}
