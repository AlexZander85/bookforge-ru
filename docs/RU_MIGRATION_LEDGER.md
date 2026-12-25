# RU Migration & Preservation Ledger (`bookforge-ru`)

Guarantees **zero dropped assets** (`Dropped == 0`) while combining `JunjoSick/bookforge` v3.0.0 with our existing `d:\translator\new` pipeline, `SergeyShk`'s pure-Rust NLP crates, and the best verified techniques from the 5 reference repositories.

## 1. Existing User Assets (`d:\translator\new`)

| ID | Source | Asset | Destination in `bookforge-ru` | Status |
|---|---|---|---|---|
| OWN-01 | `new/glossary/ULTIMATE_GLOSSARY.csv` (315,766 rows) | Genre-tagged EN→RU master glossary (`::lit`, `::sci`, `::biz`, `::pub`, `::gen`) | `crates/bookforge-ru-qa/src/glossary_master.rs` + `ru-qa import-master-glossary` (SQLite `glossary_terms`, `rumorph` validated) | `done` |
| OWN-02 | `new/output/**/bible.json` (8 verified Bibles) | `Shroud`, `01_alien_clay`, `02_death_of_the_author`, `04_nova_scotia_house`, `05_some_desperate_glory`, `07_captives_war_1_5_livesuit`, `10_the_optimist_sam_altman`, `11_the_scaling_curve` | `crates/bookforge-ru-qa/src/bible_import.rs` + `ru-qa index-bible` / `ru-qa audit --bible` | `done` |
| OWN-03 | `new/app/prompts/logic.py` | `NEGATIVE_RULES_BLOCK`, `COMMON_RULES_FULL`, `EDITOR_PROMPT_TEMPLATE`, `PROOFREADER_PROMPT_TEMPLATE` | `crates/bookforge-ru-qa/src/prompts_ru.rs` + wired in `bookforge-llm/src/ru_prompts.rs` (`batch/rendering.rs` + `scheduler.rs`) | `done` |
| OWN-04 | `new/app/pipeline/runtime_constants.py` | `INSTRUCT_FICTION_FULL`, `INSTRUCT_NONFICTION_FULL`, `CRITIC_PROMPT_TEMPLATE`, 8 `FEW_SHOT_NONFICTION_*` packs (Business, Bio, Science, Health, Psychology, Finance, Journalism, General) | `crates/bookforge-ru-qa/src/prompts_ru.rs` + wired in `bookforge-llm/src/ru_prompts.rs` | `done` |
| OWN-05 | `new/app/quality/patch_judge.py` | Surgical minimal patches + fail-closed blind judge verification (never full blind rewrite) | `crates/bookforge-llm/src/patch_judge.rs` | `done` |
| OWN-06 | `new/app/pipeline/book_translator.py` | `_postprocess_russian_text()` (dialogue `— `, safe calques, safe redundant possessives, punctuation spacing preserving ` — `, echo-line removal, `[СБОЙ:...]` removal) | `crates/bookforge-ru-qa/src/typography.rs` + wired in `translate/finalization.rs` (after draft and after patches) | `done` |
| OWN-07 | `new/app/quality/foundation.py` | `RussianLinguisticAnalyzer` (sentence rhythm score, case coherence, ADJ+NOUN agreement, `CALQUE_RELATIVE_WAS`, `CALQUE_PASSIVE_PARTICIPLE`, `CALQUE_LONG_NOUN_CHAIN`) | `crates/bookforge-ru-qa/src/morph_qa.rs` + `style_drift.rs` (CV corridor, NOUN+Gen via `rumorph`, `rusyntax`) | `done` |
| OWN-08 | `new/app/quality/mqm_priors.py` & `audit.py` | `MQM_PRIORS_WMT_ENRU` (35,325 WMT rows) + `mqm_tags_cpu` (`accuracy`/`terminology`/`fluency`/`style`) | `crates/bookforge-ru-qa/src/lib.rs` (`MqmDimension`, `RuQaReport`) | `in_progress` |
| OWN-09 | `new/app/core/rate_limits.py` & `engines/api/gemini.py` | `KeyManagerV106` per-`(model, key_idx)` rate limiter + single 429 penalty + health cooldowns | `crates/bookforge-llm/src/multi_key.rs` (opt-in Gemini rotator + `ru-qa keys-status`) | `done` |
| OWN-10 | `new/app/pipeline/book_translator.py` | `_normalize_bible_data()`, `<seg>` system-prompt override, single `count_tokens`, `MAX_TOKENS` bump+retry | BookForge native JSON/marker validation + `bible_import.rs` | `planned` |

## 2. `SergeyShk` Pure-Rust NLP Stack (Edition 2024, MIT)

| ID | Crate | Role in `bookforge-ru` | Status |
|---|---|---|---|
| NLP-01 | `anyseg = "0.7.0"` | Fast EN & RU tokenization and sentence splitting (`count_sentences`, rhythm, boundaries) | `in_progress` |
| NLP-02 | `rumorph = "0.8.0"` (`bundled`) | OpenCorpora+Wiktionary morphology: unknown RU words (typos/neologisms), lemmas, UD features, case coherence, master glossary validation | `in_progress` |
| NLP-03 | `enmorph = "0.1.1"` (`bundled`) | EN lemmas/POS/pronouns for deterministic candidate indexing & Bible verification | `in_progress` |
| NLP-04 | `rusyntax = "0.3.0"` (`ru-syntax.bin`, CC BY-SA 4.0) | BiLSTM RU dependency parser: `nsubj`/`nsubj:pass` + `conj` predicate gender agreement | `crates/bookforge-ru-qa/src/gender.rs` (`--features syntax`, verified on `models/ru-syntax.bin`) | `done` |
| NLP-05 | `ensyntax = "0.1.0"` (`en-syntax.bin`, CC BY-SA 4.0) | BiLSTM EN dependency parser: exact subject→pronoun links for preflight Bible gender checks | `crates/bookforge-ru-qa/src/bible_index.rs` + `ru-qa index-bible` (`models/en-syntax.bin`) | `done` |

## 3. Reference Repositories Cherry-Picks

| ID | Repo | Technique | Destination | Status |
|---|---|---|---|---|
| REF-01 | `NW15D/sunny-narrator` | `<characters>` verb-form examples (`Вашти — она (сказала)`) | `src/prompts_ru.rs` | `in_progress` |
| REF-02 | `NW15D/sunny-narrator` | Mixed-alphabet word detector (`dошло`, `Gород`) + foreign word whitelist | `src/script_guard.rs` | `in_progress` |
| REF-03 | `NW15D/sunny-narrator` | Quote/colon barriers + Slavic ending cross-check (`_slavic_form`) + honorifics Bible preflight | `crates/bookforge-ru-qa/src/gender.rs` (`RuSyntaxChecker` + `check_adjacent_gender_slips`) | `done` |
| REF-04 | `NW15D/sunny-narrator` | "Do not re-check glossary" critic rule + `presence_penalty` | `src/prompts_ru.rs` | `in_progress` |
| REF-05 | `Biga73/translator` | `NUMBER_RE` / `TIME_RE` / `NUMBER_WORDS` (`1:24,000`, `5:39 P.M.`, `#1 → первой`) + `PROMPT_LEAK_RE` | `src/numbers.rs` + `src/script_guard.rs` | `in_progress` |
| REF-06 | `Biga73/translator` | Count-guided 1-word semantic judge (`yes`/`no` + `anyseg` EN/RU sentence counts) | `crates/bookforge-llm/src/semantic_judge.rs` | `done` |
| REF-07 | `Biga73/translator` | Malformed inline-marker normalization (`〖n〗`, `【n】`, `/n]]` → `⟦/n⟧`) | `crates/bookforge-llm/src/validation.rs` + BookForge `<m1>` unpaired leak detector in `script_guard.rs` | `done` |
| REF-08 | `Biga73/translator` | Deterministic capitalized + lowercase 2–3-word term candidate indexer | `crates/bookforge-ru-qa/src/bible_index.rs` + `ru-qa index-bible` | `done` |
| REF-09 | `gtsulaia09/bookReader` | Unknown Russian words + targeted micro-fix accepted only if unknown drops & length ±10% | `src/morph_qa.rs` | `in_progress` |
| REF-10 | `Crabbb/book-translate` | Paired EN↔RU `style.yaml` (`CHAT`, `GOV`, `CALQ`, `STAMP`, `KANC`, `PLEO`, `TYPO`) | `src/style_drift.rs` | `in_progress` |
| REF-11 | `Crabbb/book-translate` | EN↔RU semantic-drift heuristics (`NEG`, `MODAL`, `LOGIC`, 1st-person `we`) | `src/style_drift.rs` | `in_progress` |
| REF-12 | `Crabbb/book-translate` | `AC-01…AC-09` acceptance passport bound to source/output SHA-256 | `crates/bookforge-ru-qa/src/acceptance.rs` | `done` |
| REF-13 | `a5ynchr0ny/BookCraft-LLM-rs` | Exit code `3` on quota/402 without writing `EN-FALLBACK`; Aho-Corasick alias drift matching | `src/morph_qa.rs` + `bookforge-llm/src/batch/execution.rs` | `in_progress` |
