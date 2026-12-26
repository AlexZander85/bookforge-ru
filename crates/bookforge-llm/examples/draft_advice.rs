use bookforge_llm::draft_advice::DraftAdvice;
use std::io::{self, BufRead, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("expected path to draft.json")?;
    let model = DraftAdvice::from_json(&std::fs::read_to_string(path)?)?;
    let mut output = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        serde_json::to_writer(&mut output, &model.preview(&line?))?;
        writeln!(output)?;
    }
    output.flush()?;
    Ok(())
}
