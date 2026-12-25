//! OOXML DOCX (`word/document.xml`) reader + style-preserving rebuilder.
//!
//! Reading maps every non-empty `<w:p>` to a `Block` (Heading 1-3 via
//! `word/styles.xml`, bold/italic/underline runs as inline markers, table
//! cells marked). Writing patches only `<w:t>` text nodes of the original
//! archive, preserving tables, images, paragraph styles and run properties.

use crate::formats_common::{
    MarkerPiece, attr_value, block_marked_text, collapse_whitespace, walk_markers, xml_escape_text,
};
use crate::util::{commit_staged_output, create_sibling_work_file, deterministic_zip_time};
use bookforge_core::ir::{
    Block, BlockId, BlockKind, Book, BookFormat, BookId, DomPath, InlineMark, Metadata, Section,
    SectionId, SpineItem, TextRun,
};
use bookforge_core::{BookforgeError, Result};
use quick_xml::events::{BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const MAX_DOCX_XML: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct StyleBits {
    b: bool,
    i: bool,
    u: bool,
}

fn apply_style_bits(style: &mut StyleBits, tag: &str, on: bool) {
    match tag {
        "b" | "strong" => style.b = on,
        "i" | "em" | "emphasis" => style.i = on,
        "u" | "underline" => style.u = on,
        _ => {}
    }
}

#[derive(Clone, Debug)]
struct RunSlot {
    style: StyleBits,
}

fn read_zip_bytes(archive: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Option<Vec<u8>> {
    let mut entry = archive.by_name(name).ok()?;
    let mut bytes = Vec::new();
    entry
        .by_ref()
        .take(MAX_DOCX_XML as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

fn parse_core_metadata(xml: &str) -> (Option<String>, Vec<String>) {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut title = String::new();
    let mut creators = Vec::new();
    let mut current: Option<&'static str> = None;
    let mut buffer = String::new();
    while let Ok(event) = reader.read_event() {
        match event {
            Event::Start(start) => {
                let name = String::from_utf8_lossy(crate::util::local_name(
                    start.name().as_ref().as_bytes(),
                ))
                .into_owned();
                match name.as_str() {
                    "title" => {
                        current = Some("title");
                        buffer.clear();
                    }
                    "creator" => {
                        current = Some("creator");
                        buffer.clear();
                    }
                    _ => {}
                }
            }
            Event::Text(text) => {
                if current.is_some() {
                    buffer.push_str(&text.html_content());
                }
            }
            Event::End(end) => {
                let name = String::from_utf8_lossy(crate::util::local_name(
                    end.name().as_ref().as_bytes(),
                ))
                .into_owned();
                if let Some(field) = current
                    && ((field == "title" && name == "title")
                        || (field == "creator" && name == "creator"))
                {
                    let value = buffer.trim().to_string();
                    if !value.is_empty() {
                        if field == "title" {
                            title = value;
                        } else {
                            creators.push(value);
                        }
                    }
                    current = None;
                    buffer.clear();
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let title = if title.is_empty() { None } else { Some(title) };
    (title, creators)
}

fn heading_from_style(style_id: &str, name: &str, outline: Option<u8>) -> Option<u8> {
    if let Some(outline) = outline {
        return Some(outline.saturating_add(1).clamp(1, 6));
    }
    for source in [style_id, name] {
        let lower = source.trim().to_lowercase();
        if let Some(rest) = lower
            .strip_prefix("heading")
            .or_else(|| lower.strip_prefix("заголовок"))
        {
            let digit = rest.trim().chars().next();
            if let Some(level) = digit.and_then(|ch| ch.to_digit(10))
                && (1..=6).contains(&level)
            {
                return Some(level as u8);
            }
        }
    }
    None
}

fn parse_styles(xml: &str) -> HashMap<String, u8> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut map = HashMap::new();
    let mut style_id = String::new();
    let mut style_name = String::new();
    let mut outline: Option<u8> = None;
    let mut in_style = false;
    while let Ok(event) = reader.read_event() {
        match event {
            Event::Start(start) => {
                let tag = String::from_utf8_lossy(crate::util::local_name(
                    start.name().as_ref().as_bytes(),
                ))
                .into_owned();
                match tag.as_str() {
                    "style" => {
                        in_style = true;
                        style_id = attr_value(&start, b"styleId");
                        style_name.clear();
                        outline = None;
                    }
                    "name" if in_style => {
                        style_name = attr_value(&start, b"val");
                    }
                    "outlineLvl" if in_style => {
                        outline = attr_value(&start, b"val").parse::<u8>().ok();
                    }
                    _ => {}
                }
            }
            Event::Empty(start) => {
                let tag = String::from_utf8_lossy(crate::util::local_name(
                    start.name().as_ref().as_bytes(),
                ))
                .into_owned();
                if tag == "name" && in_style {
                    style_name = attr_value(&start, b"val");
                } else if tag == "outlineLvl" && in_style {
                    outline = attr_value(&start, b"val").parse::<u8>().ok();
                }
            }
            Event::End(end) => {
                let tag = String::from_utf8_lossy(crate::util::local_name(
                    end.name().as_ref().as_bytes(),
                ))
                .into_owned();
                if tag == "style" && in_style {
                    if let Some(level) = heading_from_style(&style_id, &style_name, outline) {
                        map.insert(style_id.clone(), level);
                    }
                    in_style = false;
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    map
}

#[derive(Default)]
struct ParagraphDraft {
    style_id: String,
    outline: Option<u8>,
    runs: Vec<(String, StyleBits)>,
}

fn push_docx_run(runs: &mut Vec<TextRun>, ordinal: usize, next_run: &mut usize, token: String) {
    runs.push(TextRun {
        id: format!("r{ordinal:06}_{:03}", *next_run),
        text: token,
    });
    *next_run += 1;
}

fn push_docx_text(runs: &mut Vec<TextRun>, ordinal: usize, next_run: &mut usize, text: String) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = runs.last_mut()
        && !last.text.starts_with('<')
    {
        last.text.push_str(&text);
        return;
    }
    push_docx_run(runs, ordinal, next_run, text);
}

fn paragraph_block(
    section_id: &SectionId,
    ordinal: usize,
    kind: BlockKind,
    para: ParagraphDraft,
) -> Option<Block> {
    let joined = para
        .runs
        .iter()
        .map(|(text, _)| text.as_str())
        .collect::<Vec<_>>()
        .join("");
    let visible = collapse_whitespace(&joined);
    if visible.is_empty() {
        return None;
    }
    let mut runs = Vec::new();
    let mut marks = Vec::new();
    let mut next_marker = 0usize;
    let mut next_run = 0usize;
    for (text, style) in para.runs {
        let mut open_ids = Vec::new();
        let active = [(style.b, "b"), (style.i, "i"), (style.u, "u")];
        for (enabled, kind) in active {
            if !enabled {
                continue;
            }
            next_marker += 1;
            let id = format!("m{}", next_marker);
            marks.push(InlineMark {
                id: id.clone(),
                kind: kind.to_string(),
            });
            push_docx_run(&mut runs, ordinal, &mut next_run, format!("<{id}>"));
            open_ids.push(id);
        }
        push_docx_text(&mut runs, ordinal, &mut next_run, text);
        for id in open_ids.into_iter().rev() {
            push_docx_run(&mut runs, ordinal, &mut next_run, format!("</{id}>"));
        }
    }
    runs.retain(|run| !run.text.is_empty());
    if let Some(first) = runs.first_mut() {
        first.text = first.text.trim_start().to_string();
    }
    if let Some(last) = runs.iter_mut().rev().find(|run| !run.text.starts_with('<')) {
        last.text = last.text.trim_end().to_string();
    }
    runs.retain(|run| !run.text.is_empty());
    if !runs.iter().any(|run| !run.text.starts_with('<')) {
        return None;
    }
    Some(crate::reader::build_block(
        section_id,
        ordinal,
        kind,
        DomPath(vec![ordinal]),
        runs,
        marks,
        visible,
    ))
}

fn parse_document(document_xml: &str, styles: &HashMap<String, u8>) -> Result<Vec<Block>> {
    let mut reader = Reader::from_str(document_xml);
    reader.config_mut().trim_text(false);
    let section_id = SectionId("sec_000000".to_string());
    let mut blocks = Vec::new();
    let mut table_depth = 0usize;
    let mut para: Option<ParagraphDraft> = None;
    let mut in_para = false;
    let mut in_run = false;
    let mut in_rpr = false;
    let mut in_t = false;
    let mut run_text = String::new();
    let mut run_style = StyleBits::default();

    loop {
        let event = reader.read_event()?;
        match event {
            Event::Start(start) => {
                let tag = String::from_utf8_lossy(crate::util::local_name(
                    start.name().as_ref().as_bytes(),
                ))
                .into_owned();
                match tag.as_str() {
                    "tbl" => table_depth += 1,
                    "p" => {
                        in_para = true;
                        para = Some(ParagraphDraft::default());
                    }
                    "pStyle" if in_para => {
                        if let Some(p) = para.as_mut() {
                            p.style_id = attr_value(&start, b"val");
                        }
                    }
                    "outlineLvl" if in_para => {
                        if let Some(p) = para.as_mut() {
                            p.outline = attr_value(&start, b"val").parse::<u8>().ok();
                        }
                    }
                    "r" if in_para => {
                        in_run = true;
                        run_text.clear();
                        run_style = StyleBits::default();
                    }
                    "rPr" if in_run => in_rpr = true,
                    "b" if in_rpr => {
                        apply_style_bits(&mut run_style, "b", style_toggle(&start, true))
                    }
                    "i" if in_rpr => {
                        apply_style_bits(&mut run_style, "i", style_toggle(&start, true))
                    }
                    "u" if in_rpr => {
                        apply_style_bits(&mut run_style, "u", style_toggle(&start, true))
                    }
                    "t" if in_run => in_t = true,
                    _ => {}
                }
            }
            Event::Empty(start) => {
                let tag = String::from_utf8_lossy(crate::util::local_name(
                    start.name().as_ref().as_bytes(),
                ))
                .into_owned();
                match tag.as_str() {
                    "pStyle" if in_para => {
                        if let Some(p) = para.as_mut() {
                            p.style_id = attr_value(&start, b"val");
                        }
                    }
                    "outlineLvl" if in_para => {
                        if let Some(p) = para.as_mut() {
                            p.outline = attr_value(&start, b"val").parse::<u8>().ok();
                        }
                    }
                    "b" if in_rpr => {
                        apply_style_bits(&mut run_style, "b", style_toggle(&start, true))
                    }
                    "i" if in_rpr => {
                        apply_style_bits(&mut run_style, "i", style_toggle(&start, true))
                    }
                    "u" if in_rpr => {
                        apply_style_bits(&mut run_style, "u", style_toggle(&start, true))
                    }
                    "tab" | "br" | "cr" if in_run => run_text.push(' '),
                    "t" if in_run => {
                        run_text.push(' ');
                    }
                    _ => {}
                }
            }
            Event::Text(text) => {
                if in_t {
                    run_text.push_str(&text.html_content());
                }
            }
            Event::CData(text) => {
                if in_t {
                    run_text.push_str(text.as_ref());
                }
            }
            Event::GeneralRef(reference) => {
                if in_t {
                    run_text.push_str(&crate::util::resolve_general_ref(&reference)?);
                }
            }
            Event::End(end) => {
                let tag = String::from_utf8_lossy(crate::util::local_name(
                    end.name().as_ref().as_bytes(),
                ))
                .into_owned();
                match tag.as_str() {
                    "tbl" => table_depth = table_depth.saturating_sub(1),
                    "t" => in_t = false,
                    "rPr" => in_rpr = false,
                    "r" if in_run => {
                        in_run = false;
                        if !run_text.is_empty()
                            && let Some(p) = para.as_mut()
                        {
                            p.runs.push((std::mem::take(&mut run_text), run_style));
                        }
                        run_text.clear();
                    }
                    "p" if in_para => {
                        in_para = false;
                        in_run = false;
                        in_rpr = false;
                        in_t = false;
                        if let Some(draft) = para.take() {
                            let level = draft
                                .outline
                                .map(|o| o.saturating_add(1).clamp(1, 6))
                                .or_else(|| styles.get(&draft.style_id).copied());
                            let kind = if let Some(level) = level {
                                BlockKind::Heading(level.clamp(1, 6))
                            } else if table_depth > 0 {
                                BlockKind::TableCell
                            } else {
                                BlockKind::Paragraph
                            };
                            if let Some(block) =
                                paragraph_block(&section_id, blocks.len(), kind, draft)
                            {
                                blocks.push(block);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(blocks)
}

fn style_toggle(element: &BytesStart<'_>, default: bool) -> bool {
    let val = attr_value(element, b"val").to_ascii_lowercase();
    if val.is_empty() {
        default
    } else {
        !matches!(val.as_str(), "0" | "false" | "none" | "off")
    }
}

pub fn parse_docx_bytes(bytes: &[u8], title_hint: Option<String>) -> Result<Book> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|err| BookforgeError::InvalidInput(format!("invalid DOCX zip: {err}")))?;
    let document_bytes = read_zip_bytes(&mut archive, "word/document.xml").ok_or_else(|| {
        BookforgeError::InvalidInput("DOCX missing word/document.xml".to_string())
    })?;
    let document_xml = String::from_utf8(document_bytes)
        .map_err(|err| BookforgeError::InvalidInput(format!("invalid DOCX document XML: {err}")))?;
    let styles = read_zip_bytes(&mut archive, "word/styles.xml")
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map(|xml| parse_styles(&xml))
        .unwrap_or_default();
    let (core_title, creators) = read_zip_bytes(&mut archive, "docProps/core.xml")
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map(|xml| parse_core_metadata(&xml))
        .unwrap_or((None, Vec::new()));
    let blocks = parse_document(&document_xml, &styles)?;
    if blocks.is_empty() {
        return Err(BookforgeError::InvalidInput(
            "DOCX contains no translatable paragraphs".to_string(),
        ));
    }
    let section_id = SectionId("sec_000000".to_string());
    let block_ids: Vec<BlockId> = blocks.iter().map(|block| block.id.clone()).collect();
    let title = blocks.iter().find_map(|block| match block.kind {
        BlockKind::Heading(_) => Some(collapse_whitespace(&block_marked_text(block))),
        _ => None,
    });
    let _ = title;
    let section = Section {
        id: section_id,
        href: "word/document.xml".to_string(),
        spine_index: 0,
        title: None,
        heading_level: None,
        block_ids,
        prev: None,
        next: None,
    };
    Ok(Book {
        source_path: None,
        id: BookId("bookforge-docx".to_string()),
        format: BookFormat::Docx,
        metadata: Metadata {
            title: core_title.or(title_hint),
            creators,
            language: None,
            annotation: None,
        },
        manifest: Vec::new(),
        spine: vec![SpineItem {
            idref: section.id.0.clone(),
            href: Some(section.href.clone()),
        }],
        sections: vec![section],
        blocks,
    })
}

pub fn read_docx(path: &Path) -> Result<Book> {
    let bytes = fs::read(path).map_err(|err| {
        BookforgeError::InvalidInput(format!("reading DOCX {}: {err}", path.display()))
    })?;
    let title_hint = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(|stem| stem.replace(['_', '-'], " ").trim().to_string())
        .filter(|stem| !stem.is_empty());
    let mut book = parse_docx_bytes(&bytes, title_hint)?;
    book.source_path = Some(path.to_path_buf());
    Ok(book)
}

fn parse_styled_spans(text: &str, marks: &[InlineMark]) -> Vec<(StyleBits, String)> {
    let mut spans: Vec<(StyleBits, String)> = Vec::new();
    let mut active = StyleBits::default();
    let mut stack: Vec<StyleBits> = Vec::new();
    let mut need_new = true;
    walk_markers(text, marks, |piece| match piece {
        MarkerPiece::Text(fragment) => {
            if fragment.is_empty() {
                return;
            }
            if need_new || spans.last().is_none_or(|(style, _)| *style != active) {
                spans.push((active, fragment.to_string()));
                need_new = false;
            } else if let Some((_, last)) = spans.last_mut() {
                last.push_str(fragment);
            }
        }
        MarkerPiece::Open { kind, .. } => {
            stack.push(active);
            let mut next = active;
            for part in kind.split([',', '+', '|']) {
                let tag = part.trim();
                let base = tag.split(':').next().unwrap_or(tag);
                apply_style_bits(&mut next, base, true);
            }
            active = next;
            need_new = true;
        }
        MarkerPiece::Close => {
            active = stack.pop().unwrap_or_default();
            need_new = true;
        }
        MarkerPiece::Empty { .. } => {
            need_new = true;
        }
    });
    let _ = active;
    spans
}

fn replacement_texts(
    translation: &str,
    marks: &[InlineMark],
    slots: &[RunSlot],
) -> Option<Vec<String>> {
    if translation.trim().is_empty() || slots.is_empty() {
        return None;
    }
    let spans = parse_styled_spans(translation, marks);
    if spans.is_empty() {
        return None;
    }
    let mut replacements = vec![String::new(); slots.len()];
    let mut used = vec![false; slots.len()];
    for (style, text) in spans {
        if text.is_empty() {
            continue;
        }
        if let Some(index) = slots
            .iter()
            .enumerate()
            .position(|(i, slot)| !used[i] && slot.style == style)
        {
            replacements[index].push_str(&text);
            used[index] = true;
        } else if let Some(index) = used.iter().position(|used| !*used) {
            replacements[index].push_str(&text);
            used[index] = true;
        } else if let Some(last) = replacements.last_mut() {
            last.push_str(&text);
        }
    }
    Some(replacements)
}

fn collect_paragraph_slots(document_xml: &str) -> Result<Vec<(usize, String, Vec<RunSlot>)>> {
    let mut reader = Reader::from_str(document_xml);
    reader.config_mut().trim_text(false);
    let mut result = Vec::new();
    let mut p_counter = 0usize;
    let mut cur_p: Option<(usize, String, Vec<RunSlot>)> = None;
    let mut in_para = false;
    let mut in_run = false;
    let mut in_rpr = false;
    let mut in_t = false;
    let mut run_style = StyleBits::default();
    let mut text_buf = String::new();

    loop {
        let event = reader.read_event()?;
        match event {
            Event::Start(start) => {
                let tag = String::from_utf8_lossy(crate::util::local_name(
                    start.name().as_ref().as_bytes(),
                ))
                .into_owned();
                match tag.as_str() {
                    "p" => {
                        in_para = true;
                        cur_p = Some((p_counter, String::new(), Vec::new()));
                        p_counter += 1;
                    }
                    "r" if in_para => {
                        in_run = true;
                        run_style = StyleBits::default();
                    }
                    "rPr" if in_run => in_rpr = true,
                    "b" if in_rpr => {
                        apply_style_bits(&mut run_style, "b", style_toggle(&start, true))
                    }
                    "i" if in_rpr => {
                        apply_style_bits(&mut run_style, "i", style_toggle(&start, true))
                    }
                    "u" if in_rpr => {
                        apply_style_bits(&mut run_style, "u", style_toggle(&start, true))
                    }
                    "t" if in_run => {
                        in_t = true;
                        text_buf.clear();
                    }
                    _ => {}
                }
            }
            Event::Empty(start) => {
                let tag = String::from_utf8_lossy(crate::util::local_name(
                    start.name().as_ref().as_bytes(),
                ))
                .into_owned();
                match tag.as_str() {
                    "b" if in_rpr => {
                        apply_style_bits(&mut run_style, "b", style_toggle(&start, true))
                    }
                    "i" if in_rpr => {
                        apply_style_bits(&mut run_style, "i", style_toggle(&start, true))
                    }
                    "u" if in_rpr => {
                        apply_style_bits(&mut run_style, "u", style_toggle(&start, true))
                    }
                    "t" if in_run => {
                        if let Some((_, _, slots)) = cur_p.as_mut() {
                            slots.push(RunSlot { style: run_style });
                        }
                    }
                    _ => {}
                }
            }
            Event::Text(text) => {
                if in_t {
                    text_buf.push_str(&text.html_content());
                }
            }
            Event::CData(text) => {
                if in_t {
                    text_buf.push_str(text.as_ref());
                }
            }
            Event::GeneralRef(reference) => {
                if in_t {
                    text_buf.push_str(&crate::util::resolve_general_ref(&reference)?);
                }
            }
            Event::End(end) => {
                let tag = String::from_utf8_lossy(crate::util::local_name(
                    end.name().as_ref().as_bytes(),
                ))
                .into_owned();
                match tag.as_str() {
                    "t" => {
                        in_t = false;
                        if let Some((_, visible, slots)) = cur_p.as_mut() {
                            visible.push_str(&text_buf);
                            slots.push(RunSlot { style: run_style });
                        }
                        text_buf.clear();
                    }
                    "rPr" => in_rpr = false,
                    "r" => in_run = false,
                    "p" if in_para => {
                        in_para = false;
                        in_run = false;
                        in_rpr = false;
                        in_t = false;
                        if let Some((idx, visible, slots)) = cur_p.take() {
                            result.push((idx, visible, slots));
                        }
                    }
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(result)
}

fn patch_document_xml(
    document_xml: &str,
    book: &Book,
    translations: &[bookforge_core::segment::BlockTranslation],
) -> Result<Vec<u8>> {
    let by_block: HashMap<&str, &str> = translations
        .iter()
        .map(|item| (item.block_id.0.as_str(), item.text.as_str()))
        .collect();
    let collected = collect_paragraph_slots(document_xml)?;
    let mut plans: HashMap<usize, Vec<String>> = HashMap::new();
    let mut nonempty_block = 0usize;
    for (p_index, visible, slots) in collected {
        if collapse_whitespace(&visible).is_empty() {
            continue;
        }
        let Some(block) = book.blocks.get(nonempty_block) else {
            nonempty_block += 1;
            continue;
        };
        nonempty_block += 1;
        let Some(translation) = by_block.get(block.id.0.as_str()).copied() else {
            continue;
        };
        if let Some(replacements) = replacement_texts(translation, &block.inline_marks, &slots) {
            plans.insert(p_index, replacements);
        }
    }

    let mut reader = Reader::from_str(document_xml);
    reader.config_mut().trim_text(false);
    let mut writer = Writer::new(Cursor::new(Vec::new()));
    let mut p_counter = 0usize;
    let mut current_plan: Option<Vec<String>> = None;
    let mut current_p_index: Option<usize> = None;
    let mut in_para = false;
    let mut in_run = false;
    let mut in_t = false;
    let mut t_counter = 0usize;
    let mut skip_t_text = false;

    loop {
        let event = reader.read_event()?;
        match &event {
            Event::Start(start) => {
                let tag = String::from_utf8_lossy(crate::util::local_name(
                    start.name().as_ref().as_bytes(),
                ))
                .into_owned();
                match tag.as_str() {
                    "p" => {
                        in_para = true;
                        current_p_index = Some(p_counter);
                        current_plan = plans.get(&p_counter).cloned();
                        p_counter += 1;
                        t_counter = 0;
                        in_run = false;
                        in_t = false;
                        skip_t_text = false;
                    }
                    "r" if in_para => in_run = true,
                    "t" if in_run => {
                        in_t = true;
                        let replacement = current_plan
                            .as_ref()
                            .and_then(|plan| plan.get(t_counter))
                            .cloned();
                        t_counter += 1;
                        writer.write_event(event)?;
                        if let Some(text) = replacement {
                            writer.write_event(Event::Text(BytesText::new(&text)))?;
                            skip_t_text = true;
                        }
                        continue;
                    }
                    _ => {}
                }
            }
            Event::Empty(start) => {
                let tag = String::from_utf8_lossy(crate::util::local_name(
                    start.name().as_ref().as_bytes(),
                ))
                .into_owned();
                if tag == "t" && in_run {
                    t_counter += 1;
                }
            }
            Event::Text(_) | Event::CData(_) | Event::GeneralRef(_) => {
                if skip_t_text {
                    continue;
                }
            }
            Event::End(end) => {
                let tag = String::from_utf8_lossy(crate::util::local_name(
                    end.name().as_ref().as_bytes(),
                ))
                .into_owned();
                match tag.as_str() {
                    "t" => {
                        in_t = false;
                        skip_t_text = false;
                    }
                    "r" => in_run = false,
                    "p" => {
                        in_para = false;
                        in_run = false;
                        in_t = false;
                        skip_t_text = false;
                        current_plan = None;
                        current_p_index = None;
                    }
                    _ => {}
                }
            }
            Event::Eof => {
                writer.write_event(event)?;
                break;
            }
            _ => {}
        }
        writer.write_event(event)?;
    }
    let _ = (in_t, current_p_index);
    Ok(writer.into_inner().into_inner())
}

fn validate_xml(bytes: &[u8]) -> Result<()> {
    let text = String::from_utf8(bytes.to_vec())
        .map_err(|err| BookforgeError::InvalidInput(format!("DOCX XML UTF-8: {err}")))?;
    let mut reader = Reader::from_str(&text);
    loop {
        match reader.read_event() {
            Ok(Event::Eof) => return Ok(()),
            Ok(_) => {}
            Err(err) => {
                return Err(BookforgeError::InvalidInput(format!(
                    "patched DOCX XML is invalid: {err}"
                )));
            }
        }
    }
}

pub fn write_docx(
    book: &Book,
    translations: &[bookforge_core::segment::BlockTranslation],
    output: &Path,
) -> Result<()> {
    if book.format == BookFormat::Docx
        && let Some(source) = book.source_path.as_deref()
        && source.is_file()
    {
        return patch_existing_docx(source, book, translations, output);
    }
    write_generated_docx(book, translations, output)
}

fn patch_existing_docx(
    source: &Path,
    book: &Book,
    translations: &[bookforge_core::segment::BlockTranslation],
    output: &Path,
) -> Result<()> {
    let source_file = File::open(source).map_err(|err| {
        BookforgeError::InvalidInput(format!("opening DOCX {}: {err}", source.display()))
    })?;
    let mut archive = ZipArchive::new(source_file)
        .map_err(|err| BookforgeError::InvalidInput(format!("invalid DOCX zip: {err}")))?;
    let (staged, file) = create_sibling_work_file(output, "docx")?;
    let write_result: std::result::Result<(), String> = (|| {
        let mut zip = ZipWriter::new(file);
        let deflated = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(deterministic_zip_time());
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(|err| err.to_string())?;
            let name = entry.name().map_err(|err| err.to_string())?.to_string();
            let mut bytes = Vec::new();
            entry
                .by_ref()
                .take(MAX_DOCX_XML as u64 * 2)
                .read_to_end(&mut bytes)
                .map_err(|err| err.to_string())?;
            drop(entry);
            if name == "word/document.xml" {
                let xml = String::from_utf8(bytes)
                    .map_err(|err| format!("DOCX document.xml UTF-8: {err}"))?;
                let patched =
                    patch_document_xml(&xml, book, translations).map_err(|err| err.to_string())?;
                validate_xml(&patched).map_err(|err| err.to_string())?;
                zip.start_file(name.as_str(), deflated)
                    .map_err(|err| err.to_string())?;
                zip.write_all(&patched).map_err(|err| err.to_string())?;
            } else {
                if name.ends_with('/') {
                    zip.add_directory(name.as_str(), deflated)
                        .map_err(|err| err.to_string())?;
                } else {
                    zip.start_file(name.as_str(), deflated)
                        .map_err(|err| err.to_string())?;
                    zip.write_all(&bytes).map_err(|err| err.to_string())?;
                }
            }
        }
        zip.finish().map_err(|err| err.to_string())?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&staged);
        return Err(BookforgeError::InvalidInput(format!(
            "rebuilding DOCX {}: {err}",
            output.display()
        )));
    }
    if let Err(err) = commit_staged_output(&staged, output) {
        let _ = fs::remove_file(&staged);
        return Err(err);
    }
    Ok(())
}

fn runs_xml(text: &str, marks: &[InlineMark]) -> String {
    let spans = parse_styled_spans(text, marks);
    if spans.is_empty() {
        return String::new();
    }
    let mut xml = String::new();
    for (style, span_text) in spans {
        if span_text.is_empty() {
            continue;
        }
        xml.push_str("<w:r>");
        if style.b || style.i || style.u {
            xml.push_str("<w:rPr>");
            if style.b {
                xml.push_str("<w:b/>");
            }
            if style.i {
                xml.push_str("<w:i/>");
            }
            if style.u {
                xml.push_str("<w:u w:val=\"single\"/>");
            }
            xml.push_str("</w:rPr>");
        }
        xml.push_str("<w:t xml:space=\"preserve\">");
        xml.push_str(&xml_escape_text(&span_text));
        xml.push_str("</w:t></w:r>");
    }
    xml
}

fn write_generated_docx(
    book: &Book,
    translations: &[bookforge_core::segment::BlockTranslation],
    output: &Path,
) -> Result<()> {
    let by_block: HashMap<&str, &str> = translations
        .iter()
        .map(|item| (item.block_id.0.as_str(), item.text.as_str()))
        .collect();
    let title = book
        .metadata
        .title
        .as_deref()
        .unwrap_or("Translated document");
    let creators = if book.metadata.creators.is_empty() {
        vec!["BookForge".to_string()]
    } else {
        book.metadata.creators.clone()
    };
    let mut body = String::new();
    for block in &book.blocks {
        let original = block_marked_text(block);
        let text = by_block
            .get(block.id.0.as_str())
            .copied()
            .unwrap_or(&original);
        let style = match block.kind {
            BlockKind::Heading(level) => {
                format!("<w:pStyle w:val=\"Heading{}\"/>", level.clamp(1, 3))
            }
            _ => String::new(),
        };
        body.push_str("<w:p>");
        if !style.is_empty() {
            body.push_str("<w:pPr>");
            body.push_str(&style);
            body.push_str("</w:pPr>");
        }
        if matches!(block.kind, BlockKind::Code) {
            body.push_str(&format!(
                "<w:r><w:t xml:space=\"preserve\">{}</w:t></w:r>",
                xml_escape_text(&crate::formats_common::mark_plain_text(
                    &original,
                    &block.inline_marks
                ))
            ));
        } else {
            body.push_str(&runs_xml(text, &block.inline_marks));
        }
        body.push_str("</w:p>");
    }
    let document = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{body}<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/></w:sectPr></w:body></w:document>"
    );
    let styles = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:style w:type="paragraph" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="2"/></w:pPr></w:style>
</w:styles>"#;
    let mut creators_xml = String::new();
    for creator in &creators {
        creators_xml.push_str(&format!(
            "<dc:creator>{}</dc:creator>",
            xml_escape_text(creator)
        ));
    }
    let core = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{}</dc:title>{}</cp:coreProperties>",
        xml_escape_text(title),
        creators_xml
    );
    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
<Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>
</Types>"#;
    let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>
</Relationships>"#;
    let document_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;

    let (staged, file) = create_sibling_work_file(output, "docx")?;
    let result: std::result::Result<(), String> = (|| {
        let mut zip = ZipWriter::new(file);
        let deflated = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(deterministic_zip_time());
        for (name, content) in [
            ("[Content_Types].xml", content_types),
            ("_rels/.rels", root_rels),
            ("word/document.xml", document.as_str()),
            ("word/styles.xml", styles),
            ("word/_rels/document.xml.rels", document_rels),
            ("docProps/core.xml", core.as_str()),
        ] {
            zip.start_file(name, deflated)
                .map_err(|err| err.to_string())?;
            zip.write_all(content.as_bytes())
                .map_err(|err| err.to_string())?;
        }
        zip.finish().map_err(|err| err.to_string())?;
        Ok(())
    })();
    if let Err(err) = result {
        let _ = fs::remove_file(&staged);
        return Err(BookforgeError::InvalidInput(format!(
            "writing DOCX {}: {err}",
            output.display()
        )));
    }
    if let Err(err) = commit_staged_output(&staged, output) {
        let _ = fs::remove_file(&staged);
        return Err(err);
    }
    Ok(())
}
