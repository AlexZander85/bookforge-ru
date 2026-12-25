//! FictionBook 2.0/2.1 (`FB2`) reader/writer for the BookForge `Book` IR.

use crate::formats_common::{
    MarkerPiece, block_marked_text, collapse_whitespace, translation_map, walk_markers,
    xml_escape_attr, xml_escape_text,
};
use crate::util::{
    attr_value_unescaped, commit_staged_output, create_sibling_work_file, deterministic_zip_time,
    local_name,
};
use bookforge_core::ir::{
    Block, BlockId, BlockKind, Book, BookFormat, BookId, DomPath, InlineMark, Metadata, Resource,
    Section, SectionId, SpineItem, TextRun,
};
use bookforge_core::{BookforgeError, Result};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use std::collections::HashMap;
use std::fs;
use std::io::{Read as _, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const MAX_FB2_BYTES: usize = 64 * 1024 * 1024;

fn decode_xml_bytes(bytes: &[u8]) -> Result<String> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8(bytes[3..].to_vec())
            .map_err(|err| BookforgeError::InvalidInput(format!("invalid UTF-8 FB2: {err}")));
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (text, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        return Ok(text.into_owned());
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (text, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        return Ok(text.into_owned());
    }
    let head_len = bytes.len().min(512);
    let head = String::from_utf8_lossy(&bytes[..head_len]);
    let lower = head.to_ascii_lowercase();
    let declared = lower
        .split("encoding")
        .nth(1)
        .and_then(|rest| {
            let rest = rest.trim_start().strip_prefix('=')?.trim_start();
            let quote = rest.chars().next()?;
            if quote != '"' && quote != '\'' {
                return None;
            }
            let rest = &rest[quote.len_utf8()..];
            rest.find(quote).map(|end| rest[..end].to_string())
        })
        .unwrap_or_default();
    if matches!(
        declared.as_str(),
        "windows-1251" | "cp1251" | "windows1251" | "x-cp1251"
    ) {
        let (text, _, _) = encoding_rs::WINDOWS_1251.decode(bytes);
        return Ok(text.into_owned());
    }
    if matches!(declared.as_str(), "utf-16" | "utf-16le") {
        let (text, _, _) = encoding_rs::UTF_16LE.decode(bytes);
        return Ok(text.into_owned());
    }
    if declared == "utf-16be" {
        let (text, _, _) = encoding_rs::UTF_16BE.decode(bytes);
        return Ok(text.into_owned());
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text.to_string()),
        Err(_) => {
            let (text, _, _) = encoding_rs::WINDOWS_1251.decode(bytes);
            Ok(text.into_owned())
        }
    }
}

fn local_name_string(name: &[u8]) -> String {
    String::from_utf8_lossy(local_name(name)).into_owned()
}

#[derive(Default)]
struct AuthorDraft {
    first: String,
    middle: String,
    last: String,
}

#[derive(Default)]
struct BinaryDraft {
    id: String,
    media_type: String,
    data: String,
}

#[derive(Clone)]
enum CaptureKind {
    Heading(u8),
    Block(BlockKind),
}

struct Capture {
    tag: String,
    depth: usize,
    kind: CaptureKind,
    runs: Vec<TextRun>,
    marks: Vec<InlineMark>,
    visible: String,
    next_run: usize,
    next_marker: usize,
    marker_stack: Vec<String>,
    last_run_is_marker: bool,
}

impl Capture {
    fn new(tag: String, depth: usize, kind: CaptureKind) -> Self {
        Self {
            tag,
            depth,
            kind,
            runs: Vec::new(),
            marks: Vec::new(),
            visible: String::new(),
            next_run: 0,
            next_marker: 0,
            marker_stack: Vec::new(),
            last_run_is_marker: false,
        }
    }

    fn marker_run(&mut self, token: String) {
        self.runs.push(TextRun {
            id: format!("r{}_{:03}", self.depth, self.next_run),
            text: token,
        });
        self.next_run += 1;
        self.last_run_is_marker = true;
    }

    fn push_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.visible.push_str(text);
        if !self.last_run_is_marker
            && let Some(last) = self.runs.last_mut()
        {
            last.text.push_str(text);
            return;
        }
        self.runs.push(TextRun {
            id: format!("r{}_{:03}", self.depth, self.next_run),
            text: text.to_string(),
        });
        self.next_run += 1;
        self.last_run_is_marker = false;
    }

    fn open_inline(&mut self, kind: String) {
        self.next_marker += 1;
        let id = format!("m{}", self.next_marker);
        self.marks.push(InlineMark {
            id: id.clone(),
            kind,
        });
        self.marker_run(format!("<{id}>"));
        self.marker_stack.push(id);
    }

    fn close_inline(&mut self) {
        if let Some(id) = self.marker_stack.pop() {
            self.marker_run(format!("</{id}>"));
        }
    }

    fn empty_inline(&mut self, kind: String) {
        self.next_marker += 1;
        let id = format!("r{}", self.next_marker);
        self.marks.push(InlineMark {
            id: id.clone(),
            kind,
        });
        self.marker_run(format!("<{id}/>"));
    }

    fn finish(mut self) -> Option<Capture> {
        self.runs.retain(|run| !run.text.is_empty());
        if let Some(first) = self.runs.first_mut() {
            first.text = first.text.trim_start().to_string();
        }
        if let Some(last) = self
            .runs
            .iter_mut()
            .rev()
            .find(|run| !run.text.starts_with('<'))
        {
            last.text = last.text.trim_end().to_string();
        }
        self.runs.retain(|run| !run.text.is_empty());
        if !self.runs.iter().any(|run| !run.text.starts_with('<')) {
            return None;
        }
        Some(self)
    }
}

struct SectionDraft {
    id: SectionId,
    href: String,
    title: Option<String>,
    heading_level: Option<u8>,
    block_ids: Vec<BlockId>,
}

struct Fb2State {
    title: String,
    creators: Vec<String>,
    lang: String,
    authors: Vec<AuthorDraft>,
    annotation: String,
    binaries: Vec<BinaryDraft>,
    sections: Vec<SectionDraft>,
    section_stack: Vec<usize>,
    body_notes: Vec<bool>,
    blocks: Vec<Block>,
    stack: Vec<String>,
    capture: Option<Capture>,
    title_capture_depth: Option<usize>,
}

impl Fb2State {
    fn new() -> Self {
        Self {
            title: String::new(),
            creators: Vec::new(),
            lang: String::new(),
            authors: Vec::new(),
            annotation: String::new(),
            binaries: Vec::new(),
            sections: Vec::new(),
            section_stack: Vec::new(),
            body_notes: Vec::new(),
            blocks: Vec::new(),
            stack: Vec::new(),
            capture: None,
            title_capture_depth: None,
        }
    }

    fn in_description(&self) -> bool {
        self.stack.iter().any(|name| name == "description")
    }

    fn in_annotation(&self) -> bool {
        self.stack.iter().any(|name| name == "annotation")
    }

    fn in_title_info(&self) -> bool {
        self.stack.iter().any(|name| name == "title-info")
    }

    fn in_binary(&self) -> bool {
        self.stack.iter().any(|name| name == "binary")
    }

    fn current_section(&mut self) -> Option<&mut SectionDraft> {
        let index = *self.section_stack.last()?;
        self.sections.get_mut(index)
    }

    fn capture_inline_kind(tag: &str, element: &BytesStart<'_>) -> Option<String> {
        match tag {
            "emphasis" => Some("emphasis".to_string()),
            "strong" => Some("strong".to_string()),
            "strikethrough" => Some("strikethrough".to_string()),
            "sub" => Some("sub".to_string()),
            "sup" => Some("sup".to_string()),
            "code" => Some("code".to_string()),
            "a" => {
                let href = attr_value_unescaped(element, b"href")
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                Some(if href.is_empty() {
                    "a".to_string()
                } else {
                    format!("a:{href}")
                })
            }
            _ => None,
        }
    }

    fn block_kind_for(tag: &str, stack: &[String]) -> Option<BlockKind> {
        match tag {
            "p" => {
                if stack
                    .iter()
                    .any(|name| name == "epigraph" || name == "cite")
                {
                    Some(BlockKind::Quote)
                } else {
                    Some(BlockKind::Paragraph)
                }
            }
            "subtitle" => Some(BlockKind::Heading(3)),
            "v" => Some(BlockKind::Paragraph),
            "td" | "th" => Some(BlockKind::TableCell),
            "code" => Some(BlockKind::Code),
            _ => None,
        }
    }
}

fn is_inline_tag(tag: &str) -> bool {
    matches!(
        tag,
        "emphasis" | "strong" | "strikethrough" | "sub" | "sup" | "code" | "a"
    )
}

fn route_text(state: &mut Fb2State, text: &str) {
    if state.in_binary() {
        if let Some(binary) = state.binaries.last_mut() {
            binary
                .data
                .extend(text.chars().filter(|ch| !ch.is_whitespace()));
        }
    } else if state.in_description() {
        handle_metadata_text(state, text);
    } else if let Some(capture) = state.capture.as_mut() {
        capture.push_text(text);
    }
}

fn parse_fb2_str(xml: &str) -> Result<Book> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut state = Fb2State::new();
    let mut pending_event: Option<Event<'_>> = None;

    loop {
        let event = match pending_event.take() {
            Some(event) => event,
            None => reader.read_event()?,
        };
        match event {
            Event::Start(element) => {
                let tag = local_name_string(element.name().as_ref().as_bytes());
                state.stack.push(tag.clone());
                let depth = state.stack.len();

                if tag == "author" && state.in_title_info() {
                    state.authors.push(AuthorDraft::default());
                } else if tag == "binary" {
                    let id = attr_value_unescaped(&element, b"id")
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let media_type = attr_value_unescaped(&element, b"content-type")
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| "application/octet-stream".to_string());
                    state.binaries.push(BinaryDraft {
                        id,
                        media_type,
                        data: String::new(),
                    });
                } else if tag == "body" {
                    let body_name = attr_value_unescaped(&element, b"name")
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    state
                        .body_notes
                        .push(body_name.eq_ignore_ascii_case("notes"));
                } else if tag == "section" && !state.in_description() {
                    let id_attr = attr_value_unescaped(&element, b"id")
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let ordinal = state.sections.len();
                    let notes = state.body_notes.last().copied().unwrap_or(false);
                    let section_id = SectionId(format!("sec_{ordinal:06}"));
                    let href = if notes {
                        format!(
                            "note:{}",
                            if id_attr.is_empty() {
                                format!("n{}", ordinal + 1)
                            } else {
                                id_attr
                            }
                        )
                    } else {
                        format!("fb2_{ordinal:06}.fb2")
                    };
                    state.sections.push(SectionDraft {
                        id: section_id,
                        href,
                        title: None,
                        heading_level: None,
                        block_ids: Vec::new(),
                    });
                    state.section_stack.push(ordinal);
                } else if state.capture.is_none()
                    && state.title_capture_depth.is_none()
                    && tag == "title"
                    && !state.in_description()
                    && !state.in_binary()
                {
                    let level = state
                        .current_section()
                        .map(|section| if section.block_ids.is_empty() { 1 } else { 2 })
                        .unwrap_or(1);
                    state.capture = Some(Capture::new(
                        tag.clone(),
                        depth,
                        CaptureKind::Heading(level),
                    ));
                    state.title_capture_depth = Some(depth);
                } else if let Some(capture) = state.capture.as_mut() {
                    if state.title_capture_depth.is_some() {
                        if let Some(kind) = Fb2State::capture_inline_kind(&tag, &element) {
                            capture.open_inline(kind);
                        }
                    } else if let Some(kind) = Fb2State::capture_inline_kind(&tag, &element) {
                        capture.open_inline(kind);
                    }
                } else if state.title_capture_depth.is_none()
                    && !state.in_description()
                    && !state.in_binary()
                    && tag != "image"
                    && let Some(kind) = Fb2State::block_kind_for(&tag, &state.stack[..depth - 1])
                {
                    state.capture =
                        Some(Capture::new(tag.clone(), depth, CaptureKind::Block(kind)));
                } else if tag == "image" && state.capture.is_none() {
                    // Standalone inline image outside a paragraph is not a
                    // translatable block; cover images live in manifest.
                }
            }
            Event::Empty(element) => {
                let tag = local_name_string(element.name().as_ref().as_bytes());
                if tag == "image" {
                    let href = attr_value_unescaped(&element, b"href")
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    if let Some(capture) = state.capture.as_mut() {
                        let target = href.trim_start_matches('#').to_string();
                        capture.empty_inline(format!("image:{target}"));
                    }
                } else if tag == "empty-line" {
                    // Scene break: no translatable text.
                }
            }
            event @ (Event::Text(_) | Event::CData(_) | Event::GeneralRef(_)) => {
                let chunk = crate::xml_text::read_text_chunk(event, &mut reader)?;
                pending_event = Some(chunk.next);
                route_text(&mut state, &chunk.text);
            }
            Event::End(end) => {
                let tag = local_name_string(end.name().as_ref().as_bytes());
                let depth = state.stack.len();
                let capture_at_depth = state
                    .capture
                    .as_ref()
                    .is_some_and(|capture| capture.depth == depth);
                if depth > state.capture.as_ref().map_or(0, |capture| capture.depth)
                    && is_inline_tag(&tag)
                    && let Some(capture) = state.capture.as_mut()
                {
                    capture.close_inline();
                } else if capture_at_depth {
                    let capture = state.capture.take().expect("checked above");
                    let is_title = state.title_capture_depth == Some(depth);
                    let was_title = capture.tag == "title" || is_title;
                    if let Some(capture) = capture.finish() {
                        let visible = collapse_whitespace(&capture.visible);
                        if !visible.is_empty() {
                            let section_id =
                                state.current_section().map(|section| section.id.clone());
                            if let Some(section_id) = section_id {
                                let ordinal = state.blocks.len();
                                let kind = match capture.kind {
                                    CaptureKind::Heading(level) => BlockKind::Heading(level),
                                    CaptureKind::Block(kind) => kind,
                                };
                                let block = crate::reader::build_block(
                                    &section_id,
                                    ordinal,
                                    kind,
                                    DomPath(vec![ordinal]),
                                    capture.runs,
                                    capture.marks,
                                    visible.clone(),
                                );
                                let block_id = block.id.clone();
                                state.blocks.push(block);
                                if let Some(section) = state.current_section() {
                                    section.block_ids.push(block_id);
                                    if was_title && section.title.is_none() {
                                        section.title = Some(visible);
                                        if let BlockKind::Heading(level) = kind {
                                            section.heading_level = Some(level);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if is_title {
                        state.title_capture_depth = None;
                    }
                }

                if tag == "section" {
                    state.section_stack.pop();
                } else if tag == "body" {
                    state.body_notes.pop();
                } else if tag == "author"
                    && state.in_title_info()
                    && let Some(author) = state.authors.pop()
                {
                    let mut parts = Vec::new();
                    for part in [author.first, author.middle, author.last] {
                        let part = part.trim();
                        if !part.is_empty() {
                            parts.push(part.to_string());
                        }
                    }
                    if !parts.is_empty() {
                        state.creators.push(parts.join(" "));
                    }
                }
                state.stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
    }

    let metadata = Metadata {
        title: {
            let title = state.title.trim();
            if title.is_empty() {
                None
            } else {
                Some(title.to_string())
            }
        },
        creators: state
            .creators
            .iter()
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .collect(),
        language: {
            let lang = state.lang.trim();
            if lang.is_empty() {
                None
            } else {
                Some(lang.to_string())
            }
        },
        annotation: {
            let annotation = collapse_whitespace(&state.annotation);
            if annotation.is_empty() {
                None
            } else {
                Some(annotation)
            }
        },
    };

    let mut sections: Vec<Section> = state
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

    let manifest: Vec<Resource> = state
        .binaries
        .into_iter()
        .map(|binary| Resource {
            id: binary.id,
            href: format!("data:{};base64,{}", binary.media_type, binary.data),
            media_type: binary.media_type,
            properties: Vec::new(),
        })
        .collect();
    let spine: Vec<SpineItem> = sections
        .iter()
        .map(|section| SpineItem {
            idref: section.id.0.clone(),
            href: Some(section.href.clone()),
        })
        .collect();

    if state.blocks.is_empty() {
        return Err(BookforgeError::InvalidInput(
            "FB2 contains no translatable text blocks".to_string(),
        ));
    }

    let format = BookFormat::Fb2;
    Ok(Book {
        source_path: None,
        id: BookId("bookforge-fb2".to_string()),
        format,
        metadata,
        manifest,
        spine,
        sections,
        blocks: state.blocks,
    })
}

fn handle_metadata_text(state: &mut Fb2State, text: &str) {
    if !state.in_description() || !state.in_title_info() {
        return;
    }
    let last = state.stack.last().map(String::as_str).unwrap_or("");
    match last {
        "book-title" => state.title.push_str(text),
        "lang" => state.lang.push_str(text),
        "first-name" => {
            if let Some(author) = state.authors.last_mut() {
                author.first.push_str(text);
            }
        }
        "middle-name" => {
            if let Some(author) = state.authors.last_mut() {
                author.middle.push_str(text);
            }
        }
        "last-name" => {
            if let Some(author) = state.authors.last_mut() {
                author.last.push_str(text);
            }
        }
        _ => {}
    }
    if state.in_annotation() {
        state.annotation.push_str(text);
    }
}

pub fn parse_fb2_bytes(bytes: &[u8]) -> Result<Book> {
    let xml = decode_xml_bytes(bytes)?;
    parse_fb2_str(&xml)
}

pub fn read_fb2(path: &Path) -> Result<Book> {
    let bytes = fs::read(path).map_err(|err| {
        BookforgeError::InvalidInput(format!("reading FB2 {}: {err}", path.display()))
    })?;
    let mut book = parse_fb2_bytes(&bytes)?;
    book.source_path = Some(path.to_path_buf());
    Ok(book)
}

pub fn read_fb2_zip(path: &Path) -> Result<Book> {
    let bytes = fs::read(path).map_err(|err| {
        BookforgeError::InvalidInput(format!("reading FB2 zip {}: {err}", path.display()))
    })?;
    let mut book = parse_fb2_zip_bytes(&bytes)?;
    book.source_path = Some(path.to_path_buf());
    Ok(book)
}

pub fn parse_fb2_zip_bytes(bytes: &[u8]) -> Result<Book> {
    let mut archive = ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|err| BookforgeError::InvalidInput(format!("invalid FB2 zip: {err}")))?;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|err| BookforgeError::InvalidInput(format!("FB2 zip entry: {err}")))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry
            .name()
            .map_err(|err| BookforgeError::InvalidInput(format!("FB2 zip entry name: {err}")))?
            .to_lowercase();
        if !name.ends_with(".fb2") {
            continue;
        }
        let mut inner = Vec::new();
        (&mut entry)
            .take(MAX_FB2_BYTES as u64)
            .read_to_end(&mut inner)
            .map_err(|err| BookforgeError::InvalidInput(format!("reading FB2 zip entry: {err}")))?;
        return parse_fb2_bytes(&inner);
    }
    Err(BookforgeError::InvalidInput(
        "FB2 zip has no .fb2 entry".to_string(),
    ))
}

#[derive(Debug, Clone, Default)]
pub struct Fb2WriteOptions {
    pub target_language: Option<String>,
    pub creator: Option<String>,
}

fn fb2_inline_tag(kind: &str) -> Option<&'static str> {
    let base = kind.split(':').next().unwrap_or(kind);
    match base {
        "emphasis" | "em" => Some("emphasis"),
        "strong" => Some("strong"),
        "strikethrough" | "strike" => Some("strikethrough"),
        "sub" => Some("sub"),
        "sup" => Some("sup"),
        "code" => Some("code"),
        "a" => Some("a"),
        _ => None,
    }
}

fn render_fb2_inline(text: &str, marks: &[InlineMark]) -> String {
    let mut out = String::new();
    let mut open_tags: Vec<&'static str> = Vec::new();
    walk_markers(text, marks, |piece| match piece {
        MarkerPiece::Text(fragment) => out.push_str(&xml_escape_text(fragment)),
        MarkerPiece::Open { kind, .. } => {
            if let Some(tag) = fb2_inline_tag(kind) {
                if tag == "a" && kind.starts_with("a:") {
                    let href = kind.trim_start_matches("a:");
                    out.push_str(&format!("<a l:href=\"{}\">", xml_escape_attr(href)));
                } else {
                    out.push_str(&format!("<{tag}>"));
                }
                open_tags.push(tag);
            }
        }
        MarkerPiece::Close => {
            if let Some(tag) = open_tags.pop() {
                out.push_str(&format!("</{tag}>"));
            }
        }
        MarkerPiece::Empty { kind, .. } => {
            let base = kind.split(':').next().unwrap_or(kind);
            if base == "image" || kind.starts_with("image:") {
                let target = kind.strip_prefix("image:").unwrap_or("");
                let target = if target.starts_with('#') || target.is_empty() {
                    target.to_string()
                } else {
                    format!("#{target}")
                };
                out.push_str(&format!("<image l:href=\"{}\"/>", xml_escape_attr(&target)));
            } else {
                out.push_str("<empty-line/>");
            }
        }
    });
    out
}

fn render_fb2_block(block: &Block, translation: Option<&str>, as_title: bool) -> String {
    let original = block_marked_text(block);
    let marked = translation.unwrap_or(&original);
    let inline = render_fb2_inline(marked, &block.inline_marks);
    if as_title {
        format!("<title><p>{inline}</p></title>")
    } else {
        match block.kind {
            BlockKind::Heading(level) if level <= 1 => format!("<title><p>{inline}</p></title>"),
            BlockKind::Heading(_) => format!("<subtitle>{inline}</subtitle>"),
            BlockKind::Quote => format!("<epigraph><p>{inline}</p></epigraph>"),
            BlockKind::Code => format!("<p>{inline}</p>"),
            _ => format!("<p>{inline}</p>"),
        }
    }
}

fn build_fb2_xml(
    book: &Book,
    translations: &[bookforge_core::segment::BlockTranslation],
    options: &Fb2WriteOptions,
) -> String {
    let by_block = translation_map(translations);
    let title = book.metadata.title.as_deref().unwrap_or("Untitled");
    let language = options
        .target_language
        .as_deref()
        .or(book.metadata.language.as_deref())
        .unwrap_or("ru");
    let creators: Vec<String> = if let Some(creator) = options.creator.as_deref() {
        vec![creator.to_string()]
    } else if !book.metadata.creators.is_empty() {
        book.metadata.creators.clone()
    } else {
        vec!["Unknown".to_string()]
    };

    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<FictionBook xmlns=\"http://www.gribuser.ru/xml/fictionbook/2.0\" xmlns:l=\"http://www.w3.org/1999/xlink\">\n");
    xml.push_str("<description><title-info>\n");
    xml.push_str("<genre>prose</genre>\n");
    for creator in &creators {
        xml.push_str("<author><first-name>");
        xml.push_str(&xml_escape_text(creator));
        xml.push_str("</first-name></author>\n");
    }
    xml.push_str("<book-title>");
    xml.push_str(&xml_escape_text(title));
    xml.push_str("</book-title>\n<lang>");
    xml.push_str(&xml_escape_text(language));
    xml.push_str("</lang>\n");
    if let Some(annotation) = book.metadata.annotation.as_deref()
        && !annotation.trim().is_empty()
    {
        xml.push_str("<annotation><p>");
        xml.push_str(&xml_escape_text(annotation.trim()));
        xml.push_str("</p></annotation>\n");
    }
    xml.push_str("</title-info></description>\n");

    let blocks_by_id: HashMap<&str, &Block> = book
        .blocks
        .iter()
        .map(|block| (block.id.0.as_str(), block))
        .collect();
    let mut ordered_sections: Vec<&Section> = book.sections.iter().collect();
    if ordered_sections.is_empty() {
        // Fallback: one synthetic section for orphan blocks.
        xml.push_str("<body>\n<section>\n");
        for block in &book.blocks {
            let text = by_block.get(block.id.0.as_str()).copied();
            xml.push_str(&render_fb2_block(block, text, false));
            xml.push('\n');
        }
        xml.push_str("</section>\n</body>\n");
    } else {
        ordered_sections.sort_by_key(|section| section.spine_index);
        let mut wrote_body_header = false;
        let mut notes_open = false;
        for section in ordered_sections {
            let is_notes = section.href.starts_with("note:") || section.href.starts_with('#');
            if is_notes {
                if !notes_open {
                    if wrote_body_header {
                        xml.push_str("</body>\n");
                        wrote_body_header = false;
                    }
                    xml.push_str("<body name=\"notes\">\n");
                    notes_open = true;
                }
            } else {
                if notes_open {
                    xml.push_str("</body>\n");
                    notes_open = false;
                }
                if !wrote_body_header {
                    xml.push_str("<body>\n");
                    wrote_body_header = true;
                }
            }
            let section_attr = if is_notes {
                let id = section
                    .href
                    .trim_start_matches("note:")
                    .trim_start_matches('#');
                format!(" id=\"{}\"", xml_escape_attr(id))
            } else {
                String::new()
            };
            xml.push_str(&format!("<section{section_attr}>\n"));
            let mut title_emitted = false;
            for block_id in &section.block_ids {
                let Some(block) = blocks_by_id.get(block_id.0.as_str()) else {
                    continue;
                };
                let text = by_block.get(block.id.0.as_str()).copied();
                let is_title = !title_emitted
                    && matches!(block.kind, BlockKind::Heading(1) | BlockKind::Heading(2));
                xml.push_str(&render_fb2_block(block, text, is_title));
                xml.push('\n');
                if is_title {
                    title_emitted = true;
                }
            }
            xml.push_str("</section>\n");
        }
        if notes_open || wrote_body_header {
            xml.push_str("</body>\n");
        }
    }

    for resource in &book.manifest {
        if let Some(rest) = resource.href.strip_prefix("data:") {
            let Some((meta, data)) = rest.split_once(";base64,") else {
                continue;
            };
            let media_type = if resource.media_type.is_empty() {
                meta
            } else {
                resource.media_type.as_str()
            };
            xml.push_str(&format!(
                "<binary id=\"{}\" content-type=\"{}\">{}</binary>\n",
                xml_escape_attr(&resource.id),
                xml_escape_attr(media_type),
                data
            ));
        }
    }
    xml.push_str("</FictionBook>\n");
    xml
}

pub fn write_fb2(
    book: &Book,
    translations: &[bookforge_core::segment::BlockTranslation],
    output: &Path,
    options: &Fb2WriteOptions,
) -> Result<()> {
    let xml = build_fb2_xml(book, translations, options);
    let (staged, mut file) = create_sibling_work_file(output, "fb2")?;
    if let Err(err) = file.write_all(xml.as_bytes()).and_then(|_| file.sync_all()) {
        let _ = fs::remove_file(&staged);
        return Err(BookforgeError::InvalidInput(format!(
            "writing FB2 {}: {err}",
            output.display()
        )));
    }
    drop(file);
    if let Err(err) = commit_staged_output(&staged, output) {
        let _ = fs::remove_file(&staged);
        return Err(err);
    }
    Ok(())
}

pub fn write_fb2_zip(
    book: &Book,
    translations: &[bookforge_core::segment::BlockTranslation],
    output: &Path,
    options: &Fb2WriteOptions,
) -> Result<()> {
    let xml = build_fb2_xml(book, translations, options);
    let stem = output
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| {
            name.strip_suffix(".fb2.zip")
                .or_else(|| name.strip_suffix(".zip"))
        })
        .unwrap_or("book");
    let inner_name = format!("{stem}.fb2");
    let (staged, file) = create_sibling_work_file(output, "fb2zip")?;
    let zip_result: std::result::Result<(), String> = (|| {
        let mut writer = ZipWriter::new(file);
        let file_options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(deterministic_zip_time());
        writer
            .start_file(inner_name.as_str(), file_options)
            .map_err(|err| err.to_string())?;
        writer
            .write_all(xml.as_bytes())
            .map_err(|err| err.to_string())?;
        writer.finish().map_err(|err| err.to_string())?;
        Ok(())
    })();
    if let Err(err) = zip_result {
        let _ = fs::remove_file(&staged);
        return Err(BookforgeError::InvalidInput(format!(
            "writing FB2 zip {}: {err}",
            output.display()
        )));
    }
    if let Err(err) = commit_staged_output(&staged, output) {
        let _ = fs::remove_file(&staged);
        return Err(err);
    }
    Ok(())
}
