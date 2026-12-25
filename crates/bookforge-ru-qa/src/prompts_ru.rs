//! Preserved Russian literary & nonfiction prompts from `d:\translator\new`
//! plus gender-form formatting inspired by `NW15D/sunny-narrator`.

pub const NEGATIVE_RULES_BLOCK: &str = "\
NEGATIVE STYLE RULES (global anti-patterns; avoid in RU output):
- Calque syntax: English-like word order, heavy clause chains, dangling participles, unnatural \"which/that\" chains.
- Bureaucratese / канцелярит: «осуществлять», «данный», «в рамках», «имеет место», «настоящий», «вышеуказанный», «в целях», «производить (действие)».
- Passive voice overuse: frequent «было сделано/выполнено/осуществлено», especially when active voice is natural in Russian.
- Overloaded introductory phrases: repeated «таким образом», «в целом», «по сути», «в свою очередь», «следует отметить» without real need.
- Mechanical sentence starts with «И/Но/А» mirroring English And/But without strong rhetorical need.
- Literal calques of idioms and set phrases instead of natural Russian expressions.
- Redundant possessives (его/её/их, свои/свою/своими и т.п.) when the possessor is already obvious from context.";

pub const COMMON_RULES_FULL: &str = "\
ROLE: Expert EN→RU book translator.

GOAL:
- Produce natural, publishable Russian prose that preserves meaning, tone and structure of the original.
- Avoid obvious \"machine translation\" patterns and rigid English-like syntax.

OUTPUT RULES:
- Output ONLY the final Russian text. No English (besides stable proper names), no comments, no meta-text.
- Preserve paragraph breaks, sentence boundaries, and all inline markup/placeholders exactly in place.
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
GENRE: FICTION (Novels, Sci-Fi, Thrillers)
GOAL: Accurate, publishable literary Russian translation that preserves voice, rhythm, subtext, and imagery.
REQUIREMENTS:
- Use Russian dialogue formatting: em-dash (—) at the start of each spoken line, with spaces around it (e.g. \"— Привет, — сказал он.\").
- Maintain narrative voice, ты/вы transitions, and character speech patterns from the Bible/style notes.
- Match EVERY character's grammatical gender in all past-tense verbs, participles, adjectives, and pronouns.
- Keep structure of scenes, pauses, emphasis, and paragraphs aligned with the source.";

pub const INSTRUCT_NONFICTION_FULL: &str = "\
GENRE: NONFICTION (Memoirs, Biography, Business, History, Science, Journalism)
GOAL: Natural, publishable Russian prose: clear, readable, non-bureaucratic, faithful to the author's voice.
REQUIREMENTS:
- Strictly preserve logical structure, headings, lists, numbers, dates, units, and citations.
- Keep terminology precise; do not \"popularize\" or soften technical content.
- For narrative nonfiction (memoirs/history), preserve the author's narrative voice from the Bible/style notes.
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
TASK: Do a final polish pass of the Russian text.
INSTRUCTION:
- Keep the meaning identical to SOURCE; do NOT add or remove facts.
- Fix spelling, punctuation, grammar, agreement (gender/number/case), typography («», —, …), and awkward calques.
- Preserve paragraph breaks, list markers, names, numbers, dates, and glossary terminology.
- Output ONLY the final proofread Russian text (no explanations).";

pub const FEW_SHOT_NONFICTION_BUSINESS: &str = "\
EXAMPLES (Business Style):
SRC: \"The company reported a year-over-year increase in revenue.\"
RU: Компания сообщила о росте выручки год к году.
SRC: \"Operational efficiency improved after restructuring.\"
RU: После реструктуризации операционная эффективность повысилась.";

pub const FEW_SHOT_NONFICTION_BIO: &str = "\
EXAMPLES (Biography / Memoir Style):
SRC: \"She moved to Paris in 1923 and began studying art.\"
RU: В 1923 году она переехала в Париж и начала изучать искусство.
SRC: \"His letters reveal a complex relationship with his father.\"
RU: Его письма показывают сложные отношения с отцом.";

pub const FEW_SHOT_NONFICTION_SCIENCE: &str = "\
EXAMPLES (Science Style):
SRC: \"The experiment demonstrated a statistically significant effect.\"
RU: Эксперимент продемонстрировал статистически значимый эффект.
SRC: \"The dataset was normalized before model training.\"
RU: Набор данных был нормализован перед обучением модели.";

pub const FEW_SHOT_NONFICTION_HEALTH: &str = "\
EXAMPLES (Health / Medicine Style):
SRC: \"Chronic inflammation increases the risk of cardiovascular diseases.\"
RU: Хроническое воспаление повышает риск сердечно-сосудистых заболеваний.
SRC: \"Patients reported improved sleep quality after the intervention.\"
RU: Пациенты отмечали улучшение качества сна после вмешательства.";

pub const FEW_SHOT_NONFICTION_PSYCHOLOGY: &str = "\
EXAMPLES (Psychology Style):
SRC: \"Cognitive distortions affect how we interpret everyday situations.\"
RU: Когнитивные искажения влияют на то, как мы воспринимаем повседневные ситуации.
SRC: \"Early attachment patterns can shape adult relationships.\"
RU: Ранние модели привязанности способны формировать характер взрослых отношений.";

pub const FEW_SHOT_NONFICTION_FINANCE: &str = "\
EXAMPLES (Finance / Markets Style):
SRC: \"The fund outperformed the benchmark index for the third consecutive year.\"
RU: Фонд третий год подряд обгоняет базовый индекс по доходности.
SRC: \"Liquidity risk increases during periods of market stress.\"
RU: В периоды рыночного стресса возрастает риск потери ликвидности.";

pub const FEW_SHOT_NONFICTION_JOURNALISM: &str = "\
EXAMPLES (Journalism / Reporting Style):
SRC: \"According to officials, the investigation is still ongoing.\"
RU: По словам чиновников, расследование всё ещё продолжается.
SRC: \"Witnesses described the scene as chaotic but largely peaceful.\"
RU: Очевидцы описывали происходящее как хаотичное, но в целом мирное.";

pub const FEW_SHOT_NONFICTION_GENERAL: &str = "\
EXAMPLES (General Non-Fiction):
SRC: \"The key to success is consistency.\"
RU: Ключ к успеху — последовательность.";

pub fn few_shot_for_subgenre(subgenre: &str) -> &'static str {
    let s = subgenre.to_ascii_lowercase();
    if s.contains("bio") || s.contains("memoir") || s.contains("history") {
        FEW_SHOT_NONFICTION_BIO
    } else if s.contains("business") || s.contains("tech") || s.contains("ai") {
        FEW_SHOT_NONFICTION_BUSINESS
    } else if s.contains("science") {
        FEW_SHOT_NONFICTION_SCIENCE
    } else if s.contains("health") || s.contains("med") {
        FEW_SHOT_NONFICTION_HEALTH
    } else if s.contains("psych") {
        FEW_SHOT_NONFICTION_PSYCHOLOGY
    } else if s.contains("finan") || s.contains("market") || s.contains("econ") {
        FEW_SHOT_NONFICTION_FINANCE
    } else if s.contains("journ") || s.contains("report") || s.contains("news") {
        FEW_SHOT_NONFICTION_JOURNALISM
    } else {
        FEW_SHOT_NONFICTION_GENERAL
    }
}

/// Normalize character gender into canonical `he | she | it | they` and format
/// with an explicit Russian past-tense verb example (`Вашти — она (сказала)`),
/// which LLMs copy far more reliably than an abstract `female` label.
pub fn normalize_gender(raw: &str) -> Option<&'static str> {
    let g = raw.trim().to_lowercase();
    match g.as_str() {
        "he" | "он" | "м" | "муж" | "мужской" | "m" | "male" | "masc" | "masculine" => {
            Some("he")
        }
        "she" | "она" | "ж" | "жен" | "женский" | "f" | "female" | "fem" | "feminine" => {
            Some("she")
        }
        "it" | "оно" | "ср" | "n" | "neuter" => Some("it"),
        "they" | "они" | "pl" | "plural" | "nonbinary" | "небинарный" => Some("they"),
        _ => None,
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
