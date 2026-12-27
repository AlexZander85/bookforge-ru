//! One JSON book per line. Only measurements and indices are written back.
use bookforge_ru_qa::{
    MorphEngine,
    literary::{
        adaptive,
        guard::Guard,
        parallel,
        speakers::{self, Turn},
    },
};
use serde::Deserialize;
use serde_json::json;
use std::io::{self, BufRead, Write};

#[derive(Deserialize)]
struct Book {
    id: String,
    nonfiction: bool,
    rows: Vec<Paragraph>,
    #[serde(default)]
    names: Vec<(String, String)>,
    #[serde(default)]
    terms: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct Paragraph {
    section: String,
    en: String,
    #[serde(default)]
    ru: String,
    edit: Option<String>,
}

fn measure(book: &Book, m: &MorphEngine) -> serde_json::Value {
    let mut echoes = Vec::new();
    let mut holds = Vec::new();
    let guard = Guard {
        morph: m,
        names: &book.names,
        terms: &book.terms,
    };
    for (i, row) in book.rows.iter().enumerate() {
        if let Some(kind) = parallel::detect(&row.en, m) {
            echoes.push((i, format!("{kind:?}")));
        }
        if let Some(candidate) = &row.edit
            && let Some(note) = guard.regression(&row.en, &row.ru, candidate)
        {
            holds.push((i, note));
        }
    }
    let turns = book
        .rows
        .iter()
        .map(|r| Turn {
            section: &r.section,
            source: &r.en,
            target: &r.ru,
            narrator: None,
        })
        .collect::<Vec<_>>();
    let windows = if turns.iter().any(|t| !t.target.is_empty()) {
        let speakers = speakers::attribute(&turns, &book.names, &[], m);
        adaptive::analyze(&turns, &speakers, book.nonfiction, m)
    } else {
        Vec::new()
    };
    json!({"id":book.id,"count":turns.len(),"windows":windows,"echoes":echoes,"holds":holds})
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let m = MorphEngine::bundled()?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let book: Book = serde_json::from_str(&line?)?;
        serde_json::to_writer(&mut out, &measure(&book, &m))?;
        writeln!(out)?;
        out.flush()?;
    }
    Ok(())
}
