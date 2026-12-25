// Public-but-`doc(hidden)` test surface: hostile-corpus / property harnesses
// in `tests/` need to drive `validate_archive_metadata`,
// `ArchiveReadBudget::read_entry`, and `read_archive_text` against tiny
// injected bounds instead of the production limits (which would require
// ≥64 MiB fixtures to reach limit territory). Runtime behaviour with
// `DEFAULT_ARCHIVE_LIMITS` is unchanged; see `archive_limits` module docs.
#[doc(hidden)]
pub mod archive_limits;
mod dispatch;
pub mod docx;
pub mod fb2;
mod formats_common;
pub mod generated_epub;
mod packed_notes;
pub mod reader;
pub mod reflow;
pub mod txt;
pub(crate) mod util;
pub mod validate;
pub mod writer;
mod xml_text;

pub use dispatch::{
    EbookFormat, convert_book_to_epub, convert_bytes_to_epub, ebook_format_for_path,
    is_epub_output_path, read_book, read_book_bytes, write_book_translations,
};
pub use docx::{parse_docx_bytes, read_docx, write_docx};
pub use fb2::{
    Fb2WriteOptions, parse_fb2_bytes, parse_fb2_zip_bytes, read_fb2, read_fb2_zip, write_fb2,
    write_fb2_zip,
};
pub use generated_epub::{generated_epub_bytes, write_generated_epub};
pub use reader::{
    EpubInspection, FileTextCoverage, TextCoverage, inspect_epub, read_epub, text_coverage,
};
pub use reflow::{ReflowMergeRecord, ReflowOptions, ReflowOutcome, ReflowReport, reflow_epub};
pub use txt::{parse_text_bytes, read_markdown, read_txt, write_plain_text};
pub use validate::{
    EpubValidationIssue, EpubValidationReport, ValidationSeverity, validate_block_translations,
    validate_translated_epub,
};
pub use writer::{
    RebuildBlockOutcome, RebuildCoverageReport, RebuildOptions, SectionRebuildCoverage,
    epub_language_tag, is_rtl_language_tag, rebuild_epub, rebuild_epub_with_options,
    rebuild_epub_with_report,
};
