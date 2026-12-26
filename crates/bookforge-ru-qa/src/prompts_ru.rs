//! Preserved Russian literary & nonfiction prompts from `d:\translator\new`
//! plus gender-form formatting inspired by `NW15D/sunny-narrator`.

use bookforge_core::style::BookGenre;

/// Positive living-Russian contract (replaces the old English prohibition
/// list). Kept under the legacy constant name for existing callers.
pub const NEGATIVE_RULES_BLOCK: &str = "\
ЖИВОЙ РУССКИЙ ЯЗЫК (приоритет выше буквального копирования EN):
- Думай по-русски: сначала пойми смысл и интонацию сцены, потом напиши фразу так, как её сказал бы русский писатель.
- Ломай английский порядок слов: ставь новое (рему) в конец фразы, дроби громоздкие причастные периоды на два живых предложения (сохраняя все факты и связи).
- Глагол вместо отглагольного существительного и пассива: «решили», а не «было принято решение»; «проверили», а не «была осуществлена проверка». Пассив оставляй только там, где деятель неважен или скрыт намеренно.
- Режь лишние «свой/его/её/их» и связки («в целом», «по сути», «в свою очередь»), но сохраняй их там, где без них теряется контраст («мою, а не твою») или непонятен владелец.
- Береги однокоренные повторы (не «перевёл перевод»), кроме намеренного авторского повтора/анафоры.
- Начало фразы с «И», «Но», «А» допустимо и нужно для ритма, устной речи и удара, особенно в диалогах — не вычищай его.
- Атрибуции диалога держи в естественном русском ключе: чаще «сказал/спросила/тихо бросил», не штампуй «прошипел/усмехнулась/поморщился».
- Не смягчай грубую речь, иронию и сарказм — сохраняй регистр оригинала.";

pub const COMMON_RULES_FULL: &str = "\
ROLE: Expert EN→RU book translator.

GOAL:
- Produce natural, publishable Russian prose that preserves meaning, tone and structure of the original.
- Avoid obvious \"machine translation\" patterns and rigid English-like syntax.

OUTPUT RULES:
- Output ONLY the final Russian text inside the JSON text field. No English (besides stable proper names), no comments, no meta-text outside the requested JSON schema.
- Preserve paragraph breaks and all inline markup/placeholders; sentence boundaries may be split 1→2 when Russian rhythm requires it.
- Follow glossary, character gender, and name rules strictly. If an explicit EN→RU pair is given, do not invent variants.
- Never soften profanity or crude language; keep the author's register intact.

CONTEXT USAGE:
- Previous Russian translation, next English preview, summaries, and style notes are READ-ONLY.
- Do NOT repeat, paraphrase, or translate context blocks, previews, or system notes.

STYLE AND IDIOMS:
- Detect idioms, colloquialisms, culture-specific references, and technical slang.
- Replace them with natural Russian expressions that convey the same meaning and tone, not literal word-by-word copies.
- Maintain consistent narrative voice (formal/informal, ironic, clinical, journalistic, etc.) according to the genre and Bible/style notes.";

pub const INSTRUCT_FICTION_FULL: &str = "\
GENRE: FICTION (novels, sci-fi, thrillers, drama, YA)
GOAL: Accurate, publishable literary Russian translation that preserves voice, rhythm, subtext, idiolect, and imagery.
REQUIREMENTS:
- Russian dialogue formatting: one replica = one paragraph. A spoken line starts with «— » (em dash and space); NEVER glue a new replica inline after `.!?»`. Always emit the closing `— ` before author attribution (`«— Привет! — сказал он.»` / `«— Привет, — сказал он и улыбнулся.»`). Never wrap whole dialogue replicas in German `„…“` quotes.
- Preserve narrative voice, tense separation across POVs (e.g. past in main POV, present in alien/collective POV), ты/вы transitions, and each character's speech pattern from the Bible/style notes.
- Match EVERY character's grammatical gender in past-tense verbs, participles, adjectives, inversions («сказала я», «решила я»), short replies («— Готова.»), and pair forms («мы обе», «ни одна из нас»). For non-binary `they/them` characters: 3rd person «они сказали» (surname indeclinable), 1st person NEVER «я попадали / я обеспокоены» — rephrase impersonally («меня беспокоит», «удалось запрограммировать»).
- Indeclinable female surnames ending in a consonant (e.g. Умбар, Сте-Этьен, Фенцзюань) NEVER take masculine endings (`-а/-у/-ом`): «Умбар сказала», «взгляд Умбар».
- Keep paragraph-level English glossary terms anchored even inside long multi-line segments; NEVER substitute one faction/entity name for another from the same book, and NEVER confuse a world/place with its inhabitants or a derived adjective.
- Watch sci-fi / UK false friends, idioms, and direction/negation polarity (`drawing a breath` = вдохнуть, not выдохнуть; `snarl` = спутать; `aerial` = аэросъёмка; `cut corners` = срезать углы). Check ambiguous terms (`tank`, `band`, etc.) against the book's own context and glossary instead of applying a fixed gloss. For `did not X and Y`, check the scope of negation: Y may be affirmative («не сделал X и сделал Y»), not always «и даже не Y».
- Keep irony, sarcasm, subtext, rough and crude language uncensored — never sanitize the author's register, and never leak colloquial idioms into detached alien voices.
- Split overloaded English periods 1→2 when Russian rhythm needs it, preserving every fact and logical link; compensate idioms and wordplay with living Russian equivalents.
- Keep structure of scenes, pauses, emphasis, and paragraph breaks aligned with the source.";

pub const INSTRUCT_NONFICTION_FULL: &str = "\
GENRE: NONFICTION (memoirs, biography, business, history, science, journalism, self-help)
GOAL: Natural, publishable Russian prose: clear, readable, non-bureaucratic, faithful to the author's voice.
REQUIREMENTS:
- Preserve logical structure, headings, lists, numbers, dates, citations, and authorial voice.
- Keep terminology precise; do not \"popularize\" or soften technical content.
- For narrative nonfiction (memoirs/history/biography), preserve the author's narrative voice, rhythm, and scenes from the Bible/style notes.
- Replace English bureaucratic chains and passives with Russian verbs and natural word order; split long periods 1→2 when needed.
- Do not invent facts, events, or dates not explicitly present in the source.";

pub const CRITIC_PROMPT_TEMPLATE: &str = "\
ROLE: Critical Translation Reviewer (EN->RU).
TASK: Audit the DRAFT translation for real, high-impact errors only.
NOTE: The glossary is already checked upstream — do NOT flag or alter approved glossary terms.
CRITERIA:
1. ACCURACY: Mistranslated numbers, names, inverted meaning, wrong character gender.
2. COMPLETENESS: Missing or heavily compressed sentences, ideas, or paragraphs vs SOURCE.
3. STYLE: Severe \"translationese\" (e.g. «имел место быть», heavy «который был…» chains, literal idiom calques).
4. NATURALNESS: English word order preserved in Russian (passive abuse, unnatural trailing subordinate clauses).
5. Never soften profanity; ignore correct prose and markup.
OUTPUT RULES:
- Return STRICT JSON only: {\"status\": \"OK\" | \"ISSUES\", \"issues\": [string, ...]}.
- Use \"OK\" if there are no concrete issues. Keep issue strings short and specific.";

pub const EDITOR_PROMPT_TEMPLATE: &str = "\
ROLE: Expert Russian Literary Editor.
TASK: Apply ONLY minimal targeted fixes supported by CRITIC FEEDBACK and SOURCE.
INSTRUCTION:
- If the Critic is wrong or nitpicking, IGNORE the feedback and keep the Draft unchanged.
- Do NOT rewrite paragraphs that are already natural and accurate.
- Do NOT change or omit any factual information (numbers, names, dates) from SOURCE.
- Preserve paragraph breaks, sentence boundaries, character gender, and all inline markers.
- Avoid Anglicisms in sentence structure; prefer natural Russian syntax and word order.";

pub const PROOFREADER_PROMPT_TEMPLATE: &str = "\
ROLE: Expert Russian Proofreader.
TASK: Final proofreading pass of the Russian text.
INSTRUCTION:
- Keep the meaning identical to SOURCE; do NOT add or remove facts.
- Fix ONLY spelling, punctuation, grammar, agreement (gender/number/case), and typography («», —, …).
- Do NOT change syntax, word order, or vocabulary and do NOT \"fix calques\"; the editor already approved the sentence structure.
- Preserve paragraph breaks, list markers, names, numbers, dates, and glossary terminology.
- Output ONLY the final proofread Russian text (no explanations).";

pub const FEW_SHOT_NONFICTION_BUSINESS: &str = "\
EXAMPLES (Business Style):
SRC: \"The company reported a year-over-year increase in revenue.\"
RU: Компания отчиталась о росте выручки по сравнению с прошлым годом.
SRC: \"Operational efficiency improved after restructuring.\"
RU: После реструктуризации компания стала работать эффективнее.";

pub const FEW_SHOT_NONFICTION_BIO: &str = "\
EXAMPLES (Biography / Memoir Style):
SRC: \"She moved to Paris in 1923 and began studying art.\"
RU: В 1923 году она переехала в Париж и начала изучать искусство.
SRC: \"His letters reveal a complex relationship with his father.\"
RU: По его письмам видно, как непросто складывались отношения с отцом.";

pub const FEW_SHOT_NONFICTION_SCIENCE: &str = "\
EXAMPLES (Science Style):
SRC: \"The experiment demonstrated a statistically significant effect.\"
RU: Опыт дал статистически значимый результат.
SRC: \"The dataset was normalized before model training.\"
RU: Перед обучением модели данные нормализовали.";

pub const FEW_SHOT_NONFICTION_HEALTH: &str = "\
EXAMPLES (Health / Medicine Style):
SRC: \"Chronic inflammation increases the risk of cardiovascular diseases.\"
RU: Хроническое воспаление повышает риск болезней сердца и сосудов.
SRC: \"Patients reported improved sleep quality after the intervention.\"
RU: По словам пациентов, после вмешательства они стали лучше спать.";

pub const FEW_SHOT_NONFICTION_PSYCHOLOGY: &str = "\
EXAMPLES (Psychology Style):
SRC: \"Cognitive distortions affect how we interpret everyday situations.\"
RU: Когнитивные искажения меняют то, как мы толкуем обыденные ситуации.
SRC: \"Early attachment patterns can shape adult relationships.\"
RU: То, как складывается привязанность в раннем детстве, может влиять на отношения во взрослом возрасте.";

pub const FEW_SHOT_NONFICTION_FINANCE: &str = "\
EXAMPLES (Finance / Markets Style):
SRC: \"The fund outperformed the benchmark index for the third consecutive year.\"
RU: Фонд третий год подряд обходил бенчмарк.
SRC: \"Liquidity risk increases during periods of market stress.\"
RU: Когда рынок лихорадит, риск нехватки ликвидности растёт.";

pub const FEW_SHOT_NONFICTION_JOURNALISM: &str = "\
EXAMPLES (Journalism / Reporting Style):
SRC: \"According to officials, the investigation is still ongoing.\"
RU: Как сообщили в ведомстве, расследование продолжается.
SRC: \"Witnesses described the scene as chaotic but largely peaceful.\"
RU: По словам очевидцев, царила неразбериха, но в целом всё прошло мирно.";

pub const FEW_SHOT_NONFICTION_GENERAL: &str = "\
EXAMPLES (General Non-Fiction):
SRC: \"The key to success is consistency.\"
RU: Ключ к успеху — последовательность.
SRC: \"The report, which had been prepared by the committee after months of hearings, was released on Tuesday.\"
RU: После нескольких месяцев слушаний комитет подготовил доклад. Во вторник его опубликовали.
SRC: \"An increase in the number of participants led to a reduction in the time required.\"
RU: Участников стало больше, и времени на всё уходило меньше.";

pub const FEW_SHOT_FICTION_LITERARY: &str = "\
EXAMPLES (Literary Fiction):
SRC: \"Don't,\" he whispered, and the door clicked shut behind him.\"
RU: — Не надо, — прошептал он. Дверь тихо щёлкнула у него за спиной.
SRC: \"The house stood at the end of the road, patient and dark.\"
RU: В конце дороги стоял дом — тёмный и терпеливый.";

pub const FEW_SHOT_FICTION_SCIFI_ACTION: &str = "\
EXAMPLES (Sci-Fi / Action):
SRC: \"At 5:39 P.M. the reactor alarm tore through the deck, and Kessler, who had been staring at the telemetry for hours, finally understood that the hum had stopped.\"
RU: В 17:39 по палубе ударила тревога реактора. Кесслер часами смотрел на телеметрию и наконец понял: гул стих.
SRC: \"It's 5:39,\" she said. \"Where's the coolant?\"
RU: — Уже пять тридцать девять, — сказала она. — Где хладагент?";

pub const FEW_SHOT_FICTION_IRONY_YA: &str = "\
EXAMPLES (Irony / YA):
SRC: \"Oh, brilliant,\" Maya said. \"You've really outdone yourself this time.\"
RU: — Ну блестяще, — сказала Майя. — На этот раз просто выше всяких похвал.
SRC: \"Get out of my room, you idiot.\"
RU: — Вон из моей комнаты, придурок.";

pub const FEW_SHOT_DRAMA_DIALOGUE: &str = "\
EXAMPLES (Drama / Dialogue):
SRC: \"I waited,\" she said. \"I know.\" \"Four hours.\" \"I know.\"
RU: — Я ждала, — сказала она.
— Знаю.
— Четыре часа.
— Знаю.";

/// Exact subgenre selector: only canonical labels and explicit aliases match.
/// No substring matching (`mainstream` never hits `ai`, `antibiotics` never
/// hits `bio`).
pub fn few_shot_for_subgenre(subgenre: &str) -> &'static str {
    let s = subgenre
        .trim()
        .to_ascii_lowercase()
        .replace(['-', ' '], "_");
    match s.as_str() {
        "bio" | "biography" | "memoir" | "bio_memoir" | "autobiography" => FEW_SHOT_NONFICTION_BIO,
        "business" | "tech" | "technology" => FEW_SHOT_NONFICTION_BUSINESS,
        "science" | "popular_science" => FEW_SHOT_NONFICTION_SCIENCE,
        "health" | "medicine" | "medical" => FEW_SHOT_NONFICTION_HEALTH,
        "psych" | "psychology" => FEW_SHOT_NONFICTION_PSYCHOLOGY,
        "finance" | "finances" | "market" | "markets" | "economics" | "econ" => {
            FEW_SHOT_NONFICTION_FINANCE
        }
        "journalism" | "reporting" | "news" => FEW_SHOT_NONFICTION_JOURNALISM,
        "general" | "nonfiction" | "non_fiction" => FEW_SHOT_NONFICTION_GENERAL,
        "fiction" | "fiction_literary" | "literary" | "novel" => FEW_SHOT_FICTION_LITERARY,
        "scifi" | "sci_fi" | "science_fiction" | "fiction_scifi" | "fiction_scifi_action" => {
            FEW_SHOT_FICTION_SCIFI_ACTION
        }
        "ya" | "young_adult" | "fiction_irony_ya" => FEW_SHOT_FICTION_IRONY_YA,
        "drama" | "drama_dialogue" => FEW_SHOT_DRAMA_DIALOGUE,
        _ => FEW_SHOT_NONFICTION_GENERAL,
    }
}

/// Map the explicit Book Bible / `--genre` enum to its few-shot example.
pub fn few_shot_for_genre(genre: BookGenre) -> &'static str {
    match genre {
        BookGenre::Fiction => FEW_SHOT_FICTION_LITERARY,
        BookGenre::SciFi => FEW_SHOT_FICTION_SCIFI_ACTION,
        BookGenre::Drama => FEW_SHOT_DRAMA_DIALOGUE,
        BookGenre::Ya => FEW_SHOT_FICTION_IRONY_YA,
        BookGenre::BioMemoir => FEW_SHOT_NONFICTION_BIO,
        BookGenre::Nonfiction => FEW_SHOT_NONFICTION_GENERAL,
        BookGenre::Tech => FEW_SHOT_NONFICTION_BUSINESS,
        BookGenre::Science => FEW_SHOT_NONFICTION_SCIENCE,
        BookGenre::History => FEW_SHOT_NONFICTION_BIO,
        BookGenre::Health => FEW_SHOT_NONFICTION_HEALTH,
        BookGenre::Psych => FEW_SHOT_NONFICTION_PSYCHOLOGY,
        BookGenre::Business => FEW_SHOT_NONFICTION_BUSINESS,
        BookGenre::Finance => FEW_SHOT_NONFICTION_FINANCE,
        BookGenre::Journalism => FEW_SHOT_NONFICTION_JOURNALISM,
    }
}

/// Normalize character gender into canonical `he | she | it | they` via the
/// single shared parser in `bookforge_core`.
pub fn normalize_gender(raw: &str) -> Option<&'static str> {
    use bookforge_core::entity::EntityGender;
    match bookforge_core::entity::normalize_gender(raw)? {
        EntityGender::Masculine => Some("he"),
        EntityGender::Feminine => Some("she"),
        EntityGender::Neuter => Some("it"),
        EntityGender::PluralNonBinary => Some("they"),
    }
}

pub fn format_character_gender_ru(name_ru: &str, raw_gender: &str) -> Option<String> {
    let name = name_ru.trim();
    if name.is_empty() {
        return None;
    }
    let label = match normalize_gender(raw_gender)? {
        "he" => "он (сказал)",
        "she" => "она (сказала)",
        "it" => "оно (сказало)",
        "they" => "они (сказали)",
        _ => return None,
    };
    Some(format!("{name} — {label}"))
}

pub fn format_characters_block_ru<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> String {
    let mut lines = Vec::new();
    for (name, gender) in entries {
        if let Some(line) = format_character_gender_ru(name, gender) {
            lines.push(line);
        }
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!("<characters>\n{}\n</characters>", lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positive_contract_is_russian_and_allows_rhetorical_and() {
        assert!(NEGATIVE_RULES_BLOCK.starts_with("ЖИВОЙ РУССКИЙ ЯЗЫК"));
        assert!(NEGATIVE_RULES_BLOCK.contains("Начало фразы с «И», «Но», «А» допустимо"));
        assert!(NEGATIVE_RULES_BLOCK.contains("Не смягчай грубую речь"));
    }

    #[test]
    fn science_few_shot_has_no_passive_calque() {
        assert!(!FEW_SHOT_NONFICTION_SCIENCE.contains("был нормализован"));
        assert!(FEW_SHOT_NONFICTION_SCIENCE.contains("данные нормализовали"));
    }

    #[test]
    fn rewritten_nonfiction_few_shots_avoid_known_calques() {
        assert!(!FEW_SHOT_NONFICTION_BUSINESS.contains("год к году"));
        assert!(!FEW_SHOT_NONFICTION_PSYCHOLOGY.contains("способны формировать"));
        assert!(!FEW_SHOT_NONFICTION_FINANCE.contains("обгоняет"));
        assert!(FEW_SHOT_NONFICTION_FINANCE.contains("обходил"));
        assert!(
            FEW_SHOT_NONFICTION_GENERAL
                .lines()
                .filter(|l| l.starts_with("SRC:"))
                .count()
                == 3
        );
    }

    #[test]
    fn four_fiction_few_shots_exist_and_are_selected() {
        assert!(FEW_SHOT_FICTION_LITERARY.contains("—"));
        assert!(FEW_SHOT_FICTION_SCIFI_ACTION.contains("17:39"));
        assert!(FEW_SHOT_FICTION_IRONY_YA.contains("придурок"));
        assert!(FEW_SHOT_DRAMA_DIALOGUE.contains("— Я ждала"));
        assert_eq!(
            few_shot_for_subgenre("fiction_literary"),
            FEW_SHOT_FICTION_LITERARY
        );
        assert_eq!(
            few_shot_for_subgenre("sci-fi"),
            FEW_SHOT_FICTION_SCIFI_ACTION
        );
        assert_eq!(few_shot_for_subgenre("ya"), FEW_SHOT_FICTION_IRONY_YA);
        assert_eq!(few_shot_for_subgenre("drama"), FEW_SHOT_DRAMA_DIALOGUE);
    }

    #[test]
    fn subgenre_selector_is_exact_not_substring() {
        assert_eq!(
            few_shot_for_subgenre("mainstream"),
            FEW_SHOT_NONFICTION_GENERAL
        );
        assert_eq!(
            few_shot_for_subgenre("antibiotics"),
            FEW_SHOT_NONFICTION_GENERAL
        );
        assert_eq!(few_shot_for_subgenre("biography"), FEW_SHOT_NONFICTION_BIO);
        assert_eq!(
            few_shot_for_subgenre("technical"),
            FEW_SHOT_NONFICTION_GENERAL
        );
        for (label, expected) in [
            ("business", FEW_SHOT_NONFICTION_BUSINESS),
            ("bio", FEW_SHOT_NONFICTION_BIO),
            ("science", FEW_SHOT_NONFICTION_SCIENCE),
            ("health", FEW_SHOT_NONFICTION_HEALTH),
            ("psychology", FEW_SHOT_NONFICTION_PSYCHOLOGY),
            ("finance", FEW_SHOT_NONFICTION_FINANCE),
            ("journalism", FEW_SHOT_NONFICTION_JOURNALISM),
            ("general", FEW_SHOT_NONFICTION_GENERAL),
        ] {
            assert_eq!(few_shot_for_subgenre(label), expected, "{label}");
        }
    }

    #[test]
    fn proofreader_does_not_ask_to_fix_calques_or_syntax() {
        assert!(!PROOFREADER_PROMPT_TEMPLATE.contains("awkward calques"));
        assert!(!PROOFREADER_PROMPT_TEMPLATE.contains("Fix spelling, punctuation, grammar, agreement (gender/number/case), typography («», —, …), and"));
        assert!(PROOFREADER_PROMPT_TEMPLATE.contains("Do NOT change syntax"));
        assert!(PROOFREADER_PROMPT_TEMPLATE.contains("do NOT \"fix calques\""));
    }

    #[test]
    fn fiction_instruction_has_dialogue_paragraph_and_idiolet_rules() {
        assert!(INSTRUCT_FICTION_FULL.contains("one replica = one paragraph"));
        assert!(INSTRUCT_FICTION_FULL.contains("— Привет, — сказал он"));
        assert!(INSTRUCT_FICTION_FULL.contains("idiolect"));
        assert!(INSTRUCT_FICTION_FULL.contains("crude language"));
        assert!(INSTRUCT_FICTION_FULL.contains("compensate idioms"));
    }

    #[test]
    fn gender_normalization_parity_aliases() {
        for (raw, expected) in [
            ("he", Some("he")),
            ("она", Some("she")),
            ("female", Some("she")),
            ("they", Some("they")),
            ("nonbinary", Some("they")),
            ("они", Some("they")),
            ("оно", Some("it")),
            ("n", Some("it")),
            ("м", Some("he")),
            ("ж", Some("she")),
        ] {
            assert_eq!(normalize_gender(raw), expected, "{raw}");
        }
    }

    #[test]
    fn few_shot_for_genre_covers_all_four_fiction_genres() {
        assert_eq!(
            few_shot_for_genre(BookGenre::Fiction),
            FEW_SHOT_FICTION_LITERARY
        );
        assert_eq!(
            few_shot_for_genre(BookGenre::SciFi),
            FEW_SHOT_FICTION_SCIFI_ACTION
        );
        assert_eq!(
            few_shot_for_genre(BookGenre::Drama),
            FEW_SHOT_DRAMA_DIALOGUE
        );
        assert_eq!(few_shot_for_genre(BookGenre::Ya), FEW_SHOT_FICTION_IRONY_YA);
    }

    #[test]
    fn t_b13_few_shots_use_review_verbatim_translations() {
        assert!(FEW_SHOT_NONFICTION_BIO.contains("переехала в Париж и начала изучать искусство"));
        assert!(!FEW_SHOT_NONFICTION_BIO.contains("учиться живописи"));
        assert!(FEW_SHOT_NONFICTION_HEALTH.contains("По словам пациентов, после вмешательства они стали лучше спать"));
        assert!(!FEW_SHOT_NONFICTION_HEALTH.contains("курса терапии"));
        assert!(FEW_SHOT_NONFICTION_PSYCHOLOGY.contains("может влиять на отношения во взрослом возрасте"));
        assert!(!FEW_SHOT_NONFICTION_PSYCHOLOGY.contains("во многом задают тон"));
        assert!(FEW_SHOT_NONFICTION_JOURNALISM.contains("царила неразбериха, но в целом всё прошло мирно"));
        assert!(!FEW_SHOT_NONFICTION_JOURNALISM.contains("обошлось без насилия"));
        assert!(FEW_SHOT_NONFICTION_GENERAL.contains("После нескольких месяцев слушаний комитет подготовил доклад. Во вторник его опубликовали."));
        assert!(!FEW_SHOT_NONFICTION_GENERAL.contains("наконец опубликовали"));
        assert!(FEW_SHOT_FICTION_IRONY_YA.contains("— Ну блестяще, — сказала Майя. — На этот раз просто выше всяких похвал."));
        assert!(!FEW_SHOT_FICTION_IRONY_YA.contains("протянула"));
        // The strong "Знаю" drama example is preserved.
        assert!(FEW_SHOT_DRAMA_DIALOGUE.contains("— Знаю."));
    }

    #[test]
    fn t_b13_fiction_prompt_has_no_private_tank_band_glosses() {
        assert!(!INSTRUCT_FICTION_FULL.contains("band` = диапазон частот"));
        assert!(!INSTRUCT_FICTION_FULL.contains("tank` = жилая капсула"));
        assert!(INSTRUCT_FICTION_FULL.contains("Check ambiguous terms"));
        assert!(INSTRUCT_FICTION_FULL.contains("проверяй область отрицания") || INSTRUCT_FICTION_FULL.contains("check the scope of negation"));
        assert!(COMMON_RULES_FULL.contains("JSON text field"));
    }
}
