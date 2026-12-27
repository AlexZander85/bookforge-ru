#[cfg(not(feature = "syntax"))]
fn main() {
    eprintln!("scene_frames requires --features syntax");
    std::process::exit(2);
}

#[cfg(feature = "syntax")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use bookforge_ru_qa::{MorphEngine, literary::semantic::decisions::Context};
    use std::io::{self, BufRead, Write};
    let m = MorphEngine::bundled()?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let (id, rows): (String, Vec<(String, String)>) = serde_json::from_str(&line?)?;
        let mut c = Context::default();
        for (i, (section, text)) in rows.iter().enumerate() {
            c.analyze(i, section, text, &m);
        }
        serde_json::to_writer(&mut out, &(id, c.frames().collect::<Vec<_>>()))?;
        writeln!(out)?;
    }
    out.flush()?;
    Ok(())
}
