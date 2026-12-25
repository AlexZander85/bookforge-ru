//! Shared helpers for non-EPUB book formats (`FB2`, `TXT`/`MD`, `DOCX`).

use bookforge_core::ir::{Block, InlineMark, TextRun};
use bookforge_core::marker::{parse_empty_marker, parse_marker_close, parse_paired_marker_open};
use std::collections::HashMap;

#[derive(Debug)]
pub(crate) enum MarkerPiece<'a> {
    Text(&'a str),
    Open { kind: &'a str },
    Close,
    Empty { kind: &'a str },
}

fn find_mark_kind<'a>(marks: &'a [InlineMark], id: &str) -> &'a str {
    marks
        .iter()
        .find(|mark| mark.id == id)
        .map(|mark| mark.kind.as_str())
        .unwrap_or("")
}

pub(crate) fn walk_markers<'a>(
    text: &'a str,
    marks: &'a [InlineMark],
    mut emit: impl FnMut(MarkerPiece<'a>),
) {
    let mut stack: Vec<(String, &'a str)> = Vec::new();
    let mut rest = text;
    while let Some(index) = rest.find('<') {
        if index > 0 {
            emit(MarkerPiece::Text(&rest[..index]));
        }
        let tag = &rest[index..];
        if let Some(open) = parse_paired_marker_open(tag) {
            let kind = find_mark_kind(marks, &open.id);
            emit(MarkerPiece::Open { kind });
            stack.push((open.tag_name.clone(), kind));
            rest = &tag[open.len..];
        } else if let Some(empty) = parse_empty_marker(tag) {
            let kind = find_mark_kind(marks, &empty.id);
            emit(MarkerPiece::Empty { kind });
            rest = &tag[empty.len..];
        } else if let Some(close) = parse_marker_close(tag) {
            if stack.pop().is_some() {
                emit(MarkerPiece::Close);
            }
            rest = &tag[close.len..];
        } else {
            emit(MarkerPiece::Text("<"));
            rest = &tag[1..];
        }
    }
    if !rest.is_empty() {
        emit(MarkerPiece::Text(rest));
    }
}

pub(crate) fn block_marked_text(block: &Block) -> String {
    block
        .text_runs
        .iter()
        .map(|run| run.text.as_str())
        .collect::<Vec<_>>()
        .join("")
}

pub(crate) fn mark_plain_text(text: &str, marks: &[InlineMark]) -> String {
    let mut out = String::new();
    walk_markers(text, marks, |piece| {
        if let MarkerPiece::Text(fragment) = piece {
            out.push_str(fragment);
        }
    });
    collapse_whitespace(&out)
}

pub(crate) fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn translation_map(
    translations: &[bookforge_core::segment::BlockTranslation],
) -> HashMap<&str, &str> {
    translations
        .iter()
        .map(|item| (item.block_id.0.as_str(), item.text.as_str()))
        .collect()
}

pub(crate) fn text_runs_from_pieces(ordinal: usize, text: &str) -> Vec<TextRun> {
    if text.is_empty() {
        return Vec::new();
    }
    vec![TextRun {
        id: format!("r{ordinal:06}_000"),
        text: text.to_string(),
    }]
}

pub(crate) fn xml_escape_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

pub(crate) fn xml_escape_attr(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

pub(crate) fn attr_value(element: &quick_xml::events::BytesStart<'_>, name: &[u8]) -> String {
    for attr in element.attributes().flatten() {
        if crate::util::local_name(attr.key.as_ref().as_bytes()) == name
            && let Ok(value) = attr.normalized_value(quick_xml::XmlVersion::Implicit1_0)
        {
            return value.into_owned();
        }
    }
    String::new()
}
