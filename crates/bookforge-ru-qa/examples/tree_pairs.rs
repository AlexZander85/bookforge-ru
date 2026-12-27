#[cfg(not(feature = "syntax"))]
fn main() {
    eprintln!("tree_pairs requires --features syntax");
    std::process::exit(2);
}
#[cfg(feature = "syntax")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use bookforge_ru_qa::syntax_parity::{TrainingToken, transfer::pairs};
    use std::io::{self, BufRead, Write};
    #[derive(serde::Deserialize)]
    struct Row {
        id: String,
        en: Vec<Vec<TrainingToken>>,
        ru: Vec<Vec<TrainingToken>>,
    }
    let mut out = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let row: Row = serde_json::from_str(&line?)?;
        serde_json::to_writer(&mut out, &(row.id, pairs(&row.en, &row.ru)))?;
        writeln!(out)?;
    }
    out.flush()?;
    Ok(())
}
