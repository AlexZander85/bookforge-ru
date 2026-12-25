//! Pure-Rust local OCR engine powered by `ocrs` + `rten` (MIT/Apache-2.0).
//!
//! Supports Latin-script scans (ideal for EN→RU books) on CPU with zero C++,
//! Python, or GPU dependencies. Models are discovered on disk (`text-detection`
//! and `text-recognition` in `.onnx` or legacy `.rten` format) and are never
//! committed to git.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use image::ImageFormat;
use ocrs::{ImageSource, OcrEngine as OcrsEngine, OcrEngineParams};
use rten::Model;

use crate::ocr::{OcrEngine, OcrError};

pub const DETECTION_MODEL_ONNX: &str = "text-detection.onnx";
pub const RECOGNITION_MODEL_ONNX: &str = "text-recognition.onnx";
pub const DETECTION_MODEL_RTEN: &str = "text-detection.rten";
pub const RECOGNITION_MODEL_RTEN: &str = "text-recognition.rten";

pub const DEFAULT_DETECTION_MODEL_URL: &str =
    "https://ocrs-models.s3-accelerate.amazonaws.com/text-detection.onnx";
pub const DEFAULT_RECOGNITION_MODEL_URL: &str =
    "https://ocrs-models.s3-accelerate.amazonaws.com/text-recognition.onnx";

#[cfg(feature = "embed-models")]
const EMBEDDED_DETECTION_ONNX: &[u8] = include_bytes!("../../../models/text-detection.onnx");
#[cfg(feature = "embed-models")]
const EMBEDDED_RECOGNITION_ONNX: &[u8] = include_bytes!("../../../models/text-recognition.onnx");

pub fn has_embedded_models() -> bool {
    cfg!(feature = "embed-models")
}

/// Resolve `(detection_model, recognition_model)` inside a directory,
/// preferring `.onnx` over legacy `.rten`.
pub fn models_in_dir(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let onnx = (
        dir.join(DETECTION_MODEL_ONNX),
        dir.join(RECOGNITION_MODEL_ONNX),
    );
    if onnx.0.is_file() && onnx.1.is_file() {
        return Some(onnx);
    }
    let rten = (
        dir.join(DETECTION_MODEL_RTEN),
        dir.join(RECOGNITION_MODEL_RTEN),
    );
    if rten.0.is_file() && rten.1.is_file() {
        return Some(rten);
    }
    None
}

/// Auto-discover `ocrs` model files from `BOOKFORGE_OCR_MODELS_DIR`, `./models`,
/// or `<exe_dir>/models` (walking up to 4 ancestors).
pub fn discover_models() -> Option<(PathBuf, PathBuf)> {
    if let Ok(env_dir) = std::env::var("BOOKFORGE_OCR_MODELS_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty()
            && let Some(pair) = models_in_dir(Path::new(trimmed))
        {
            return Some(pair);
        }
    }
    if let Some(pair) = models_in_dir(Path::new("models")) {
        return Some(pair);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        for ancestor in parent.ancestors().take(4) {
            if let Some(pair) = models_in_dir(&ancestor.join("models")) {
                return Some(pair);
            }
        }
    }
    None
}

/// Local pure-Rust [`OcrEngine`] implementation backed by `ocrs` + `rten`.
pub struct RtenOcrEngine {
    engine: OcrsEngine,
    detection_path: PathBuf,
    recognition_path: PathBuf,
}

impl RtenOcrEngine {
    pub fn from_files(
        detection_path: impl Into<PathBuf>,
        recognition_path: impl Into<PathBuf>,
    ) -> Result<Self, OcrError> {
        let detection_path = detection_path.into();
        let recognition_path = recognition_path.into();
        let detection_model = Model::load_file(&detection_path).map_err(|err| {
            OcrError::Provider(format!(
                "failed to load ocrs detection model {}: {err}",
                detection_path.display()
            ))
        })?;
        let recognition_model = Model::load_file(&recognition_path).map_err(|err| {
            OcrError::Provider(format!(
                "failed to load ocrs recognition model {}: {err}",
                recognition_path.display()
            ))
        })?;
        let engine = OcrsEngine::new(OcrEngineParams {
            detection_model: Some(detection_model),
            recognition_model: Some(recognition_model),
            ..Default::default()
        })
        .map_err(|err| OcrError::Provider(format!("failed to initialize ocrs engine: {err}")))?;
        Ok(Self {
            engine,
            detection_path,
            recognition_path,
        })
    }

    pub fn from_static_bytes(
        detection_bytes: &'static [u8],
        recognition_bytes: &'static [u8],
    ) -> Result<Self, OcrError> {
        let detection_model = Model::load_static_slice(detection_bytes).map_err(|err| {
            OcrError::Provider(format!(
                "failed to load embedded ocrs detection model: {err}"
            ))
        })?;
        let recognition_model = Model::load_static_slice(recognition_bytes).map_err(|err| {
            OcrError::Provider(format!(
                "failed to load embedded ocrs recognition model: {err}"
            ))
        })?;
        let engine = OcrsEngine::new(OcrEngineParams {
            detection_model: Some(detection_model),
            recognition_model: Some(recognition_model),
            ..Default::default()
        })
        .map_err(|err| OcrError::Provider(format!("failed to initialize ocrs engine: {err}")))?;
        Ok(Self {
            engine,
            detection_path: PathBuf::from("<embedded:text-detection.onnx>"),
            recognition_path: PathBuf::from("<embedded:text-recognition.onnx>"),
        })
    }

    #[cfg(feature = "embed-models")]
    pub fn from_embedded() -> Result<Self, OcrError> {
        Self::from_static_bytes(EMBEDDED_DETECTION_ONNX, EMBEDDED_RECOGNITION_ONNX)
    }

    pub fn from_models_dir(dir: &Path) -> Result<Self, OcrError> {
        let (det, rec) = models_in_dir(dir).ok_or_else(|| {
            OcrError::Provider(format!(
                "ocrs models not found in {} (expected {DETECTION_MODEL_ONNX} + {RECOGNITION_MODEL_ONNX} or .rten equivalents)",
                dir.display()
            ))
        })?;
        Self::from_files(det, rec)
    }

    /// F54: process-wide cached engine so consecutive PDF/dashboard requests
    /// do not reload the 12 MB ONNX models per conversion.
    pub fn discover_cached() -> Result<&'static Self, OcrError> {
        static CACHE: OnceLock<Result<RtenOcrEngine, String>> = OnceLock::new();
        let entry = CACHE.get_or_init(|| {
            #[cfg(test)]
            CACHED_INIT_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Self::discover().map_err(|err| err.to_string())
        });
        match entry {
            Ok(engine) => Ok(engine),
            Err(message) => Err(OcrError::Provider(message.clone())),
        }
    }

    pub fn discover() -> Result<Self, OcrError> {
        if let Some((det, rec)) = discover_models() {
            return Self::from_files(det, rec);
        }
        #[cfg(feature = "embed-models")]
        {
            Self::from_embedded()
        }
        #[cfg(not(feature = "embed-models"))]
        Err(OcrError::Provider(format!(
            "ocrs models not found (checked BOOKFORGE_OCR_MODELS_DIR and models/). Download:\n  {DEFAULT_DETECTION_MODEL_URL}\n  {DEFAULT_RECOGNITION_MODEL_URL}"
        )))
    }

    pub fn model_paths(&self) -> (&Path, &Path) {
        (&self.detection_path, &self.recognition_path)
    }
}

#[cfg(test)]
static CACHED_INIT_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl OcrEngine for RtenOcrEngine {
    fn ocr_page(&self, image_png: &[u8], page_number: u32) -> Result<String, OcrError> {
        let img = image::load_from_memory_with_format(image_png, ImageFormat::Png)
            .map_err(|err| {
                OcrError::InvalidResponse(format!(
                    "failed to decode PNG for page {page_number}: {err}"
                ))
            })?
            .into_rgb8();
        let source = ImageSource::from_bytes(img.as_raw(), img.dimensions()).map_err(|err| {
            OcrError::InvalidResponse(format!("invalid RGB buffer for page {page_number}: {err}"))
        })?;
        let input = self.engine.prepare_input(source).map_err(|err| {
            OcrError::Provider(format!(
                "ocrs prepare_input failed on page {page_number}: {err}"
            ))
        })?;
        let word_rects = self.engine.detect_words(&input).map_err(|err| {
            OcrError::Provider(format!(
                "ocrs detect_words failed on page {page_number}: {err}"
            ))
        })?;
        let line_rects = self.engine.find_text_lines(&input, &word_rects);
        let line_texts = self
            .engine
            .recognize_text(&input, &line_rects)
            .map_err(|err| {
                OcrError::Provider(format!(
                    "ocrs recognize_text failed on page {page_number}: {err}"
                ))
            })?;
        let lines: Vec<String> = line_texts
            .into_iter()
            .flatten()
            .map(|line| line.to_string())
            .filter(|text| !text.trim().is_empty())
            .collect();
        Ok(lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_in_dir_prefers_onnx_over_rten() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join(DETECTION_MODEL_RTEN), b"det-rten").unwrap();
        std::fs::write(dir.path().join(RECOGNITION_MODEL_RTEN), b"rec-rten").unwrap();
        let (det, rec) = models_in_dir(dir.path()).expect("finds rten pair");
        assert!(det.ends_with(DETECTION_MODEL_RTEN));
        assert!(rec.ends_with(RECOGNITION_MODEL_RTEN));

        std::fs::write(dir.path().join(DETECTION_MODEL_ONNX), b"det-onnx").unwrap();
        std::fs::write(dir.path().join(RECOGNITION_MODEL_ONNX), b"rec-onnx").unwrap();
        let (det, rec) = models_in_dir(dir.path()).expect("prefers onnx pair");
        assert!(det.ends_with(DETECTION_MODEL_ONNX));
        assert!(rec.ends_with(RECOGNITION_MODEL_ONNX));
    }

    #[test]
    fn models_in_dir_returns_none_when_incomplete() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join(DETECTION_MODEL_ONNX), b"det").unwrap();
        assert!(models_in_dir(dir.path()).is_none());
    }

    #[test]
    fn ocr_page_rejects_corrupt_png() {
        let Some((det, rec)) = discover_models() else {
            return;
        };
        let engine = RtenOcrEngine::from_files(det, rec).expect("load ocrs models");
        let err = engine.ocr_page(b"not a png", 1).expect_err("invalid png");
        assert!(matches!(err, OcrError::InvalidResponse(_)));
    }

    #[test]
    fn f54_cached_discover_loads_the_engine_only_once() {
        if discover_models().is_none() && !has_embedded_models() {
            return;
        }
        let first = RtenOcrEngine::discover_cached().expect("cached engine loads");
        let second = RtenOcrEngine::discover_cached().expect("cached engine reuses");
        assert!(
            std::ptr::eq(first, second),
            "must share one OnceLock engine"
        );
        assert_eq!(
            CACHED_INIT_COUNT.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "model init closure must run exactly once"
        );
    }

    #[test]
    fn ocr_page_reads_env_sample_png() {
        let Ok(png_path) = std::env::var("BOOKFORGE_OCR_TEST_PNG") else {
            return;
        };
        let (det, rec) = discover_models().expect("models/ must contain ocrs ONNX models");
        let t0 = std::time::Instant::now();
        let engine = RtenOcrEngine::from_files(det, rec).expect("load ocrs models");
        let load_ms = t0.elapsed().as_millis();
        let png = std::fs::read(&png_path).expect("read sample png");
        let t1 = std::time::Instant::now();
        let text = engine.ocr_page(&png, 1).expect("run ocr_page");
        let ocr_ms = t1.elapsed().as_millis();
        println!("OCRS load={load_ms}ms ocr={ocr_ms}ms\n---\n{text}\n---");
        assert!(text.contains("Chapter 1"), "missing heading in: {text}");
        assert!(text.contains("Shroud"), "missing Shroud in: {text}");
        assert!(text.contains("5:39"), "missing time in: {text}");
    }
}
