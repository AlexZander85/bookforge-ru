#[cfg(not(feature = "syntax"))]
fn main() {
    eprintln!("reference_vectors requires --features syntax");
    std::process::exit(2);
}

#[cfg(feature = "syntax")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    extract::run()
}

#[cfg(feature = "syntax")]
mod extract {
    use bookforge_ru_qa::{
        MorphEngine, RuFeatureOptions, analyze_syntax_parity, audit_pair_with_options,
        check_ru_syntax_quality, literary::translationese,
        syntax_parity::check_clause_parity_stats,
    };
    use serde::Deserialize;
    use serde_json::{Value, json};
    use std::{
        collections::{BTreeMap, HashSet},
        io::{self, BufRead, Write},
        path::PathBuf,
    };

    #[derive(Deserialize)]
    struct Pair {
        id: String,
        en: String,
        ru: String,
        nonfiction: bool,
        narrator_gender: Option<String>,
    }

    struct Engines {
        dependencies: bool,
        naturalness: bool,
        morph: MorphEngine,
        en: ensyntax::Parser,
        ru: rusyntax::Parser,
    }

    fn pos(text: &str, english: bool, m: &MorphEngine) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        let lower = text.to_lowercase();
        for word in lower
            .split(|c: char| !c.is_alphabetic())
            .filter(|w| !w.is_empty())
        {
            let tag = if english {
                let d = m.en_dict();
                d.analyze(word)
                    .into_iter()
                    .find_map(|a| d.ud_tag(a.ud).map(|t| t.pos().to_string()))
            } else {
                let d = m.ru_dict();
                d.analyze(word)
                    .into_iter()
                    .find_map(|a| d.ud_tag(a.ud).map(|t| t.pos().to_string()))
            };
            *counts.entry(tag.unwrap_or_else(|| "X".into())).or_default() += 1;
        }
        counts
    }

    impl Engines {
        fn vector(&self, p: &Pair) -> Value {
            let m = &self.morph;
            if self.naturalness {
                let sentences = bookforge_ru_qa::syntax_parity::training_sentences(
                    &p.ru, false, &self.en, &self.ru, m,
                );
                let register = if p.nonfiction {
                    "nonfiction"
                } else if p.ru.starts_with(['—', '–', '-', '«']) {
                    "dialogue"
                } else {
                    "prose"
                };
                let result = bookforge_ru_qa::literary::naturalness::assess(&sentences, register);
                let phrase = bookforge_ru_qa::literary::naturalness::draft_phrase(&p.en);
                let note = phrase.and_then(|_| {
                    bookforge_ru_qa::check_syntax_parity_checks(
                        &p.en,
                        &p.ru,
                        Some(&self.ru),
                        Some(&self.en),
                        m,
                    )
                    .into_iter()
                    .find(|f| f.code == bookforge_ru_qa::literary::naturalness::CODE)
                });
                return json!({"id":p.id,"register":register,"result":result,
                    "draft":phrase,"hint":note});
            }
            if self.dependencies {
                use bookforge_ru_qa::syntax_parity::training_sentences;
                return json!({
                    "id":p.id,
                    "en":training_sentences(&p.en,true,&self.en,&self.ru,m),
                    "ru":training_sentences(&p.ru,false,&self.en,&self.ru,m),
                });
            }
            let s = analyze_syntax_parity(&p.en, &p.ru, &self.en, &self.ru, m);
            if p.ru.is_empty() {
                return json!({"id": p.id,"en":pos(&p.en,true,m),"en_lemmas":m.en_lemmas(&p.en),
                    "sentences":[m.count_sentences_en(&p.en),0],"depth":[s.en_max_depth,0],
                    "clauses":[s.en_clauses,0]});
            }
            let opts = RuFeatureOptions {
                is_nonfiction: p.nonfiction,
                ..Default::default()
            };
            let mut qa = audit_pair_with_options(&p.en, &p.ru, &[], &HashSet::new(), m, &opts);
            qa.findings
                .extend(check_clause_parity_stats(s, &p.en, &p.ru));
            qa.findings
                .extend(check_ru_syntax_quality(&p.ru, &self.ru, m));
            let rhythm = m.sentence_rhythm_ru(&p.ru);
            let tr = translationese::bundled(m)
                .expect("bundled classifier")
                .assess(&p.ru, m);
            let mut findings: Vec<_> = qa
                .findings
                .iter()
                .map(|f| (f.code.as_str(), f.severity))
                .collect();
            if let Some(gender) = p.narrator_gender.as_deref()
                && !bookforge_ru_qa::check_first_person_gender_slips_with_morph(&p.ru, gender, m)
                    .is_empty()
            {
                findings.push(("gender_slip", bookforge_ru_qa::Severity::Warning));
            }
            let mut observed = BTreeMap::new();
            for f in &qa.findings {
                let (data, n) = match f.code.as_str() {
                    "RU-ASPECT-HINT" => (&f.message, 2),
                    "STYLE-CRUTCH" | "POSSESSIVE-BLOAT" | "STYLE-DEBT" => (&f.snippet, 1),
                    _ => continue,
                };
                let values = data
                    .split(|c: char| !c.is_ascii_digit())
                    .filter_map(|s| s.parse::<usize>().ok())
                    .take(n)
                    .collect::<Vec<_>>();
                assert_eq!(
                    values.len(),
                    n,
                    "unexpected diagnostic format for {}",
                    f.code
                );
                observed
                    .entry(&f.code)
                    .or_insert_with(Vec::new)
                    .push(values);
            }
            json!({"id": p.id,"observed":observed,"en":pos(&p.en,true,m),"ru":pos(&p.ru,false,m),
                "en_lemmas":m.en_lemmas(&p.en),"ru_lemmas":m.ru_lemmas(&p.ru),
                "sentences":[qa.en_sentences,qa.ru_sentences],"depth":[s.en_max_depth,s.ru_max_depth],
                "clauses":[s.en_clauses,s.ru_clauses],"rhythm":qa.rhythm_score,"run":rhythm.monotonous_run,
                "translationese":tr.map(|t|(t.score,t.reasons.len())),"findings":findings})
        }
    }

    pub fn run() -> Result<(), Box<dyn std::error::Error>> {
        let path = PathBuf::from(std::env::args_os().nth(1).ok_or("expected models folder")?);
        let workers = std::env::args()
            .nth(2)
            .unwrap_or_else(|| "4".to_owned())
            .parse::<usize>()?
            .clamp(1, 12);
        let engines = Engines {
            dependencies: matches!(std::env::args().nth(3).as_deref(), Some("dependencies")),
            naturalness: matches!(std::env::args().nth(3).as_deref(), Some("naturalness")),
            morph: MorphEngine::bundled()?,
            en: ensyntax::Parser::from_path(path.join("en-syntax.bin"))?,
            ru: rusyntax::Parser::from_path(path.join("ru-syntax.bin"))?,
        };
        let mut output = io::BufWriter::new(io::stdout().lock());
        let mut lines = io::stdin().lock().lines();
        loop {
            let rows = lines
                .by_ref()
                .take(workers * 24)
                .map(|l| Ok(serde_json::from_str::<Pair>(&l?)?))
                .collect::<Result<Vec<_>, Box<dyn std::error::Error>>>()?;
            if rows.is_empty() {
                break;
            }
            let groups = std::thread::scope(|scope| {
                let jobs = rows
                    .chunks(rows.len().div_ceil(workers))
                    .map(|chunk| {
                        scope.spawn(|| chunk.iter().map(|p| engines.vector(p)).collect::<Vec<_>>())
                    })
                    .collect::<Vec<_>>();
                jobs.into_iter()
                    .map(|j| j.join().expect("feature extractor panicked"))
                    .collect::<Vec<_>>()
            });
            for row in groups.into_iter().flatten() {
                serde_json::to_writer(&mut output, &row)?;
                writeln!(output)?;
            }
            output.flush()?;
        }
        Ok(())
    }
}
