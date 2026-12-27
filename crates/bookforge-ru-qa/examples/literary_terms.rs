#[cfg(not(feature = "syntax"))]
fn main() {
    eprintln!("literary_terms requires --features syntax");
    std::process::exit(2);
}

#[cfg(feature = "syntax")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use bookforge_ru_qa::{MorphEngine, ensyntax, literary::semantic::Planner};
    use std::io::{self, BufRead, Write};
    #[derive(serde::Deserialize)]
    struct Book {
        id: String,
        blocks: Vec<(String, String)>,
    }
    let m = MorphEngine::bundled()?;
    let p = ensyntax::Parser::from_path(std::path::Path::new("models/en-syntax.bin"))?;
    let mut output = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let book: Book = serde_json::from_str(&line?)?;
        let mut planner = Planner::default();
        for (i, (coord, s)) in book.blocks.iter().enumerate() {
            planner.push(i, coord.split('.').next().unwrap_or(coord), s, &m);
        }
        let plan = planner.finish(&m, Some(&p), 3, 120);
        let candidates = plan
            .candidates
            .iter()
            .map(|t| {
                let mut item = serde_json::to_value(t)?;
                item["features"] = serde_json::to_value(t.features)?;
                Ok::<_, serde_json::Error>(item)
            })
            .collect::<Result<Vec<_>, _>>()?;
        serde_json::to_writer(&mut output, &(book.id, candidates))?;
        writeln!(output)?;
        output.flush()?;
    }
    Ok(())
}
