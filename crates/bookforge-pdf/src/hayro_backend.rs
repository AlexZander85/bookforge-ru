//! Pure-Rust PDF backend powered by `hayro` (Apache-2.0 OR MIT).
//!
//! Implements [`PopplerBackend`] completely in-process with zero external
//! binaries (`pdftohtml`, `pdftotext`, `pdfimages`, `pdftoppm`), zero C++,
//! and `#![forbid(unsafe_code)]` inside the `hayro` rasterizer.

use std::{
    collections::HashMap,
    fs,
    io::Cursor,
    path::{Path, PathBuf},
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

#[derive(Debug, Default, Clone, Copy)]
pub struct HayroBackend;

impl HayroBackend {
    pub fn new() -> Self {
        Self
    }
}

fn load_pdf(pdf_path: &Path) -> Result<Pdf, ToolError> {
    let bytes = fs::read(pdf_path)?;
    Pdf::new(bytes).map_err(|err| ToolError::Failed {
        tool: "hayro",
        code: None,
        stderr: format!("failed to parse PDF {}: {err:?}", pdf_path.display()),
    })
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
fn collect_type1_run_styles(page: &hayro::hayro_syntax::page::Page<'_>) -> Vec<(bool, bool)> {
    use hayro::hayro_syntax::content::ops::TypedInstruction;
    let resources = page.resources();
    let mut style_cache: HashMap<Vec<u8>, (bool, bool)> = HashMap::new();
    let mut cur_style = (false, false);
    let mut runs = Vec::new();
    let mut ops = page.typed_operations();
    while let Some(op) = ops.next() {
        match op {
            TypedInstruction::TextFont(tf) => {
                let key = tf.0.as_ref().to_vec();
                cur_style = *style_cache.entry(key).or_insert_with(|| {
                    resources
                        .get_font(tf.0)
                        .map(|d| font_style_from_dict(&d))
                        .unwrap_or((false, false))
                });
            }
            TypedInstruction::ShowText(_)
            | TypedInstruction::ShowTexts(_)
            | TypedInstruction::NextLineAndShowText(_)
            | TypedInstruction::ShowTextWithParameters(_) => {
                runs.push(cur_style);
            }
            _ => {}
        }
    }
    runs
}

#[derive(Debug, Clone)]
struct CapturedImage {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    src: String,
}

type ExtractedRaster = (u32, u32, DynamicImage);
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
    extracted: Vec<(u32, u32, DynamicImage)>,
    capture_pixels: bool,
    page_number: u32,
    outline_style_cache: HashMap<u128, (bool, bool)>,
    stream_run_styles: Vec<(bool, bool)>,
    stream_run_index: usize,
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
        _: &DrawMode,
    ) {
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
        let src = format!("hayro-{}_{idx}.png", self.page_number);
        self.images.push(CapturedImage {
            left,
            top,
            width,
            height,
            src,
        });
        if self.capture_pixels {
            raster.with_rgba(
                |color_data, alpha_data| {
                    if let Some(dyn_img) = image_data_to_dynamic(color_data, alpha_data) {
                        self.extracted
                            .push((dyn_img.width(), dyn_img.height(), dyn_img));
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
        let pdf = load_pdf(pdf_path)?;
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
        let pdf = load_pdf(pdf_path)?;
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
        let pdf = load_pdf(pdf_path)?;
        let cache = InterpreterCache::new();
        let settings = InterpreterSettings::default();
        let mut results = Vec::new();
        let mut global_index = 0usize;

        for (idx, page) in pdf.pages().iter().enumerate() {
            let page_number = (idx + 1) as u32;
            let (_, _, _, _, extracted) = collect_page(page, page_number, &cache, &settings, true);
            for (pw, ph, img) in extracted {
                let file_name = format!("hayro-img-{:04}.png", global_index + 1);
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
        let pdf = load_pdf(pdf_path)?;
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
}
