//! End-to-end conversion orchestration: poppler → parse → reconstruct →
//! EPUB + report.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

use bookforge_core::math::{is_inline_math_operator, is_strong_inline_math_operator};

use crate::{
    Result,
    epub::{
        ChapterSplitOutcome, MAX_CHAPTER_MATCHES, MIN_TEXT_BLOCKS_PER_MATCH, publication_timestamp,
        write_chaptered_epub,
    },
    model::{
        ColumnMode, DocBlock, Fragment, ImageAsset, ImageRegion, LowConfidenceMode, Page, Span,
        normalize_text_key, spans_text,
    },
    ocr::OcrEngine,
    parse::parse_pdf2xml,
    reconstruct::{
        AnchoredBlock, BlockAnchor, CarriedText, PageStats, reconstruct_with_chapter_guard,
    },
    report::{ConversionReport, LOW_CONFIDENCE_COVERAGE_RATIO, ReportMetrics},
    tools::{
        ExtractedImage, MAX_RENDER_PIXELS, PDF_RENDER_DPI, PDF_XML_ZOOM_DEN, PDF_XML_ZOOM_NUM,
        PageCrop, PopplerBackend, PopplerTools, ScopedTempDir, crop_png_to_file,
        validate_extracted_image_paths, validate_scratch_directories,
    },
};

mod detection;
#[cfg(test)]
mod fake_backend;
mod rendering;
mod reporting;

use crate::ocr::MAX_OCR_REQUEST_BODY_BYTES;
use detection::{
    AnchoredFigure, MediaKind, RegionRect, figure_blocks_from_images, media_figure_blocks,
    skipped_foreign_caption_warning,
};
#[cfg(test)]
use detection::{
    detect_caption_fragment, detect_media_regions, image_candidate_clusters,
    image_figure_candidates, is_display_equation_fragment, is_figure_caption_text,
    is_prose_like_fragment, is_table_caption_text, padded_vector_crop_rect, table_regions_for_page,
    vector_figure_regions,
};
#[cfg(test)]
use rendering::remove_blocks_in_region;
use rendering::{
    PageCropRenderer, image_asset, insert_figure_blocks, media_asset, ocr_low_confidence_pages,
    preserve_low_confidence_pages, render_figure_crop,
};
use reporting::{baseline_page_char_counts, mark_low_confidence_pages, media_layout_warnings};

const MIN_REGIONLESS_IMAGE_AREA: u32 = 16_384;
const REPEATED_IMAGE_PAGE_THRESHOLD: usize = 3;

/// Lossless raster budget for a single OCR request: at 150 DPI an A4
/// page is ~2.2 MP, so anything near this ceiling is an extreme
/// MediaBox and gets downscaled before pdftoppm allocates it
/// (docs/report.md §4.5 PDF-22).
pub(crate) const MAX_OCR_RENDER_PIXELS: u64 = 32_000_000;

#[derive(Debug, Clone)]
pub struct ConvertOptions {
    pub columns: ColumnMode,
    pub low_confidence: LowConfidenceMode,
    /// dc:language for the produced EPUB (source language of the PDF).
    pub language: String,
    /// dc:title; defaults to the input file stem when empty.
    pub title: String,
    /// Case-insensitive literal prefix that starts a new EPUB chapter after
    /// whitespace normalization. `None` starts chapters at level-1 headings.
    pub chapter_prefix: Option<String>,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        Self {
            columns: ColumnMode::Auto,
            low_confidence: LowConfidenceMode::Linearize,
            language: "en".to_string(),
            title: String::new(),
            chapter_prefix: None,
        }
    }
}

pub struct ConvertOutcome {
    pub output: PathBuf,
    pub report: ConversionReport,
    pub chapters: usize,
    pub blocks_per_chapter: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PdfBackendKind {
    #[default]
    Auto,
    Hayro,
    Poppler,
}

pub fn convert_pdf_with_ocr(
    input: &Path,
    output: &Path,
    options: &ConvertOptions,
    ocr: Option<&dyn OcrEngine>,
) -> Result<ConvertOutcome> {
    convert_pdf_with_backend(input, output, options, PdfBackendKind::Auto, ocr)
}

pub fn convert_pdf_with_backend(
    input: &Path,
    output: &Path,
    options: &ConvertOptions,
    backend: PdfBackendKind,
    ocr: Option<&dyn OcrEngine>,
) -> Result<ConvertOutcome> {
    ensure_distinct_paths(input, output)?;
    match backend {
        PdfBackendKind::Poppler => {
            let tools = PopplerTools::discover()?;
            convert_pdf_with_tools(input, output, options, &tools, ocr)
        }
        PdfBackendKind::Hayro => {
            #[cfg(feature = "pdf-hayro")]
            {
                let hayro = crate::hayro_backend::HayroBackend::new();
                convert_pdf_with_tools(input, output, options, &hayro, ocr)
            }
            #[cfg(not(feature = "pdf-hayro"))]
            {
                Err(crate::PdfError::InvalidInput(
                    "Hayro backend requested, but bookforge-pdf was built without feature 'pdf-hayro'"
                        .to_string(),
                ))
            }
        }
        PdfBackendKind::Auto => {
            #[cfg(feature = "pdf-hayro")]
            {
                let hayro = crate::hayro_backend::HayroBackend::new();
                convert_pdf_with_tools(input, output, options, &hayro, ocr)
            }
            #[cfg(not(feature = "pdf-hayro"))]
            {
                let tools = PopplerTools::discover()?;
                convert_pdf_with_tools(input, output, options, &tools, ocr)
            }
        }
    }
}

fn convert_pdf_with_tools(
    input: &Path,
    output: &Path,
    options: &ConvertOptions,
    tools: &dyn PopplerBackend,
    ocr: Option<&dyn OcrEngine>,
) -> Result<ConvertOutcome> {
    ensure_distinct_paths(input, output)?;
    let xml = tools.pdf_to_xml(input)?;
    let pages = parse_pdf2xml(&xml)?;
    let reconstruction =
        reconstruct_with_chapter_guard(&pages, options.columns, options.chapter_prefix.as_deref());
    let baseline = tools.pdf_to_text(input)?;
    let baseline_chars = crate::model::count_visible_chars(&baseline);
    let baseline_page_chars = baseline_page_char_counts(&baseline, reconstruction.pages.len());
    let mut page_stats = reconstruction.pages;
    for (stats, chars) in page_stats.iter_mut().zip(baseline_page_chars) {
        stats.baseline_chars = chars;
    }
    let mut low_confidence_pages =
        mark_low_confidence_pages(&mut page_stats, options.low_confidence);

    // Scratch directories are RAII-guarded so every error path (`?`) in
    // the figure/media passes still removes them (PDF-3); previously a
    // failing pass leaked all three.
    let media_dir = ScopedTempDir::new("bookforge-pdf-media")?;
    let image_dir = ScopedTempDir::new("bookforge-pdf-images")?;
    let page_render_dir = ScopedTempDir::new("bookforge-pdf-page-renders")?;
    let mut layout_warnings = Vec::new();
    let extracted_images = match tools.extract_images(input, image_dir.path()) {
        Ok(images) => images,
        Err(err) => {
            layout_warnings.push(format!(
                "image extraction unavailable; continuing text-only for embedded images: {err}"
            ));
            Vec::new()
        }
    };
    let extracted_image_paths = extracted_images
        .iter()
        .map(|image| image.path.clone())
        .collect::<Vec<_>>();
    validate_extracted_image_paths(image_dir.path(), &extracted_image_paths)?;
    validate_scratch_directories(&[media_dir.path(), image_dir.path(), page_render_dir.path()])?;
    let mut crop_renderer = PageCropRenderer::new(input, tools, &pages, page_render_dir.path());
    let figure_result = figure_blocks_from_images(
        &pages,
        &page_stats,
        &extracted_images,
        &mut crop_renderer,
        media_dir.path(),
    )?;
    let media_exclusions = figure_result.exclusions.clone();
    let mut figure_blocks = figure_result.figures;
    layout_warnings.extend(figure_result.warnings);
    if reconstruction.rotated_dropped_fragments > 0 {
        layout_warnings.push(format!(
            "{} rotated/zero-width text fragment(s) were excluded from the reading flow (vertical labels, margin watermarks or sidebar decorations); review the affected pages if any of it is meaningful",
            reconstruction.rotated_dropped_fragments
        ));
    }
    if reconstruction.offpage_dropped_fragments > 0 {
        layout_warnings.push(format!(
            "{} text fragment(s) lying wholly outside their page were excluded from the reading flow (typically the far half of a title set across a two-page spread)",
            reconstruction.offpage_dropped_fragments
        ));
    }
    if let Some(caption_warning) = skipped_foreign_caption_warning(&pages) {
        layout_warnings.push(caption_warning);
    }
    let media_figures = media_figure_blocks(
        &pages,
        &media_exclusions,
        &mut crop_renderer,
        media_dir.path(),
    )?;
    layout_warnings.extend(media_figures.warnings);
    figure_blocks.extend(media_figures.figures);
    validate_scratch_directories(&[media_dir.path(), image_dir.path(), page_render_dir.path()])?;
    drop(media_dir);
    drop(image_dir);
    drop(page_render_dir);
    let mut blocks = reconstruction.blocks;
    let media_preserved_chars =
        insert_figure_blocks(&mut blocks, figure_blocks, &mut layout_warnings);
    if let Some(engine) = ocr {
        let ocr_page_dir = ScopedTempDir::new("bookforge-pdf-ocr-pages")?;
        let mut render = |page_number| {
            let (path, _dpi) = render_page_within_budget(
                input,
                &pages,
                page_number,
                tools,
                ocr_page_dir.path(),
                MAX_OCR_RENDER_PIXELS,
            )?;
            Ok(fs::read(path)?)
        };
        let ocr_outcome = ocr_low_confidence_pages(
            engine,
            &mut render,
            &mut blocks,
            &low_confidence_pages,
            MAX_OCR_REQUEST_BODY_BYTES,
        );
        for stats in &mut page_stats {
            if ocr_outcome.recovered.contains(&stats.page) {
                stats.low_confidence_action = Some("ocr".to_string());
            }
        }
        let recovered_scan_pages: std::collections::HashSet<u32> = page_stats
            .iter()
            .filter(|stats| {
                stats.image_only_candidate && ocr_outcome.recovered.contains(&stats.page)
            })
            .map(|stats| stats.page)
            .collect();
        if !recovered_scan_pages.is_empty() {
            let removed = strip_full_page_scan_figures(&mut blocks, &pages, &recovered_scan_pages);
            if removed > 0 {
                layout_warnings.push(format!(
                    "dropped {removed} redundant full-page scan image(s) after successful OCR"
                ));
            }
        }
        low_confidence_pages.retain(|page| !ocr_outcome.recovered.contains(page));
        layout_warnings.extend(ocr_outcome.warnings);
    }
    if options.low_confidence == LowConfidenceMode::Preserve {
        layout_warnings.extend(preserve_low_confidence_pages(
            input,
            &pages,
            tools,
            &mut blocks,
            &low_confidence_pages,
        )?);
    }
    layout_warnings.extend(media_layout_warnings(&blocks));
    refresh_page_char_counts(&mut page_stats, &blocks, &reconstruction.carried);
    let reconstructed_chars: usize = blocks
        .iter()
        .map(|anchored| anchored.block.char_count())
        .sum();
    let figure_count = blocks
        .iter()
        .filter(|anchored| matches!(anchored.block, DocBlock::Figure { .. }))
        .count();
    let mut output_blocks = blocks
        .iter()
        .map(|anchored| anchored.block.clone())
        .collect::<Vec<_>>();
    let compression = crate::image_compress::compress_large_png_figures(&mut output_blocks);
    if compression.converted > 0 {
        layout_warnings.push(format!(
            "compressed {} large PNG figure(s) to JPEG (saved {} bytes)",
            compression.converted, compression.bytes_saved
        ));
    }

    let title = if options.title.is_empty() {
        input
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Converted PDF".to_string())
    } else {
        options.title.clone()
    };
    let source_id = pdf_source_identifier(input)?;
    let modified = publication_timestamp();
    let chapter_outcome = write_chaptered_epub(
        &output_blocks,
        &title,
        &options.language,
        output,
        options.chapter_prefix.as_deref(),
        &source_id,
        &modified,
    )?;
    let blocks_per_chapter = match chapter_outcome {
        ChapterSplitOutcome::SingleChapter => vec![output_blocks.len()],
        ChapterSplitOutcome::Split { blocks_per_chapter } => blocks_per_chapter,
        ChapterSplitOutcome::Guarded {
            matches,
            text_blocks,
        } => {
            let matched = if options.chapter_prefix.is_some() {
                "chapter prefix matched"
            } else {
                "level-1 headings were"
            };
            layout_warnings.push(format!(
                "{matched} {matches} of {text_blocks} text blocks; kept the legacy single chapter because the split guard allows at most {MAX_CHAPTER_MATCHES} matches and requires at least {MIN_TEXT_BLOCKS_PER_MATCH} text blocks per match"
            ));
            vec![output_blocks.len()]
        }
    };

    let report = ConversionReport::build(
        &input.to_string_lossy(),
        &output.to_string_lossy(),
        page_stats,
        ReportMetrics {
            blocks: output_blocks.len(),
            reconstructed_chars,
            media_preserved_chars,
            baseline_chars,
            images: extracted_images.len(),
            figures: figure_count,
            tables: media_figures.counts.tables,
            equations: media_figures.counts.equations,
            layout_warnings,
        },
    );

    Ok(ConvertOutcome {
        output: output.to_path_buf(),
        report,
        chapters: blocks_per_chapter.len(),
        blocks_per_chapter,
    })
}

fn ensure_distinct_paths(input: &Path, output: &Path) -> Result<()> {
    if bookforge_core::path::paths_are_aliases(input, output)? {
        return Err(crate::PdfError::InvalidInput(format!(
            "PDF input and EPUB output must be different files: {} / {}",
            input.display(),
            output.display()
        )));
    }
    Ok(())
}

/// The lowest DPI a page render may drop to; a page that does not fit the
/// raster budget even here is refused rather than rendered.
const MIN_RENDER_DPI: u32 = 8;

/// Render one page PNG at [`PDF_RENDER_DPI`], or lower for an extreme
/// MediaBox, so that pdftoppm's raster stays within `cap_pixels` before it
/// is allocated (PDF-22). Returns the PNG and the DPI it was rendered at,
/// which crop coordinates must be scaled by. A page too large to fit even at
/// [`MIN_RENDER_DPI`] is refused without running pdftoppm.
pub(super) fn render_page_within_budget(
    input: &Path,
    pages: &[Page],
    page_number: u32,
    tools: &dyn PopplerBackend,
    output_dir: &Path,
    cap_pixels: u64,
) -> Result<(PathBuf, u32)> {
    let dpi = match pages.iter().find(|page| page.number == page_number) {
        Some(page) => {
            // pdftohtml rounds page dimensions; allow one unit for that.
            let to_points = |xml: i32| {
                (f64::from(xml.max(0)) + 1.0) * PDF_XML_ZOOM_DEN as f64 / PDF_XML_ZOOM_NUM as f64
            };
            let (width_pts, height_pts) = (to_points(page.width), to_points(page.height));
            let dpi = max_render_dpi(width_pts, height_pts, cap_pixels);
            let pixels_at = |points: f64| (points * f64::from(dpi) / 72.0).ceil();
            if pixels_at(width_pts) * pixels_at(height_pts) > cap_pixels as f64 {
                return Err(crate::tools::ToolError::PageTooLarge {
                    page: page_number,
                    width_pt: width_pts as u64,
                    height_pt: height_pts as u64,
                    limit: cap_pixels,
                }
                .into());
            }
            dpi
        }
        None => PDF_RENDER_DPI,
    };
    let path = tools.render_page_png_scaled(input, page_number, output_dir, dpi)?;
    Ok((path, dpi))
}

/// The DPI at which `width_pts × height_pts` renders at most
/// `cap_pixels`, clamped into `[MIN_RENDER_DPI, PDF_RENDER_DPI]`. Extreme
/// MediaBoxes may land far below the floor's quality expectations — the
/// point is a hard allocation bound; OCR pages are additionally filtered by
/// the request-body cap.
fn max_render_dpi(width_pts: f64, height_pts: f64, cap_pixels: u64) -> u32 {
    let area_pts = width_pts.max(1.0) * height_pts.max(1.0);
    let cap = cap_pixels.max(1) as f64;
    let dpi = (cap * 72.0 * 72.0 / area_pts).sqrt();
    dpi.floor()
        .clamp(f64::from(MIN_RENDER_DPI), f64::from(PDF_RENDER_DPI)) as u32
}

/// Refresh per-page character counts from the final block list so OCR
/// replacement and image preservation are reflected in the report
/// instead of leaving stale pre-replacement numbers behind.
///
/// A paragraph running on from an earlier page counts toward its anchor,
/// so the share read on each later page is moved back to it: otherwise a
/// page filled by one paragraph's continuation reports no text at all.
fn refresh_page_char_counts(
    page_stats: &mut [PageStats],
    blocks: &[AnchoredBlock],
    carried: &[CarriedText],
) {
    for stats in page_stats.iter_mut() {
        stats.chars = blocks
            .iter()
            .filter(|anchored| anchored.anchor.page == stats.page)
            .map(|anchored| match &anchored.block {
                // Raster media content is credited via
                // `media_preserved_chars`; it is not translatable text.
                DocBlock::Figure { .. } => 0,
                _ => anchored.block.char_count(),
            })
            .sum();
        stats.lines = blocks
            .iter()
            .filter(|anchored| anchored.anchor.page == stats.page)
            .count();
    }
    for text in carried {
        if let Some(anchor) = page_stats
            .iter_mut()
            .find(|stats| stats.page == text.anchor_page)
        {
            anchor.chars = anchor.chars.saturating_sub(text.chars);
        }
        if let Some(source) = page_stats.iter_mut().find(|stats| stats.page == text.page) {
            source.chars += text.chars;
        }
    }
}

/// Drop redundant full-page raster backgrounds on `image_only_candidate` pages
/// once OCR has recovered their text, while preserving smaller inline figures,
/// captioned illustrations, and full-page diagrams that only produced sparse
/// OCR labels (`F50`).
fn strip_full_page_scan_figures(
    blocks: &mut Vec<AnchoredBlock>,
    pages: &[Page],
    recovered_scan_pages: &std::collections::HashSet<u32>,
) -> usize {
    let page_dims: HashMap<u32, (i32, i32)> = pages
        .iter()
        .map(|page| (page.number, (page.width.max(0), page.height.max(0))))
        .collect();
    let mut has_text: HashSet<u32> = HashSet::new();
    let mut text_chars: HashMap<u32, usize> = HashMap::new();
    for anchored in blocks.iter() {
        if matches!(anchored.block, DocBlock::Figure { .. }) {
            continue;
        }
        let text = anchored.block.text();
        if text.trim().is_empty() {
            continue;
        }
        has_text.insert(anchored.anchor.page);
        let non_ws = text.chars().filter(|ch| !ch.is_whitespace()).count();
        *text_chars.entry(anchored.anchor.page).or_default() += non_ws;
    }
    // A real scanned text page yields a substantial OCR body; a full-page
    // diagram yields only a few short axis/caption labels. When in doubt keep
    // the figure and warn rather than deleting a diagram.
    const SCAN_BODY_MIN_CHARS: usize = 100;
    // Only a figure that covers the whole page box (both axes) is a scan
    // background candidate; diagrams floating inside margins stay.
    const NEAR_PAGE_PERCENT: i64 = 85;
    let is_full_page = |w: i32, h: i32, page_w: i32, page_h: i32| -> bool {
        i64::from(w) * 100 >= i64::from(page_w) * NEAR_PAGE_PERCENT
            && i64::from(h) * 100 >= i64::from(page_h) * NEAR_PAGE_PERCENT
    };
    let before = blocks.len();
    blocks.retain(|anchored| {
        if !recovered_scan_pages.contains(&anchored.anchor.page) {
            return true;
        }
        let DocBlock::Figure { image, caption } = &anchored.block else {
            return true;
        };
        if caption.is_some() {
            return true;
        }
        let Some((page_w, page_h)) = page_dims.get(&anchored.anchor.page).copied() else {
            return true;
        };
        if page_w <= 0 || page_h <= 0 {
            return true;
        }
        let (Some(w), Some(h)) = (image.width, image.height) else {
            return true;
        };
        if !is_full_page(w, h, page_w, page_h) {
            return true;
        }
        if has_text.contains(&anchored.anchor.page)
            && text_chars
                .get(&anchored.anchor.page)
                .copied()
                .unwrap_or(0)
                < SCAN_BODY_MIN_CHARS
        {
            tracing::warn!(
                page = anchored.anchor.page,
                "keeping full-page figure on OCR-recovered page: only sparse OCR labels found (likely a diagram, not a scan background)"
            );
            return true;
        }
        false
    });
    before - blocks.len()
}

/// Deterministic unique identifier derived from the PDF bytes:
/// length + CRC-32 checksum streamed in fixed-size chunks so no input
/// size is ever fully buffered just for identity purposes (PDF-14).
fn pdf_source_identifier(input: &Path) -> Result<String> {
    use std::io::Read;

    let file = fs::File::open(input)?;
    let len = file.metadata()?.len();
    let mut reader = std::io::BufReader::with_capacity(64 * 1024, file);
    let mut hasher = crc32fast::Hasher::new();
    let mut chunk = [0_u8; 64 * 1024];
    loop {
        let read = reader.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        hasher.update(&chunk[..read]);
    }
    Ok(format!("bookforge-pdf-{len:x}-{:08x}", hasher.finalize()))
}

#[cfg(test)]
mod tests;
