#[cfg(not(feature = "syntax"))]
fn main() {
    eprintln!("bilingual_features requires --features syntax");
    std::process::exit(2);
}

#[cfg(feature = "syntax")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use bookforge_ru_qa::{MorphEngine, literary::semantic::bilingual::features};
    use std::io::{self, BufRead, Write};
    #[derive(serde::Deserialize)]
    struct Row {
        id: String,
        en: String,
        ru: String,
    }
    let m = MorphEngine::bundled()?;
    let mut output = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let row: Row = serde_json::from_str(&line?)?;
        serde_json::to_writer(&mut output, &(row.id, features(&row.en, &row.ru, &m)))?;
        writeln!(output)?;
    }
    output.flush()?;
    Ok(())
}
