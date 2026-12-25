//! PDF ingestion for BookForge (ROADMAP §9).
//!
//! Layout extraction is delegated to poppler's command-line tools;
//! everything after the `pdftohtml -xml` output is deterministic Rust:
//! line merging, column detection, reading order, paragraph clustering,
//! heading detection, and synthetic-EPUB assembly. The produced EPUB
//! flows through the ordinary BookForge pipeline — this crate is an
//! ingestion front-end, not a parallel translation path.

pub mod bidi;
pub mod convert;
pub mod epub;
#[cfg(feature = "pdf-hayro")]
pub mod hayro_backend;
pub mod image_compress;
pub mod model;
pub mod ocr;
#[cfg(feature = "ocr-rten")]
pub mod ocr_rten;
pub mod parse;
pub mod reconstruct;
pub mod report;
pub mod tools;

pub use convert::{
    ConvertOptions, ConvertOutcome, PdfBackendKind, convert_pdf_with_backend, convert_pdf_with_ocr,
};
#[cfg(feature = "pdf-hayro")]
pub use hayro_backend::HayroBackend;
pub use model::{
    ColumnMode, DocBlock, ImageAsset, ImageRegion, Line, LowConfidenceMode, Page, Span,
};
pub use ocr::{HttpOcrClient, OcrConfig, OcrDialect, OcrEngine, OcrError};
#[cfg(feature = "ocr-rten")]
pub use ocr_rten::{
    DEFAULT_DETECTION_MODEL_URL, DEFAULT_RECOGNITION_MODEL_URL, RtenOcrEngine,
    discover_models as discover_rten_ocr_models, has_embedded_models as has_embedded_ocr_models,
};
pub use parse::parse_pdf2xml;
pub use reconstruct::reconstruct;
pub use report::ConversionReport;
pub use tools::{PopplerBackend, PopplerTools, ToolError};

#[derive(Debug, thiserror::Error)]
pub enum PdfError {
    #[error("poppler tooling: {0}")]
    Tool(#[from] tools::ToolError),

    #[error("pdftohtml XML parse: {0}")]
    Xml(#[from] quick_xml::Error),

    #[error("invalid pdftohtml output: {0}")]
    InvalidInput(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error("zip: {0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("OCR: {0}")]
    Ocr(#[from] ocr::OcrError),
}

pub type Result<T> = std::result::Result<T, PdfError>;
