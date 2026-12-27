//! W2-01 / STYLE-05: dynamic per-chapter cards rendered into the **user**
//! message (never the cached system prefix): `[ACTIVE POV]` plus the
//! universal `VOICE` line + one-line anti-repeat checklist.

use bookforge_core::style::{
    PovRule, StyleSheet, WordplayAllusion, active_pov_for_chapter, effective_allowed_register_tone,
    effective_forbidden_register_words, effective_rhythm_target, effective_wordplay_and_allusions,
};

/// One-line `[ACTIVE POV: ...]` card for the current chapter plus the gender
/// anchor for `f` / `m` / `they`. `None` when `pov_map` has no rule matching
/// the chapter label.
pub fn active_pov_card(sheet: &StyleSheet, section_title: &str) -> Option<String> {
    let rule = active_pov_for_chapter(sheet, section_title)?;
    // A rhythm-only chapter rule belongs on VOICE. It supplies no tense or address.
    if rule.rhythm_target.is_some()
        && rule.narrator.is_none()
        && rule.narrator_gender.is_none()
        && rule.pair_gender.is_none()
        && rule.tense.is_none()
        && rule.address_to_reader.is_none()
    {
        return None;
    }
    let narrator = clean_card_field(rule.narrator.as_deref()).unwrap_or_else(|| "-".to_string());
    let gender_raw = clean_card_field(rule.narrator_gender.as_deref())
        .or_else(|| clean_card_field(sheet.narrator_gender.as_deref()))
        .unwrap_or_else(|| "none".to_string());
    let gender = normalize_pov_gender(&gender_raw);
    let tense = clean_card_field(rule.tense.as_deref()).unwrap_or_else(|| "past".to_string());
    let reader =
        clean_card_field(rule.address_to_reader.as_deref()).unwrap_or_else(|| "вы".to_string());
    let chapter = clean_card_field(Some(section_title)).unwrap_or_default();
    let mut card = format!(
        "[ACTIVE POV: chapter=\"{chapter}\", narrator=\"{narrator}\", gender=\"{gender}\", tense=\"{tense}\", reader=\"{reader}\"]"
    );
    if let Some(pair) = clean_card_field(rule.pair_gender.as_deref()) {
        card.push_str(&format!("\nPAIR GENDER: {pair}"));
    }
    match gender {
        "f" => card.push_str(
            "\nУ рассказчицы ж. род: «помню, как проснулась», «сказала я», «— Готова.». У других говорящих свой род.",
        ),
        "m" => card.push_str(
            "\nУ рассказчика м. род: «помню, как проснулся», «сказал я», «— Готов.». У других говорящих свой род.",
        ),
        "they" => card.push_str(
            "\nДля рассказчика they/them избегай «я попадали / я обеспокоены», используй «удалось», «меня волнует». У реплик свой говорящий.",
        ),
        _ => {}
    }
    Some(card)
}

/// Universal `VOICE:` line rendered strictly from the active `pov_map` rule of
/// this book (with sheet-level fallback), plus the one-line anti-repeat
/// checklist. No book-specific names are hardcoded in Rust.
pub fn voice_card(sheet: &StyleSheet, section_title: Option<&str>) -> Option<String> {
    render_voice(sheet, section_title, false)
}

pub(crate) fn render_voice(
    sheet: &StyleSheet,
    section_title: Option<&str>,
    static_prefix: bool,
) -> Option<String> {
    let label = section_title.unwrap_or("");
    let rule = active_pov_for_chapter(sheet, label);
    let mut parts: Vec<String> = Vec::new();
    if let Some(rule) = rule
        && let Some(narrator) = clean_card_field(rule.narrator.as_deref())
    {
        parts.push(format!("POV={narrator}"));
    }
    if let Some(tone) = clean_card_field(effective_allowed_register_tone(sheet, label)) {
        parts.push(format!("ТОН={tone}"));
    }
    if let Some(register) = clean_card_field(sheet.voice.narrator_register.as_deref())
        .or_else(|| clean_card_field(sheet.register.narration.as_deref()))
    {
        parts.push(format!("РЕГИСТР={register}"));
    }
    if let Some(rhythm) = clean_card_field(effective_rhythm_target(sheet, label)) {
        parts.push(format!("РИТМ={rhythm}"));
    }
    let mut forbidden: Vec<String> = Vec::new();
    for word in effective_forbidden_register_words(sheet, label)
        .iter()
        .chain(sheet.banned_calques.iter())
    {
        let trimmed = word.trim();
        if !trimmed.is_empty() && !forbidden.iter().any(|existing| existing == trimmed) {
            forbidden.push(trimmed.to_string());
        }
    }
    if !forbidden.is_empty() {
        parts.push(format!("ЗАПРЕЩЕНО={}", forbidden.join(", ")));
    }
    if let Some(echo) = echo_guard_line(sheet, label) {
        parts.push(echo);
    }
    let wordplay = wordplay_cards(
        effective_wordplay_and_allusions(sheet, label),
        static_prefix,
    );
    if !wordplay.is_empty() {
        parts.push(format!("КАЛАМБУРЫ={wordplay}"));
    }
    if parts.is_empty() {
        return None;
    }
    parts.push("АНТИ-ПОВТОР: без однокоренных стыков и лишних свой/его/её/их".to_string());
    Some(format!("[VOICE: {}]", parts.join("; ")))
}

/// Both cards for one section label (empty when neither applies).
pub fn chapter_style_cards(sheet: &StyleSheet, section_title: &str) -> Vec<String> {
    let mut cards = Vec::new();
    if let Some(card) = active_pov_card(sheet, section_title) {
        cards.push(card);
    }
    if let Some(voice) = voice_card(sheet, Some(section_title))
        && !cards.iter().any(|existing| existing == &voice)
    {
        cards.push(voice);
    }
    cards
}

fn echo_guard_line(sheet: &StyleSheet, label: &str) -> Option<String> {
    let rule: Option<&PovRule> = active_pov_for_chapter(sheet, label);
    let strict = rule
        .and_then(|pov| pov.strict_echo_guard)
        .or(sheet.strict_echo_guard)
        .unwrap_or(false);
    if !strict {
        return None;
    }
    let exceptions = match rule {
        Some(pov) if !pov.echo_exceptions.is_empty() => &pov.echo_exceptions,
        _ => &sheet.echo_exceptions,
    };
    let visible = bookforge_core::style::prompt_refrains(exceptions);
    if visible.is_empty() {
        Some("СТРОГИЙ АНТИ-ПОВТОР: вкл".to_string())
    } else {
        Some(format!(
            "СТРОГИЙ АНТИ-ПОВТОР: вкл; рефрены сохраняй: {}",
            visible
        ))
    }
}

fn wordplay_cards(cards: &[WordplayAllusion], static_prefix: bool) -> String {
    let rendered: Vec<String> = cards
        .iter()
        .filter(|card| !card.source.trim().is_empty())
        .filter(|card| !static_prefix || card.kind.as_deref() != Some("перекличка"))
        .map(|card| {
            let source = card.source.trim();
            let kind = card
                .kind
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|k| format!(" ({k})"))
                .unwrap_or_default();
            let guidance = card
                .ru_guidance
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|g| format!(" → {g}"))
                .unwrap_or_default();
            format!("[{source}{kind}]{guidance}")
        })
        .collect();
    rendered.join("; ")
}

fn normalize_pov_gender(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "f" | "she" | "female" | "ж" | "женский" => "f",
        "m" | "he" | "male" | "м" | "мужской" => "m",
        "they" | "nonbinary" | "nb" | "plural" => "they",
        "n" | "neuter" | "it" => "n",
        _ => "none",
    }
}

fn clean_card_field(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null"))
        .map(|s| s.replace(['"', '\n', '\r'], " "))
}
