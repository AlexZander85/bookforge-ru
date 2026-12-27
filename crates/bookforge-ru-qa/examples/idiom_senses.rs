use bookforge_ru_qa::idiom_sense;
use std::io::{self, BufRead, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let spectrum = std::env::args().nth(1).as_deref() == Some("spectrum");
    let mut out = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let (text, labels, excluded): (String, Vec<String>, Option<String>) =
            serde_json::from_str(&line?)?;
        if spectrum {
            let output = idiom_sense::spectrum::scan(&text, idiom_sense::EMBEDDED);
            serde_json::to_writer(&mut out, &output)?;
            writeln!(out)?;
            continue;
        }
        let results = if labels.is_empty() {
            idiom_sense::scan(&text)
        } else {
            labels
                .iter()
                .filter_map(|key| idiom_sense::resolve_excluding(&text, key, excluded.as_deref()))
                .collect()
        };
        serde_json::to_writer(&mut out, &results)?;
        writeln!(out)?;
    }
    out.flush()?;
    Ok(())
}
