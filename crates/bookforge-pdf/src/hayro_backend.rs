//! Pure-Rust PDF backend powered by `hayro` (Apache-2.0 OR MIT).
//!
//! Implements [`PopplerBackend`] completely in-process with zero external
//! binaries (`pdftohtml`, `pdftotext`, `pdfimages`, `pdftoppm`), zero C++,
//! and `#![forbid(unsafe_code)]` inside the `hayro` rasterizer.

use std::{
    collections::HashMap,
    fs,
    hash::{Hash, Hasher},
    io::Cursor,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use hayro::{
    PixmapSettings, RenderCache, RenderSettings,
    hayro_interpret::{
        BlendMode, ClipPath, Context, Device, DrawMode, Image, ImageData, ImageDrawProps,
        InterpreterCache, InterpreterSettings, SoftMask,
        font::{Glyph, GlyphRun},
        hayro_cmap::BfString,
        hayro_syntax::Pdf,
        interpret_page,
        kurbo::{Affine, BezPath, Rect, Shape},
        util::TransformExt,
    },
    vello_cpu::color::palette::css::WHITE,
};
use image::{DynamicImage, ImageFormat, RgbImage, RgbaImage};

use crate::tools::{
    ExtractedImage, MAX_RENDER_PIXELS, PDF_RENDER_DPI, PDF_XML_ZOOM_DEN, PDF_XML_ZOOM_NUM,
    PopplerBackend, ToolError,
};

const PDF_POINTS_PER_INCH: f32 = 72.0;
const PDF_UNITS_PER_EM: f64 = 1000.0;

struct CachedPdf {
    path: PathBuf,
    pdf: Arc<Pdf>,
}

pub struct HayroBackend {
    parsed: Mutex<Option<CachedPdf>>,
    #[cfg(test)]
    parse_count: std::sync::atomic::AtomicUsize,
}

impl std::fmt::Debug for HayroBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HayroBackend").finish_non_exhaustive()
    }
}

impl Default for HayroBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl HayroBackend {
    pub fn new() -> Self {
        Self {
            parsed: Mutex::new(None),
            #[cfg(test)]
            parse_count: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// F49: parse the PDF once per conversion/backend instance and reuse the
    /// resulting syntax tree for XML, baseline text, image extraction and
    /// every page render.
    fn load_pdf(&self, pdf_path: &Path) -> Result<Arc<Pdf>, ToolError> {
        let mut guard = self
            .parsed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = guard.as_ref()
            && cached.path == pdf_path
        {
            return Ok(Arc::clone(&cached.pdf));
        }
        let bytes = fs::read(pdf_path)?;
        #[cfg(test)]
        self.parse_count
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let pdf = Pdf::new(bytes).map_err(|err| ToolError::Failed {
            tool: "hayro",
            code: None,
            stderr: format!("failed to parse PDF {}: {err:?}", pdf_path.display()),
        })?;
        let pdf = Arc::new(pdf);
        *guard = Some(CachedPdf {
            path: pdf_path.to_path_buf(),
            pdf: Arc::clone(&pdf),
        });
        Ok(pdf)
    }
}

fn xml_zoom() -> f64 {
    PDF_XML_ZOOM_NUM as f64 / PDF_XML_ZOOM_DEN as f64
}

fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

#[derive(Debug, Clone)]
struct GlyphChunk {
    text: String,
    x0: f64,
    x1: f64,
    baseline_y: f64,
    font_size: f64,
    bold: bool,
    italic: bool,
}

#[derive(Debug, Clone)]
struct StyledRun {
    bold: bool,
    italic: bool,
    text: String,
}

#[derive(Debug, Clone)]
struct TextFragment {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    font_size: u32,
    spans: Vec<StyledRun>,
}

impl TextFragment {
    fn plain_text(&self) -> String {
        let mut out = String::new();
        for span in &self.spans {
            out.push_str(&span.text);
        }
        out
    }

    fn to_xml_inner(&self) -> String {
        let mut out = String::new();
        for span in &self.spans {
            let escaped = escape_xml(&span.text);
            match (span.bold, span.italic) {
                (true, true) => {
                    out.push_str("<b><i>");
                    out.push_str(&escaped);
                    out.push_str("</i></b>");
                }
                (true, false) => {
                    out.push_str("<b>");
                    out.push_str(&escaped);
                    out.push_str("</b>");
                }
                (false, true) => {
                    out.push_str("<i>");
                    out.push_str(&escaped);
                    out.push_str("</i>");
                }
                (false, false) => out.push_str(&escaped),
            }
        }
        out
    }

    fn ends_with_whitespace(&self) -> bool {
        self.spans
            .last()
            .is_some_and(|s| s.text.ends_with(char::is_whitespace))
    }

    fn push_text(&mut self, text: &str, bold: bool, italic: bool) {
        if let Some(last) = self.spans.last_mut()
            && last.bold == bold
            && last.italic == italic
        {
            last.text.push_str(text);
        } else {
            self.spans.push(StyledRun {
                bold,
                italic,
                text: text.to_string(),
            });
        }
    }
}

fn name_looks_bold(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("bold")
        || lower.contains("black")
        || lower.contains("heavy")
        || lower.contains("semibold")
        || lower.contains("demibold")
        || lower.contains("extrabold")
        || lower.contains("ultrabold")
}

fn name_looks_italic(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("italic")
        || lower.contains("oblique")
        || lower.contains("slanted")
        || lower.ends_with("-it")
        || lower.ends_with("boldit")
}

fn font_style_from_dict(font_dict: &hayro::hayro_syntax::object::Dict<'_>) -> (bool, bool) {
    use hayro::hayro_syntax::object::{Dict, Name};
    let base_name = font_dict
        .get::<Name<'_>>(b"BaseFont")
        .map(|n| String::from_utf8_lossy(n.as_ref()).into_owned())
        .unwrap_or_default();
    let mut bold = name_looks_bold(&base_name);
    let mut italic = name_looks_italic(&base_name);
    if let Some(desc) = font_dict.get::<Dict<'_>>(b"FontDescriptor") {
        if let Some(flags) = desc.get::<u32>(b"Flags") {
            // PDF spec Table 123: bit 7 (0x40) = Italic, bit 19 (0x40000) = ForceBold.
            if flags & 0x40 != 0 {
                italic = true;
            }
            if flags & 0x40000 != 0 {
                bold = true;
            }
        }
        if let Some(weight) = desc.get::<f32>(b"FontWeight")
            && weight >= 600.0
        {
            bold = true;
        }
        if let Some(angle) = desc.get::<f32>(b"ItalicAngle")
            && angle.abs() >= 1.0
        {
            italic = true;
        }
        if let Some(fname) = desc.get::<Name<'_>>(b"FontName") {
            let s = String::from_utf8_lossy(fname.as_ref());
            bold |= name_looks_bold(&s);
            italic |= name_looks_italic(&s);
        }
    }
    (bold, italic)
}

/// Extract sequential `(bold, italic)` styles for text-show operations inside a
/// page stream so Type1 / standard fonts (where `OutlineGlyph::font_data()` is
/// `None`) still carry accurate `<b>`/`<i>` markup.
///
/// F48: only operations that actually draw glyphs (`() Tj` draws none) are
/// recorded, and Form XObjects are traversed in drawing order with their own
/// resources so `Tf` switches inside a form stay aligned with the real device
/// draw calls.
fn collect_type1_run_styles(page: &hayro::hayro_syntax::page::Page<'_>) -> Vec<(bool, bool)> {
    let mut runs = Vec::new();
    let mut cur_style = (false, false);
    if let Some(stream) = page.page_stream() {
        collect_run_styles_from_content(stream, page.resources(), &mut cur_style, &mut runs, 0);
    }
    runs
}

fn collect_run_styles_from_content(
    content: &[u8],
    resources: &hayro::hayro_syntax::page::Resources<'_>,
    cur_style: &mut (bool, bool),
    runs: &mut Vec<(bool, bool)>,
    depth: usize,
) {
    use hayro::hayro_syntax::content::TypedIter;
    use hayro::hayro_syntax::content::ops::TypedInstruction;
    use hayro::hayro_syntax::object::{Dict, Name, Object};
    if depth > 16 {
        return;
    }
    let mut ops = TypedIter::new(content);
    while let Some(op) = ops.next() {
        match op {
            TypedInstruction::TextFont(tf) => {
                *cur_style = resources
                    .get_font(tf.0)
                    .map(|d| font_style_from_dict(&d))
                    .unwrap_or((false, false));
            }
            TypedInstruction::ShowText(t) => {
                if !t.0.as_bytes().is_empty() {
                    runs.push(*cur_style);
                }
            }
            TypedInstruction::NextLineAndShowText(t) => {
                if !t.0.as_bytes().is_empty() {
                    runs.push(*cur_style);
                }
            }
            TypedInstruction::ShowTextWithParameters(t) => {
                if !t.2.as_bytes().is_empty() {
                    runs.push(*cur_style);
                }
            }
            TypedInstruction::ShowTexts(t) => {
                let has_text = t.0.iter::<Object<'_>>().any(|obj| match obj {
                    Object::String(s) => !s.as_bytes().is_empty(),
                    _ => false,
                });
                if has_text {
                    runs.push(*cur_style);
                }
            }
            TypedInstruction::XObject(x) => {
                let Some(stream) = resources.get_x_object(x.0) else {
                    continue;
                };
                let dict = stream.dict();
                let is_form = dict
                    .get::<Name<'_>>(b"Subtype")
                    .is_some_and(|subtype| subtype.as_ref() == b"Form");
                if !is_form {
                    continue;
                }
                let form_resources = dict
                    .get::<Dict<'_>>(b"Resources")
                    .map(hayro::hayro_syntax::page::Resources::new);
                let resources = form_resources.as_ref().unwrap_or(resources);
                if let Ok(decoded) = stream.decoded_data() {
                    collect_run_styles_from_content(
                        decoded.as_ref(),
                        resources,
                        cur_style,
                        runs,
                        depth + 1,
                    );
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone)]
struct CapturedImage {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    src: String,
}

type ExtractedRaster = (String, u32, u32, DynamicImage);
type CollectedFragments = (Vec<TextFragment>, Vec<CapturedImage>, Vec<ExtractedRaster>);
type CollectedPage = (
    i32,
    i32,
    Vec<TextFragment>,
    Vec<CapturedImage>,
    Vec<ExtractedRaster>,
);

struct PageCollector {
    page_transform: Affine,
    glyphs: Vec<GlyphChunk>,
    images: Vec<CapturedImage>,
    extracted: Vec<(String, u32, u32, DynamicImage)>,
    capture_pixels: bool,
    page_number: u32,
    outline_style_cache: HashMap<u128, (bool, bool)>,
    stream_run_styles: Vec<(bool, bool)>,
    stream_run_index: usize,
    pending_fill_run: Option<u64>,
}

impl PageCollector {
    fn new(
        page_transform: Affine,
        page_number: u32,
        capture_pixels: bool,
        stream_run_styles: Vec<(bool, bool)>,
    ) -> Self {
        Self {
            page_transform,
            glyphs: Vec::new(),
            images: Vec::new(),
            extracted: Vec::new(),
            capture_pixels,
            page_number,
            outline_style_cache: HashMap::new(),
            stream_run_styles,
            stream_run_index: 0,
            pending_fill_run: None,
        }
    }

    fn into_fragments(mut self) -> CollectedFragments {
        let mut fragments: Vec<TextFragment> = Vec::new();
        for chunk in self.glyphs.drain(..) {
            if chunk.text.is_empty() {
                continue;
            }
            let size = chunk.font_size.max(1.0);
            let can_append = fragments.last().is_some_and(|prev| {
                let prev_base = prev.top as f64 + prev.height as f64 * 0.82;
                let y_diff = (chunk.baseline_y - prev_base).abs();
                let x_gap = chunk.x0 - (prev.left as f64 + prev.width as f64);
                y_diff <= size * 0.45 && x_gap >= -size * 0.6 && x_gap <= size * 2.2
            });

            if can_append && let Some(prev) = fragments.last_mut() {
                let prev_right = prev.left as f64 + prev.width as f64;
                let x_gap = chunk.x0 - prev_right;
                let needs_space = x_gap >= size * 0.22
                    && !prev.ends_with_whitespace()
                    && !chunk.text.starts_with(char::is_whitespace);
                if needs_space {
                    let prev_style = prev
                        .spans
                        .last()
                        .map(|s| (s.bold, s.italic))
                        .unwrap_or((false, false));
                    prev.push_text(
                        " ",
                        prev_style.0 && chunk.bold,
                        prev_style.1 && chunk.italic,
                    );
                }
                prev.push_text(&chunk.text, chunk.bold, chunk.italic);
                let new_right = (prev.left as f64 + prev.width as f64).max(chunk.x1);
                let new_left = (prev.left as f64).min(chunk.x0);
                prev.left = new_left.round() as i32;
                prev.width = (new_right - new_left).max(1.0).round() as i32;
                prev.height = prev.height.max(size.round() as i32);
            } else {
                let left = chunk.x0.round() as i32;
                let height = size.round().max(1.0) as i32;
                let top = (chunk.baseline_y - size * 0.82).round() as i32;
                let width = (chunk.x1 - chunk.x0).max(1.0).round() as i32;
                fragments.push(TextFragment {
                    left,
                    top,
                    width,
                    height,
                    font_size: size.round().max(1.0) as u32,
                    spans: vec![StyledRun {
                        bold: chunk.bold,
                        italic: chunk.italic,
                        text: chunk.text,
                    }],
                });
            }
        }
        (fragments, self.images, self.extracted)
    }
}

fn glyph_run_signature(glyph_run: &GlyphRun<'_, '_>) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    glyph_run.glyphs().len().hash(&mut hasher);
    for glyph in glyph_run.glyphs() {
        glyph.char_code().hash(&mut hasher);
        for coeff in glyph.transform().as_coeffs() {
            coeff.to_bits().hash(&mut hasher);
        }
    }
    hasher.finish()
}

impl<'a> Device<'a> for PageCollector {
    fn draw_path(&mut self, _: &BezPath, _: hayro::hayro_interpret::DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(
        &mut self,
        glyph_run: &GlyphRun<'_, 'a>,
        _: hayro::hayro_interpret::DrawProps<'a>,
        draw_mode: &DrawMode,
    ) {
        // F47: FillStroke renders the same glyph run twice (fill + stroke);
        // emit the text once and advance `stream_run_index` once. Invisible
        // text (including clip-only text) is still kept because it carries
        // the extractable text layer. A lone stroke pass is kept as well.
        match draw_mode {
            DrawMode::Fill(_) => {
                self.pending_fill_run = Some(glyph_run_signature(glyph_run));
            }
            DrawMode::Stroke(_) => {
                let signature = glyph_run_signature(glyph_run);
                if self.pending_fill_run.take() == Some(signature) {
                    return;
                }
            }
            DrawMode::FillAndStroke(..) | DrawMode::Invisible => {
                self.pending_fill_run = None;
            }
        }
        let upem = PDF_UNITS_PER_EM;
        let fallback_style = self
            .stream_run_styles
            .get(self.stream_run_index)
            .copied()
            .unwrap_or((false, false));
        self.stream_run_index += 1;
        for glyph in glyph_run.glyphs() {
            let Some(bf) = glyph.as_unicode() else {
                continue;
            };
            let text = match bf {
                BfString::Char(c) => c.to_string(),
                BfString::String(s) => s,
            };
            if text.is_empty() {
                continue;
            }
            let (bold, italic) = match &**glyph {
                Glyph::Outline(g) => {
                    let key = g.identifier().font_key();
                    if let Some(&cached) = self.outline_style_cache.get(&key) {
                        cached
                    } else if let Some(data) = g.font_data() {
                        let name = data.postscript_name.as_deref().unwrap_or("");
                        let style = (
                            data.weight.is_some_and(|w| w >= 600) || name_looks_bold(name),
                            data.is_italic || name_looks_italic(name),
                        );
                        self.outline_style_cache.insert(key, style);
                        style
                    } else {
                        fallback_style
                    }
                }
                Glyph::Type3(_) => fallback_style,
            };
            let world_tf = self.page_transform * glyph.transform();
            let [a, b, c, d, e, f] = world_tf.as_coeffs();
            let scale_x = (a * a + b * b).sqrt();
            let scale_y = (c * c + d * d).sqrt();
            let font_size = scale_y.max(scale_x) * upem;
            let raw_advance = match &**glyph {
                Glyph::Outline(g) => g.advance_width().unwrap_or(500.0) as f64,
                Glyph::Type3(g) => g.advance_width().unwrap_or(500.0) as f64,
            };
            let width = (raw_advance * scale_x).max(0.0);
            self.glyphs.push(GlyphChunk {
                text,
                x0: e,
                x1: e + width,
                baseline_y: f,
                font_size,
                bold,
                italic,
            });
        }
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        let Image::Raster(raster) = image else {
            return;
        };
        let pw = raster.width();
        let ph = raster.height();
        if pw <= 1 || ph <= 1 {
            return;
        }
        let rect = Rect::new(0.0, 0.0, pw as f64, ph as f64);
        let bbox = ((self.page_transform * props.transform) * rect.to_path(0.1)).bounding_box();
        let left = bbox.x0.round() as i32;
        let top = bbox.y0.round() as i32;
        let width = bbox.width().round().max(0.0) as i32;
        let height = bbox.height().round().max(0.0) as i32;
        if width <= 1 || height <= 1 {
            return;
        }
        let idx = self.images.len() + 1;
        let src = format!("hayro-img-{:04}-{idx:04}.png", self.page_number);
        self.images.push(CapturedImage {
            left,
            top,
            width,
            height,
            src: src.clone(),
        });
        if self.capture_pixels {
            raster.with_rgba(
                |color_data, alpha_data| {
                    if let Some(dyn_img) = image_data_to_dynamic(color_data, alpha_data) {
                        self.extracted.push((
                            src.clone(),
                            dyn_img.width(),
                            dyn_img.height(),
                            dyn_img,
                        ));
                    }
                },
                None,
            );
        }
    }
}

fn image_data_to_dynamic(
    color_data: ImageData,
    alpha_data: Option<hayro::hayro_interpret::LumaData>,
) -> Option<DynamicImage> {
    match (color_data, alpha_data) {
        (ImageData::Rgb(rgb), None) => {
            RgbImage::from_raw(rgb.width, rgb.height, rgb.data).map(DynamicImage::ImageRgb8)
        }
        (ImageData::Rgb(rgb), Some(alpha)) => {
            let expected = (rgb.width as usize) * (rgb.height as usize);
            if alpha.data.len() != expected || rgb.data.len() != expected * 3 {
                return RgbImage::from_raw(rgb.width, rgb.height, rgb.data)
                    .map(DynamicImage::ImageRgb8);
            }
            let mut rgba = Vec::with_capacity(expected * 4);
            for (px, &a) in rgb.data.as_chunks::<3>().0.iter().zip(alpha.data.iter()) {
                rgba.extend_from_slice(&[px[0], px[1], px[2], a]);
            }
            RgbaImage::from_raw(rgb.width, rgb.height, rgba).map(DynamicImage::ImageRgba8)
        }
        (ImageData::Luma(luma), None) => {
            image::GrayImage::from_raw(luma.width, luma.height, luma.data)
                .map(DynamicImage::ImageLuma8)
        }
        (ImageData::Luma(luma), Some(alpha)) => {
            let expected = (luma.width as usize) * (luma.height as usize);
            if alpha.data.len() != expected || luma.data.len() != expected {
                return image::GrayImage::from_raw(luma.width, luma.height, luma.data)
                    .map(DynamicImage::ImageLuma8);
            }
            let mut rgba = Vec::with_capacity(expected * 4);
            for (&g, &a) in luma.data.iter().zip(alpha.data.iter()) {
                rgba.extend_from_slice(&[g, g, g, a]);
            }
            RgbaImage::from_raw(luma.width, luma.height, rgba).map(DynamicImage::ImageRgba8)
        }
    }
}

fn collect_page<'a>(
    page: &'a hayro::hayro_syntax::page::Page<'a>,
    page_number: u32,
    cache: &InterpreterCache<'a>,
    settings: &InterpreterSettings,
    capture_pixels: bool,
) -> CollectedPage {
    let zoom = xml_zoom();
    let (base_w, base_h) = page.render_dimensions();
    let page_w = (base_w as f64 * zoom).round().max(1.0) as i32;
    let page_h = (base_h as f64 * zoom).round().max(1.0) as i32;
    let page_transform = Affine::scale(zoom) * page.initial_transform(true).to_kurbo();
    let bbox = Rect::new(0.0, 0.0, base_w as f64, base_h as f64);
    let mut ctx = Context::new(Affine::IDENTITY, bbox, cache, page.xref(), settings.clone());
    let stream_run_styles = collect_type1_run_styles(page);
    let mut collector = PageCollector::new(
        page_transform,
        page_number,
        capture_pixels,
        stream_run_styles,
    );
    interpret_page(page, &mut ctx, &mut collector);
    let (fragments, images, extracted) = collector.into_fragments();
    (page_w, page_h, fragments, images, extracted)
}

impl PopplerBackend for HayroBackend {
    fn pdf_to_xml(&self, pdf_path: &Path) -> Result<String, ToolError> {
        let pdf = self.load_pdf(pdf_path)?;
        let cache = InterpreterCache::new();
        let settings = InterpreterSettings::default();
        let mut font_ids: HashMap<u32, u32> = HashMap::new();
        let mut xml = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE pdf2xml SYSTEM \"pdf2xml.dtd\">\n<pdf2xml>\n",
        );

        for (idx, page) in pdf.pages().iter().enumerate() {
            let page_number = (idx + 1) as u32;
            let (page_w, page_h, fragments, images, _) =
                collect_page(page, page_number, &cache, &settings, false);
            xml.push_str(&format!(
                "<page number=\"{page_number}\" position=\"absolute\" top=\"0\" left=\"0\" height=\"{page_h}\" width=\"{page_w}\">\n"
            ));
            for frag in &fragments {
                if !font_ids.contains_key(&frag.font_size) {
                    let id = font_ids.len() as u32;
                    font_ids.insert(frag.font_size, id);
                    xml.push_str(&format!(
                        "<fontspec id=\"{id}\" size=\"{}\" family=\"sans\" color=\"#000000\"/>\n",
                        frag.font_size
                    ));
                }
            }
            for img in &images {
                xml.push_str(&format!(
                    "<image top=\"{}\" left=\"{}\" width=\"{}\" height=\"{}\" src=\"{}\"/>\n",
                    img.top,
                    img.left,
                    img.width,
                    img.height,
                    escape_xml(&img.src)
                ));
            }
            for frag in &fragments {
                let fid = font_ids[&frag.font_size];
                xml.push_str(&format!(
                    "<text top=\"{}\" left=\"{}\" width=\"{}\" height=\"{}\" font=\"{fid}\">{}</text>\n",
                    frag.top,
                    frag.left,
                    frag.width,
                    frag.height,
                    frag.to_xml_inner()
                ));
            }
            xml.push_str("</page>\n");
        }
        xml.push_str("</pdf2xml>\n");
        Ok(xml)
    }

    fn pdf_to_text(&self, pdf_path: &Path) -> Result<String, ToolError> {
        let pdf = self.load_pdf(pdf_path)?;
        let cache = InterpreterCache::new();
        let settings = InterpreterSettings::default();
        let mut out = String::new();
        for (idx, page) in pdf.pages().iter().enumerate() {
            let page_number = (idx + 1) as u32;
            let (_, _, fragments, _, _) = collect_page(page, page_number, &cache, &settings, false);
            for frag in fragments {
                let text = frag.plain_text();
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    out.push_str(trimmed);
                    out.push('\n');
                }
            }
            out.push('\u{000C}');
        }
        Ok(out)
    }

    fn extract_images(
        &self,
        pdf_path: &Path,
        output_dir: &Path,
    ) -> Result<Vec<ExtractedImage>, ToolError> {
        fs::create_dir_all(output_dir)?;
        let pdf = self.load_pdf(pdf_path)?;
        let cache = InterpreterCache::new();
        let settings = InterpreterSettings::default();
        let mut results = Vec::new();
        let mut global_index = 0usize;

        for (idx, page) in pdf.pages().iter().enumerate() {
            let page_number = (idx + 1) as u32;
            let (_, _, _, _, extracted) = collect_page(page, page_number, &cache, &settings, true);
            for (file_name, pw, ph, img) in extracted {
                let path = output_dir.join(file_name);
                let mut png_bytes = Vec::new();
                img.write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
                    .map_err(|err| ToolError::Failed {
                        tool: "hayro",
                        code: None,
                        stderr: format!("encoding extracted image failed: {err}"),
                    })?;
                fs::write(&path, png_bytes)?;
                results.push(ExtractedImage {
                    page: page_number,
                    index: global_index,
                    width: Some(pw),
                    height: Some(ph),
                    path,
                    extension: "png".to_string(),
                });
                global_index += 1;
            }
        }
        Ok(results)
    }

    fn render_page_png(
        &self,
        pdf_path: &Path,
        page: u32,
        output_dir: &Path,
    ) -> Result<PathBuf, ToolError> {
        self.render_page_png_scaled(pdf_path, page, output_dir, PDF_RENDER_DPI)
    }

    fn render_page_png_scaled(
        &self,
        pdf_path: &Path,
        page: u32,
        output_dir: &Path,
        dpi: u32,
    ) -> Result<PathBuf, ToolError> {
        fs::create_dir_all(output_dir)?;
        let pdf = self.load_pdf(pdf_path)?;
        let pages = pdf.pages();
        let idx = page.checked_sub(1).ok_or_else(|| ToolError::Failed {
            tool: "hayro",
            code: None,
            stderr: format!("invalid page number {page}"),
        })? as usize;
        let Some(pdf_page) = pages.get(idx) else {
            return Err(ToolError::Failed {
                tool: "hayro",
                code: None,
                stderr: format!("page {page} out of range (1..={})", pages.len()),
            });
        };
        let (base_w, base_h) = pdf_page.render_dimensions();
        let scale = dpi.max(1) as f32 / PDF_POINTS_PER_INCH;
        let out_w = (base_w * scale).max(1.0) as u64;
        let out_h = (base_h * scale).max(1.0) as u64;
        if out_w.saturating_mul(out_h) > MAX_RENDER_PIXELS {
            return Err(ToolError::PageTooLarge {
                page,
                width_pt: base_w.round().max(0.0) as u64,
                height_pt: base_h.round().max(0.0) as u64,
                limit: MAX_RENDER_PIXELS,
            });
        }
        let cache = RenderCache::new();
        let interpreter_settings = InterpreterSettings::default();
        let render_settings = RenderSettings::default();
        let pixmap_settings = PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        };
        let pixmap = hayro::render(
            pdf_page,
            &cache,
            &interpreter_settings,
            &render_settings,
            &pixmap_settings,
        );
        let png_bytes = pixmap.into_png().map_err(|err| ToolError::Failed {
            tool: "hayro",
            code: None,
            stderr: format!("failed to encode rendered page {page} as PNG: {err:?}"),
        })?;
        let out_path = output_dir.join(format!("page-{page:04}.png"));
        fs::write(&out_path, png_bytes)?;
        Ok(out_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hayro_xml_preserves_top_to_bottom_order() {
        let Ok(pdf_path) = std::env::var("BOOKFORGE_HAYRO_TEST_PDF") else {
            return;
        };
        let backend = HayroBackend::new();
        let xml = backend
            .pdf_to_xml(Path::new(&pdf_path))
            .expect("pdf_to_xml");
        println!("{xml}");
        assert!(xml.contains("Chapter 1: Pure Rust PDF"));
        let ch1 = xml.find("Chapter 1: Pure Rust PDF").unwrap();
        let line1 = xml.find("The starship crossed").unwrap();
        assert!(ch1 < line1, "heading must precede body line in XML:\n{xml}");
        assert!(
            xml.contains("size=\"30\""),
            "expected 1.5x zoomed 20pt->30px fontspec:\n{xml}"
        );
        assert!(
            xml.contains("left=\"108\""),
            "expected 1.5x zoomed 72pt->108px margin:\n{xml}"
        );
    }

    fn build_pdf(objects: &[Vec<u8>]) -> Vec<u8> {
        let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offsets = Vec::with_capacity(objects.len());
        for (index, object) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            out.extend_from_slice(object);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref_offset = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        out.extend_from_slice(b"0000000000 65535 f \n");
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    fn stream_object(extra: &str, data: &[u8]) -> Vec<u8> {
        let mut out = format!("<< /Length {} {} >>\nstream\n", data.len(), extra).into_bytes();
        out.extend_from_slice(data);
        out.extend_from_slice(b"\nendstream");
        out
    }

    fn text_pdf(content: &str) -> Vec<u8> {
        build_pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R /F2 5 0 R >> >> /Contents 6 0 R >>".to_vec(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Times-Bold >>".to_vec(),
            stream_object("", content.as_bytes()),
        ])
    }

    fn write_temp_pdf(name: &str, bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(name);
        fs::write(&path, bytes).expect("write pdf");
        (dir, path)
    }

    #[test]
    fn f47_fill_stroke_text_is_emitted_once_and_styles_stay_aligned() {
        let (_dir, path) = write_temp_pdf(
            "fill-stroke.pdf",
            &text_pdf(
                "BT /F1 12 Tf 2 Tr 72 700 Td (Hello) Tj ET\nBT /F2 12 Tf 0 Tr 72 680 Td (Bold) Tj ET\n",
            ),
        );
        let backend = HayroBackend::new();
        let xml = backend.pdf_to_xml(&path).expect("pdf_to_xml");
        assert_eq!(
            xml.matches("Hello").count(),
            1,
            "FillStroke text must appear exactly once:\n{xml}"
        );
        assert!(xml.contains(">Hello</text>"), "{xml}");
        assert!(
            xml.contains("<b>Bold</b>"),
            "styled run after FillStroke must keep its bold style:\n{xml}"
        );
    }

    #[test]
    fn f48_empty_tj_and_form_xobject_styles_stay_aligned() {
        let form_content = b"BT /FF1 12 Tf 72 20 Td (BoldFromForm) Tj ET";
        let form = stream_object(
            "/Type /XObject /Subtype /Form /BBox [0 0 400 100] /Resources << /Font << /FF1 5 0 R >> >>",
            form_content,
        );
        let page_content = "BT /F1 12 Tf 72 700 Td (Before) Tj ET\nBT /F1 12 Tf 72 680 Td () Tj (AfterEmpty) Tj ET\nq 1 0 0 1 0 0 cm /Fm1 Do Q\n";
        let pdf = build_pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> /XObject << /Fm1 7 0 R >> >> /Contents 6 0 R >>".to_vec(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Times-Bold >>".to_vec(),
            stream_object("", page_content.as_bytes()),
            form,
        ]);
        let (_dir, path) = write_temp_pdf("form.pdf", &pdf);
        let backend = HayroBackend::new();
        let xml = backend.pdf_to_xml(&path).expect("pdf_to_xml");
        assert_eq!(xml.matches("Before").count(), 1, "{xml}");
        assert_eq!(xml.matches("AfterEmpty").count(), 1, "{xml}");
        assert!(
            !xml.contains("<b>AfterEmpty</b>"),
            "empty () Tj must not shift styles:\n{xml}"
        );
        assert!(
            xml.contains("<b>BoldFromForm</b>"),
            "Tf inside Form XObject must be tracked:\n{xml}"
        );
    }

    #[test]
    fn f49_parsed_pdf_is_cached_for_the_whole_conversion() {
        let (_dir, path) = write_temp_pdf(
            "cached.pdf",
            &text_pdf("BT /F1 12 Tf 72 700 Td (Hello) Tj ET"),
        );
        let backend = HayroBackend::new();
        let xml = backend.pdf_to_xml(&path).expect("pdf_to_xml");
        assert!(xml.contains("Hello"));
        let baseline = backend.pdf_to_text(&path).expect("pdf_to_text");
        assert!(baseline.contains("Hello"));
        let _ = backend.extract_images(&path, _dir.path()).expect("images");
        assert_eq!(
            backend
                .parse_count
                .load(std::sync::atomic::Ordering::SeqCst),
            1,
            "Pdf::new must run exactly once per conversion"
        );
    }

    #[test]
    fn f52_xml_image_src_matches_extracted_file_names() {
        let image_data = [255u8, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
        let pdf = build_pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /XObject << /Im1 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
            stream_object(
                "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8",
                &image_data,
            ),
            stream_object("", b"q 100 0 0 100 50 50 cm /Im1 Do Q"),
        ]);
        let (dir, path) = write_temp_pdf("image.pdf", &pdf);
        let backend = HayroBackend::new();
        let xml = backend.pdf_to_xml(&path).expect("pdf_to_xml");
        let out_dir = dir.path().join("images");
        let images = backend.extract_images(&path, &out_dir).expect("images");
        assert_eq!(images.len(), 1, "one raster image expected:\n{xml}");
        let src = xml
            .split("src=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("image src in xml");
        assert_eq!(src, "hayro-img-0001-0001.png");
        assert_eq!(images[0].path.file_name().unwrap(), src);
        assert!(out_dir.join(src).is_file(), "referenced image must exist");
    }
}
