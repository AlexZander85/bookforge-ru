use bookforge_ru_qa::{MasterGlossary, MorphEngine};
use std::path::Path;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let csv_path = args
        .next()
        .unwrap_or_else(|| r"d:\translator\new\glossary\ULTIMATE_GLOSSARY.csv".to_string());
    let out_path = args
        .next()
        .unwrap_or_else(|| r"d:\translator\bookforge-ru\models\master_glossary.tsv.gz".to_string());
    let min_score: f64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(0.70);

    let t0 = Instant::now();
    let morph = MorphEngine::bundled().expect("load bundled morph engine");
    let glossary = MasterGlossary::load_csv(Path::new(&csv_path), min_score, "lit", Some(&morph))
        .expect("load source CSV");
    let clean_ms = t0.elapsed().as_millis();

    let t1 = Instant::now();
    let written = glossary
        .write_tsv_gz(Path::new(&out_path))
        .expect("write gzipped TSV");
    let pack_ms = t1.elapsed().as_millis();

    let raw_bytes = std::fs::metadata(&csv_path).expect("stat csv").len();
    let gz_bytes = std::fs::metadata(&out_path).expect("stat gz").len();

    let t2 = Instant::now();
    let raw_gz = std::fs::read(&out_path).expect("read gz");
    let reloaded =
        MasterGlossary::load_tsv_gz_bytes(&raw_gz, min_score, "lit", None).expect("reload gz");
    let reload_ms = t2.elapsed().as_millis();

    println!(
        "PACKED {csv_path} -> {out_path}\n  total_rows={} kept={} dropped_cyr_en={} dropped_date={} dropped_fragment={} dropped_bad_agreement={}\n  written={} reloaded={} (clean={}ms pack={}ms reload={}ms)\n  size: {} B ({:.2} MB) -> {} B ({:.2} MB) [ratio {:.1}%]",
        glossary.stats.total_rows,
        glossary.stats.kept_rows,
        glossary.stats.dropped_cyr_en,
        glossary.stats.dropped_date_noise,
        glossary.stats.dropped_fragment_noise,
        glossary.stats.dropped_bad_agreement,
        written,
        reloaded.len(),
        clean_ms,
        pack_ms,
        reload_ms,
        raw_bytes,
        raw_bytes as f64 / (1024.0 * 1024.0),
        gz_bytes,
        gz_bytes as f64 / (1024.0 * 1024.0),
        gz_bytes as f64 * 100.0 / raw_bytes as f64
    );
}
