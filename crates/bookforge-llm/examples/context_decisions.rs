use bookforge_llm::draft_advice::context::frames;
use bookforge_ru_qa::idiom_allusion_radar::local_matches;
use std::io::{self, BufRead, Write};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let predict = std::env::args().nth(1).as_deref() == Some("predict");
    let mut out = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let line = line?;
        let text: String = serde_json::from_str(&line)?;
        if predict {
            let decision = bookforge_llm::draft_advice::context::decisions(&text);
            let chosen = bookforge_llm::draft_advice::context_preview(&text);
            serde_json::to_writer(&mut out, &(decision, chosen))?;
            writeln!(out)?;
            continue;
        }
        let hits = local_matches(&text)
            .map(|(label, _, _)| label)
            .collect::<Vec<_>>();
        serde_json::to_writer(&mut out, &(frames(&text), hits))?;
        writeln!(out)?;
    }
    out.flush()?;
    Ok(())
}
