//! Plain text (`.txt`) and Markdown (`.md`) reader/writer for the BookForge
//! `Book` IR: blank-line paragraphs, chapter auto-detection (`Chapter N`,
//! `# Heading`, `* * *` dividers) and translation-skipped fenced code blocks.

use crate::formats_common::{
    block_marked_text, collapse_whitespace, mark_plain_text, text_runs_from_pieces, translation_map,
};
use bookforge_core::ir::{
    Block, BlockId, BlockKind, Book, BookFormat, BookId, DomPath, Metadata, Section, SectionId,
    SpineItem,
};
use bookforge_core::{BookforgeError, Result};
use regex::Regex;
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

static CHAPTER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(chapter|глава|part|часть)\s+([0-9]+|[ivxlcdm]+)\b.*$")
        .expect("valid regex")
});
static MD_HEADING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(#{1,6})\s+(.+?)\s*#*\s*$").expect("valid regex"));
static DIVIDER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(?:(?:\*\s*){3,}|[-=_]{3,})\s*$").expect("valid regex"));

fn decode_text_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => {
            let (text, _, _) = encoding_rs::WINDOWS_1251.decode(bytes);
            text.into_owned()
        }
    }
}

struct PlainSection {
    id: SectionId,
    href: String,
    title: Option<String>,
    heading_level: Option<u8>,
    block_ids: Vec<BlockId>,
}

struct PlainBuilder {
    sections: Vec<PlainSection>,
    blocks: Vec<Block>,
}

impl PlainBuilder {
    fn new() -> Self {
        Self {
            sections: Vec::new(),
            blocks: Vec::new(),
        }
    }

    fn start_section(&mut self) {
        let ordinal = self.sections.len();
        self.sections.push(PlainSection {
            id: SectionId(format!("sec_{ordinal:06}")),
            href: format!("text_{ordinal:06}.txt"),
            title: None,
            heading_level: None,
            block_ids: Vec::new(),
        });
    }

    fn ensure_section(&mut self) {
        if self.sections.is_empty() {
            self.start_section();
        }
    }

    fn add_block(&mut self, kind: BlockKind, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        self.ensure_section();
        let ordinal = self.blocks.len();
        let section_id = self.sections.last().expect("section exists").id.clone();
        let block = crate::reader::build_block(
            &section_id,
            ordinal,
            kind,
            DomPath(vec![ordinal]),
            text_runs_from_pieces(ordinal, text),
            Vec::new(),
            collapse_whitespace(text),
        );
        let block_id = block.id.clone();
        self.blocks.push(block);
        let section = self.sections.last_mut().expect("section exists");
        section.block_ids.push(block_id);
        if matches!(kind, BlockKind::Heading(1)) && section.title.is_none() {
            section.title = Some(collapse_whitespace(text));
            section.heading_level = Some(1);
        }
    }

    fn flush_paragraph(&mut self, buffer: &mut Vec<String>) {
        if buffer.is_empty() {
            return;
        }
        let text = buffer
            .iter()
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        buffer.clear();
        if !text.is_empty() {
            self.add_block(BlockKind::Paragraph, &text);
        }
    }

    fn finish(self, title: String, markdown: bool) -> Result<Book> {
        if self.blocks.is_empty() {
            return Err(BookforgeError::InvalidInput(
                "text file contains no translatable paragraphs".to_string(),
            ));
        }
        let mut sections: Vec<Section> = self
            .sections
            .into_iter()
            .enumerate()
            .map(|(index, draft)| Section {
                id: draft.id,
                href: draft.href,
                spine_index: index,
                title: draft.title,
                heading_level: draft.heading_level,
                block_ids: draft.block_ids,
                prev: None,
                next: None,
            })
            .collect();
        for index in 0..sections.len() {
            sections[index].prev = index.checked_sub(1).map(|i| sections[i].id.clone());
            sections[index].next = sections.get(index + 1).map(|s| s.id.clone());
        }
        let spine: Vec<SpineItem> = sections
            .iter()
            .map(|section| SpineItem {
                idref: section.id.0.clone(),
                href: Some(section.href.clone()),
            })
            .collect();
        Ok(Book {
            source_path: None,
            id: BookId("bookforge-text".to_string()),
            format: if markdown {
                BookFormat::Markdown
            } else {
                BookFormat::Txt
            },
            metadata: Metadata {
                title: Some(title),
                creators: Vec::new(),
                language: None,
                annotation: None,
            },
            manifest: Vec::new(),
            spine,
            sections,
            blocks: self.blocks,
        })
    }
}

pub fn parse_text_bytes(bytes: &[u8], title: String, markdown: bool) -> Result<Book> {
    let raw = decode_text_bytes(bytes);
    let mut builder = PlainBuilder::new();
    let mut paragraph: Vec<String> = Vec::new();
    let lines: Vec<&str> = raw.lines().collect();
    let mut index = 0usize;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            builder.flush_paragraph(&mut paragraph);
            index += 1;
            continue;
        }
        if markdown && (trimmed.starts_with("```") || trimmed.starts_with("~~~")) {
            builder.flush_paragraph(&mut paragraph);
            let fence = &trimmed[..3];
            let mut code_lines = Vec::new();
            index += 1;
            while index < lines.len() {
                let candidate = lines[index].trim_start();
                if candidate.starts_with(fence) {
                    index += 1;
                    break;
                }
                code_lines.push(lines[index]);
                index += 1;
            }
            builder.add_block(BlockKind::Code, &code_lines.join("\n"));
            continue;
        }
        if markdown && let Some(caps) = MD_HEADING_RE.captures(trimmed) {
            builder.flush_paragraph(&mut paragraph);
            let level = caps[1].len().min(6) as u8;
            let text = caps[2].trim();
            if level == 1 && !builder.sections.is_empty() {
                builder.start_section();
            }
            builder.ensure_section();
            builder.add_block(BlockKind::Heading(level), text);
            index += 1;
            continue;
        }
        if let Some(caps) = CHAPTER_RE.captures(trimmed) {
            builder.flush_paragraph(&mut paragraph);
            if !builder.sections.is_empty() {
                builder.start_section();
            }
            builder.ensure_section();
            let heading = trimmed.trim_end_matches('#').trim();
            builder.add_block(BlockKind::Heading(1), heading);
            let _ = (&caps[1], &caps[2]);
            index += 1;
            continue;
        }
        if DIVIDER_RE.is_match(trimmed) {
            builder.flush_paragraph(&mut paragraph);
            if !builder.sections.is_empty() {
                builder.start_section();
            }
            index += 1;
            continue;
        }
        paragraph.push(trimmed.to_string());
        index += 1;
    }
    builder.flush_paragraph(&mut paragraph);
    builder.finish(title, markdown)
}

fn default_text_title(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .map(|stem| stem.replace(['_', '-'], " ").trim().to_string())
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| "Untitled".to_string())
}

pub fn read_txt(path: &Path) -> Result<Book> {
    let bytes = fs::read(path).map_err(|err| {
        BookforgeError::InvalidInput(format!("reading TXT {}: {err}", path.display()))
    })?;
    let mut book = parse_text_bytes(&bytes, default_text_title(path), false)?;
    book.source_path = Some(path.to_path_buf());
    Ok(book)
}

pub fn read_markdown(path: &Path) -> Result<Book> {
    let bytes = fs::read(path).map_err(|err| {
        BookforgeError::InvalidInput(format!("reading Markdown {}: {err}", path.display()))
    })?;
    let mut book = parse_text_bytes(&bytes, default_text_title(path), true)?;
    book.source_path = Some(path.to_path_buf());
    Ok(book)
}

fn render_plain_block(block: &Block, translation: Option<&str>, markdown: bool) -> String {
    if matches!(block.kind, BlockKind::Code) {
        let code = block_marked_text(block);
        if markdown {
            return format!("```\n{code}\n```");
        }
        return code;
    }
    let marked = translation
        .map(str::to_string)
        .unwrap_or_else(|| block_marked_text(block));
    let text = mark_plain_text(&marked, &block.inline_marks);
    if text.is_empty() {
        return String::new();
    }
    match block.kind {
        BlockKind::Heading(level) if markdown => {
            format!("{} {}", "#".repeat(usize::from(level).clamp(1, 6)), text)
        }
        _ => text,
    }
}

pub fn write_plain_text(
    book: &Book,
    translations: &[bookforge_core::segment::BlockTranslation],
    output: &Path,
    markdown: bool,
) -> Result<()> {
    let by_block = translation_map(translations);
    let blocks_by_id: std::collections::HashMap<&str, &Block> = book
        .blocks
        .iter()
        .map(|block| (block.id.0.as_str(), block))
        .collect();
    let mut out = String::new();
    let mut sections: Vec<&Section> = book.sections.iter().collect();
    sections.sort_by_key(|section| section.spine_index);
    for (section_index, section) in sections.iter().enumerate() {
        let section_blocks: Vec<&Block> = section
            .block_ids
            .iter()
            .filter_map(|id| blocks_by_id.get(id.0.as_str()).copied())
            .collect();
        if section_index > 0 {
            let starts_with_chapter = section_blocks
                .first()
                .is_some_and(|block| matches!(block.kind, BlockKind::Heading(1)));
            if !starts_with_chapter {
                if !out.ends_with("\n\n") {
                    out.push('\n');
                }
                out.push_str("* * *\n\n");
            }
        }
        for block in &section_blocks {
            let translation = by_block.get(block.id.0.as_str()).copied();
            let rendered = render_plain_block(block, translation, markdown);
            if rendered.trim().is_empty() {
                continue;
            }
            out.push_str(&rendered);
            out.push_str("\n\n");
        }
    }
    let result = out.trim_end().to_string() + "\n";
    let (staged, mut file) = crate::util::create_sibling_work_file(output, "text")?;
    use std::io::Write as _;
    if let Err(err) = file
        .write_all(result.as_bytes())
        .and_then(|_| file.sync_all())
    {
        let _ = fs::remove_file(&staged);
        return Err(BookforgeError::InvalidInput(format!(
            "writing text {}: {err}",
            output.display()
        )));
    }
    drop(file);
    if let Err(err) = crate::util::commit_staged_output(&staged, output) {
        let _ = fs::remove_file(&staged);
        return Err(err);
    }
    Ok(())
}
