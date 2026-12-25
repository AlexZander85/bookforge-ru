//! PDF drop-in ingestion and content-addressed conversion cache for the web
//! dashboard wizard.
//!
//! When a user drops a `.pdf` into the dashboard wizard, the browser may send
//! the same file bytes across up to four endpoints:
//! 1. `POST /api/upload/convert-pdf` (immediate Step 1 conversion feedback),
//! 2. `POST /api/estimate` (cost/token preview),
//! 3. `POST /api/bible/generate` (optional pre-flight Book Bible),
//! 4. `POST /api/translate` (final translation launch).
//!
//! Converting via `bookforge-pdf` (`pdftohtml`/`pdftotext`) and reflowing via
//! `bookforge-epub` (`reflow_epub --pdf-cleanup`) once and caching the output
//! by `(SHA-256(pdf), epub_language)` under `<upload_dir>/pdf-cache/` keeps
//! every subsequent step instant and deterministic without weakening the
//! private-directory permissions or leaving orphaned scratch files behind.

use std::path::Path;

use anyhow::{Context, Result};
use bookforge_epub::{ReflowOptions, reflow_epub};
use bookforge_pdf::{ColumnMode, ConvertOptions, LowConfidenceMode, convert_pdf_with_ocr};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    PrivateTempDir, ensure_private_dir_under, next_launch_seq, sanitize_component,
    strip_book_suffix, write_private_file,
};

const PDF_CACHE_SUBDIR: &str = "pdf-cache";

/// Summary returned to the dashboard after converting and reflowing a dropped
/// PDF into an EPUB.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PdfConversionSummary {
    pub(super) converted_from_pdf: bool,
    pub(super) cache_hit: bool,
    pub(super) pdf_sha16: String,
    pub(super) epub_filename: String,
    pub(super) pages: usize,
    pub(super) chapters: usize,
    pub(super) blocks: usize,
    pub(super) coverage_percent: f64,
    pub(super) text_coverage_available: bool,
    pub(super) low_confidence_pages: usize,
    pub(super) reflow_merges: usize,
    pub(super) removed_furniture: usize,
    pub(super) warnings: Vec<String>,
}

/// Detect whether an uploaded file is a PDF either by filename suffix or by
/// the standard `%PDF-` magic header.
pub(super) fn is_pdf_upload(file_name: &str, bytes: &[u8]) -> bool {
    let lower_name = file_name.trim().to_ascii_lowercase();
    if lower_name.ends_with(".pdf") {
        return true;
    }
    // Check leading header bytes (allowing up to 16 bytes of leading whitespace/BOM).
    let trimmed = bytes
        .iter()
        .take(16)
        .position(|b| !b.is_ascii_whitespace())
        .map(|idx| &bytes[idx..])
        .unwrap_or(bytes);
    trimmed.starts_with(b"%PDF-")
}

/// Write an uploaded EPUB or PDF to `out_epub_path`.
///
/// - For EPUB uploads, writes `bytes` directly with private permissions and
///   returns `Ok(None)`.
/// - For PDF uploads, converts + reflows through the content-addressed cache
///   under `upload_dir/pdf-cache/`, writes the cached EPUB to `out_epub_path`,
///   and returns `Ok(Some(summary))`.
pub(super) fn prepare_uploaded_epub(
    upload_dir: &Path,
    bytes: &[u8],
    file_name: &str,
    source_lang: Option<&str>,
    out_epub_path: &Path,
) -> Result<Option<PdfConversionSummary>> {
    if is_pdf_upload(file_name, bytes) {
        let summary = convert_or_load_cached_pdf(
            upload_dir,
            bytes,
            file_name,
            source_lang,
            Some(out_epub_path),
        )?;
        return Ok(Some(summary));
    }
    // N8-07/N8-08: FB2 / FB2.ZIP / TXT / MD / DOCX uploads are normalized to
    // EPUB once here so every downstream endpoint and the translate child keep
    // their existing EPUB-only contract.
    match bookforge_epub::ebook_format_for_path(Path::new(file_name)) {
        Some(
            bookforge_epub::EbookFormat::Fb2
            | bookforge_epub::EbookFormat::Fb2Zip
            | bookforge_epub::EbookFormat::Txt
            | bookforge_epub::EbookFormat::Markdown
            | bookforge_epub::EbookFormat::Docx,
        ) => {
            bookforge_epub::convert_bytes_to_epub(
                file_name,
                bytes,
                out_epub_path,
                &bookforge_epub::RebuildOptions::default(),
            )?;
            Ok(None)
        }
        _ => {
            write_private_file(out_epub_path, bytes)?;
            Ok(None)
        }
    }
}

/// Convert a PDF upload into a cleaned, reflowed EPUB (or serve it from the
/// content-addressed cache under `upload_dir/pdf-cache/`).
pub(super) fn convert_or_load_cached_pdf(
    upload_dir: &Path,
    bytes: &[u8],
    file_name: &str,
    source_lang: Option<&str>,
    out_epub_path: Option<&Path>,
) -> Result<PdfConversionSummary> {
    let sha16 = sha256_hex16(bytes);
    let epub_lang = resolve_pdf_language_tag(source_lang);
    let stem = strip_book_suffix(file_name);
    let clean_stem = sanitize_component(stem);
    let epub_filename = format!("{clean_stem}.epub");
    let cache_key = format!("{sha16}-{}", sanitize_component(&epub_lang));
    let cache_dir = upload_dir.join(PDF_CACHE_SUBDIR);
    let cached_epub = cache_dir.join(format!("{cache_key}.epub"));
    let cached_meta = cache_dir.join(format!("{cache_key}.json"));

    // Fast path: reuse cached converted+reflowed EPUB when both files are valid.
    if cached_epub.is_file()
        && cached_meta.is_file()
        && let Ok(meta_text) = std::fs::read_to_string(&cached_meta)
        && let Ok(mut summary) = serde_json::from_str::<PdfConversionSummary>(&meta_text)
        && let Ok(epub_bytes) = std::fs::read(&cached_epub)
        && !epub_bytes.is_empty()
    {
        if let Some(dest) = out_epub_path {
            write_private_file(dest, &epub_bytes)?;
        }
        summary.cache_hit = true;
        summary.epub_filename = epub_filename;
        return Ok(summary);
    }

    // Cache miss: convert PDF -> synthetic EPUB -> reflow with PDF furniture cleanup.
    let temp = PrivateTempDir::create().context("failed to create scratch directory for PDF")?;
    let pdf_path = temp.path.join("input.pdf");
    let raw_epub_path = temp.path.join("raw.epub");
    let reflowed_epub_path = temp.path.join("reflowed.epub");
    write_private_file(&pdf_path, bytes)?;

    let title = stem.replace(['_', '-'], " ").trim().to_string();
    let options = ConvertOptions {
        columns: ColumnMode::Auto,
        low_confidence: LowConfidenceMode::Linearize,
        language: epub_lang,
        title,
        chapter_prefix: None,
    };

    let converted = {
        #[cfg(feature = "ocr-rten")]
        let local_ocr = maybe_build_local_ocr(&options.language);
        #[cfg(feature = "ocr-rten")]
        let ocr_engine: Option<&dyn bookforge_pdf::OcrEngine> = local_ocr
            .as_ref()
            .map(|e| e as &dyn bookforge_pdf::OcrEngine);
        #[cfg(not(feature = "ocr-rten"))]
        let ocr_engine: Option<&dyn bookforge_pdf::OcrEngine> = None;
        convert_pdf_with_ocr(&pdf_path, &raw_epub_path, &options, ocr_engine)
            .map_err(|err| anyhow::anyhow!("PDF conversion failed: {err}"))?
    };

    let reflowed = reflow_epub(
        &raw_epub_path,
        &reflowed_epub_path,
        &ReflowOptions {
            dry_run: false,
            aggressive: false,
            pdf_cleanup: true,
        },
    )
    .context("reflowing converted PDF EPUB")?;

    let epub_bytes = std::fs::read(&reflowed_epub_path)
        .context("reading reflowed EPUB produced from uploaded PDF")?;

    let summary = PdfConversionSummary {
        converted_from_pdf: true,
        cache_hit: false,
        pdf_sha16: sha16,
        epub_filename,
        pages: converted.report.pages,
        chapters: converted.chapters,
        blocks: converted.report.blocks,
        coverage_percent: converted.report.coverage_percent,
        text_coverage_available: converted.report.text_coverage_available,
        low_confidence_pages: converted.report.low_confidence_pages,
        reflow_merges: reflowed.report.totals.merge_count,
        removed_furniture: reflowed.report.totals.removed_furniture,
        warnings: converted.report.warnings,
    };

    // Persist into the content-addressed cache atomically so concurrent requests
    // for the same PDF never observe a half-written EPUB or metadata sidecar.
    if ensure_private_dir_under(upload_dir, &cache_dir).is_ok() {
        let seq = next_launch_seq();
        let tmp_epub = cache_dir.join(format!(".{cache_key}.{seq}.epub.tmp"));
        let tmp_meta = cache_dir.join(format!(".{cache_key}.{seq}.json.tmp"));
        if write_private_file(&tmp_epub, &epub_bytes).is_ok()
            && let Ok(meta_json) = serde_json::to_vec(&summary)
            && write_private_file(&tmp_meta, &meta_json).is_ok()
        {
            if let Err(err) = std::fs::rename(&tmp_epub, &cached_epub) {
                tracing::debug!(error = %err, "failed to publish cached PDF EPUB");
            }
            if let Err(err) = std::fs::rename(&tmp_meta, &cached_meta) {
                tracing::debug!(error = %err, "failed to publish cached PDF metadata");
            }
        } else {
            if let Err(err) = std::fs::remove_file(&tmp_epub)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                tracing::debug!(error = %err, "failed to remove temporary cached PDF EPUB");
            }
            if let Err(err) = std::fs::remove_file(&tmp_meta)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                tracing::debug!(error = %err, "failed to remove temporary cached PDF metadata");
            }
        }
    }

    if let Some(dest) = out_epub_path {
        write_private_file(dest, &epub_bytes)?;
    }

    Ok(summary)
}

fn resolve_pdf_language_tag(source_lang: Option<&str>) -> String {
    let Some(raw) = source_lang.map(str::trim).filter(|s| !s.is_empty()) else {
        return "en".to_string();
    };
    if raw.eq_ignore_ascii_case("auto") {
        return "en".to_string();
    }
    bookforge_epub::epub_language_tag(raw)
}

#[cfg(feature = "ocr-rten")]
fn is_latin_ocr_language(lang_tag: &str) -> bool {
    let base = lang_tag
        .trim()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    !matches!(
        base.as_str(),
        "ru" | "uk"
            | "be"
            | "bg"
            | "sr"
            | "mk"
            | "kk"
            | "ky"
            | "mn"
            | "zh"
            | "ja"
            | "ko"
            | "ar"
            | "fa"
            | "ur"
            | "he"
            | "yi"
            | "el"
            | "th"
            | "hi"
            | "bn"
            | "ta"
            | "te"
            | "ka"
            | "hy"
    )
}

#[cfg(feature = "ocr-rten")]
struct CachedRtenOcrEngine;

#[cfg(feature = "ocr-rten")]
impl bookforge_pdf::OcrEngine for CachedRtenOcrEngine {
    fn ocr_page(
        &self,
        image_png: &[u8],
        page_number: u32,
    ) -> std::result::Result<String, bookforge_pdf::OcrError> {
        bookforge_pdf::RtenOcrEngine::discover_cached()?.ocr_page(image_png, page_number)
    }
}

#[cfg(feature = "ocr-rten")]
fn maybe_build_local_ocr(lang_tag: &str) -> Option<CachedRtenOcrEngine> {
    if std::env::var("BOOKFORGE_SERVE_DISABLE_LOCAL_OCR")
        .is_ok_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes" | "YES"))
    {
        return None;
    }
    if !is_latin_ocr_language(lang_tag) {
        return None;
    }
    let paths = bookforge_pdf::discover_rten_ocr_models();
    if paths.is_none() && !bookforge_pdf::has_embedded_ocr_models() {
        return None;
    }
    Some(CachedRtenOcrEngine)
}

fn sha256_hex16(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(16);
    for byte in digest.iter().take(8) {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_pdf_by_extension_and_magic_header() {
        assert!(is_pdf_upload("novel.pdf", b"not-yet-checked"));
        assert!(is_pdf_upload("NOVEL.PDF", b""));
        assert!(is_pdf_upload("upload.bin", b"%PDF-1.7\n..."));
        assert!(is_pdf_upload("upload.bin", b"  %PDF-1.4\n"));
        assert!(!is_pdf_upload("book.epub", b"PK\x03\x04epub-zip"));
    }

    #[test]
    fn prepare_uploaded_epub_passes_epub_bytes_through_and_reuses_pdf_cache() {
        let dir = tempfile::tempdir().unwrap();
        let upload_dir = dir.path();

        // 1. Plain EPUB passes through untouched without invoking PDF conversion.
        let epub_out = upload_dir.join("plain.epub");
        let res = prepare_uploaded_epub(
            upload_dir,
            b"PK\x03\x04sample",
            "book.epub",
            None,
            &epub_out,
        )
        .unwrap();
        assert!(res.is_none());
        assert_eq!(std::fs::read(&epub_out).unwrap(), b"PK\x03\x04sample");

        // 2. Pre-populated PDF cache hits deterministically even without external poppler tools.
        let fake_pdf = b"%PDF-1.7\n%cached-pdf-fixture";
        let sha16 = sha256_hex16(fake_pdf);
        let cache_dir = upload_dir.join(PDF_CACHE_SUBDIR);
        std::fs::create_dir_all(&cache_dir).unwrap();
        let summary = PdfConversionSummary {
            converted_from_pdf: true,
            cache_hit: false,
            pdf_sha16: sha16.clone(),
            epub_filename: "cached.epub".to_string(),
            pages: 12,
            chapters: 3,
            blocks: 140,
            coverage_percent: 99.4,
            text_coverage_available: true,
            low_confidence_pages: 0,
            reflow_merges: 18,
            removed_furniture: 12,
            warnings: Vec::new(),
        };
        std::fs::write(
            cache_dir.join(format!("{sha16}-en.epub")),
            b"PK\x03\x04reflowed",
        )
        .unwrap();
        std::fs::write(
            cache_dir.join(format!("{sha16}-en.json")),
            serde_json::to_vec(&summary).unwrap(),
        )
        .unwrap();

        let out_from_pdf = upload_dir.join("from-pdf.epub");
        let hit = prepare_uploaded_epub(
            upload_dir,
            fake_pdf,
            "My Story.pdf",
            Some("auto"),
            &out_from_pdf,
        )
        .unwrap()
        .expect("PDF upload should return conversion summary");
        assert!(hit.converted_from_pdf);
        assert!(hit.cache_hit);
        assert_eq!(hit.pages, 12);
        assert_eq!(hit.reflow_merges, 18);
        assert_eq!(hit.epub_filename, "My-Story.epub");
        assert_eq!(std::fs::read(&out_from_pdf).unwrap(), b"PK\x03\x04reflowed");
    }

    #[test]
    fn n8_07_08_prepare_upload_converts_and_strips_new_book_suffixes() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().unwrap();
        let upload_dir = dir.path();
        let cases: Vec<(&str, Vec<u8>)> = vec![
            (
                "book.fb2",
                r##"<?xml version="1.0" encoding="UTF-8"?>
<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0"><description><title-info><book-title>FB2 Up</book-title><lang>en</lang></title-info></description><body><section><title><p>Chapter</p></title><p>Hello FB2.</p></section></body></FictionBook>"##
                    .as_bytes()
                    .to_vec(),
            ),
            ("book.txt", b"Chapter 1\nHello TXT.\n".to_vec()),
            ("book.md", b"# Title\n\nHello MD.\n\n```\ncode();\n```\n".to_vec()),
            (
                "book.docx",
                {
                    let mut cursor = std::io::Cursor::new(Vec::new());
                    {
                        let mut zip = zip::ZipWriter::new(&mut cursor);
                        let opts = zip::write::SimpleFileOptions::default()
                            .compression_method(zip::CompressionMethod::Deflated);
                        zip.start_file("word/document.xml", opts).unwrap();
                        zip.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Hello DOCX.</w:t></w:r></w:p></w:body></w:document>"#).unwrap();
                        zip.finish().unwrap();
                    }
                    cursor.into_inner()
                },
            ),
        ];
        for (index, (name, bytes)) in cases.iter().enumerate() {
            let out = upload_dir.join(format!("converted-{index}.epub"));
            let summary = prepare_uploaded_epub(upload_dir, bytes, name, None, &out)
                .unwrap_or_else(|err| panic!("{name} failed: {err}"));
            assert!(summary.is_none());
            let book = bookforge_epub::read_epub(&out)
                .unwrap_or_else(|err| panic!("{name} produced unreadable EPUB: {err}"));
            assert!(!book.blocks.is_empty());
            assert_eq!(strip_book_suffix(name), "book");
        }
    }

    #[cfg(feature = "ocr-rten")]
    #[test]
    fn local_ocr_language_gate_allows_latin_and_skips_non_latin() {
        assert!(is_latin_ocr_language("en"));
        assert!(is_latin_ocr_language("en-US"));
        assert!(is_latin_ocr_language("de"));
        assert!(!is_latin_ocr_language("ru"));
        assert!(!is_latin_ocr_language("ru-RU"));
        assert!(!is_latin_ocr_language("zh-CN"));
        assert!(!is_latin_ocr_language("ja"));
        assert!(!is_latin_ocr_language("ar"));
    }
}
