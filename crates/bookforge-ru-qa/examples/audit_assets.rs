use bookforge_ru_qa::{LegacyBible, MasterGlossary, MorphEngine};
use std::path::Path;
use std::time::Instant;

fn main() {
    let t0 = Instant::now();
    let morph = MorphEngine::bundled().expect("load bundled NLP");
    println!("Loaded rumorph + enmorph + anyseg in {:.1?}", t0.elapsed());

    let csv_path = Path::new(r"d:\translator\new\glossary\ULTIMATE_GLOSSARY.csv");
    if csv_path.exists() {
        let t1 = Instant::now();
        let mg = MasterGlossary::load_csv(csv_path, 0.70, "lit", Some(&morph))
            .expect("load ULTIMATE_GLOSSARY.csv");
        println!(
            "ULTIMATE_GLOSSARY.csv (min_score=0.70, lit, rumorph-checked) in {:.2?}:",
            t1.elapsed()
        );
        println!(
            "  total={} kept={} dropped_cyr_en={} dropped_date={} dropped_bad_agreement={}",
            mg.stats.total_rows,
            mg.stats.kept_rows,
            mg.stats.dropped_cyr_en,
            mg.stats.dropped_date_noise,
            mg.stats.dropped_bad_agreement
        );
        // Spot-check first 20 rows rejected by the rumorph agreement filter.
        use std::io::{BufRead, BufReader};
        let f = std::fs::File::open(csv_path).expect("reopen csv");
        let mut shown = 0usize;
        println!("  Sample dropped_bad_agreement rows:");
        for (i, line) in BufReader::new(f).lines().enumerate() {
            if i == 0 || shown >= 20 {
                continue;
            }
            let Ok(line) = line else { continue };
            let parts: Vec<&str> = line.splitn(3, ',').collect();
            if parts.len() < 3 {
                continue;
            }
            let en = parts[0].trim();
            let best = bookforge_ru_qa::select_best_term(parts[1].trim(), "lit");
            if !best.is_empty() && !morph.ru_phrase_has_valid_agreement(&best) {
                println!("    DROP: {en} => {best}");
                shown += 1;
            }
        }
    }

    let bibles = [
        r"d:\translator\new\output\shroud\Shroud_Adrian_Tchaikovsky__a3870a660a55_bible.json",
        r"d:\translator\new\output\batch\01_alien_clay\Alien_Clay_Adrian_Tchaikovsky_z-library_sk_1lib_sk_z-lib_sk__9b58cd73a4c1_bible.json",
        r"d:\translator\new\output\batch\02_death_of_the_author\Death_of_the_Author_Nnedi_Okorafor_z-library_sk_1lib_sk_z-lib_sk__b717c17158d5_bible.json",
        r"d:\translator\new\output\batch\04_nova_scotia_house\Nova_Scotia_House_Charlie_Porter_z-library_sk_1lib_sk_z-lib_sk__98a9cbfdc8b0_bible.json",
        r"d:\translator\new\output\batch\05_some_desperate_glory\Some_Desperate_Glory_Emily_Tesh_z-library_sk_1lib_sk_z-lib_sk_1__ae6e6c75af9f_bible.json",
        r"d:\translator\new\output\batch\07_captives_war_1_5_livesuit\The_Captive_s_War_1_5_-_Livesuit_James_S_A_Corey_z-library_sk_1lib_sk_z-lib_sk__2caeefe39196_bible.json",
        r"d:\translator\new\output\batch\10_the_optimist_sam_altman\The_Optimist__Sam_Altman__285c2911886c_bible.json",
        r"d:\translator\new\output\batch\11_the_scaling_curve\The_Scaling_Curve_Dario_Amodei_Anthropic_and_the_Race_to_Build_and_Survive_Superintelligence_St_John_Claude_z-library_sk_1lib_sk_z-lib_sk__72856b86d133_bible.json",
    ];
    println!("\nExisting Book Bibles:");
    for p in bibles {
        let path = Path::new(p);
        if !path.exists() {
            println!("  MISSING: {p}");
            continue;
        }
        match LegacyBible::load_json(path) {
            Ok(b) => {
                let gendered = b.characters.iter().filter(|c| c.gender.is_some()).count();
                println!(
                    "  OK  {} | genre={} names={} terms={} chars={} (gendered={})",
                    path.file_name().unwrap().to_string_lossy(),
                    b.genre,
                    b.name_rules.len(),
                    b.term_rules.len(),
                    b.characters.len(),
                    gendered
                );
            }
            Err(e) => println!("  ERR {p}: {e}"),
        }
    }
}
