//! Connects `bookforge_ru_qa::prompts_ru` (our preserved Russian literary &
//! nonfiction instructions, positive living-Russian contract, 8 nonfiction +
//! 4 fiction few-shots, and gender-form rules) into BookForge's live prompt
//! rendering path — strictly when translating into Russian (`target = ru`).

pub use bookforge_core::style::BookGenre;
use bookforge_ru_qa::{
    COMMON_RULES_FULL, CRITIC_PROMPT_TEMPLATE, EDITOR_PROMPT_TEMPLATE, INSTRUCT_FICTION_FULL,
    INSTRUCT_NONFICTION_FULL, NEGATIVE_RULES_BLOCK, PROOFREADER_PROMPT_TEMPLATE,
    few_shot_for_genre,
};

pub fn is_russian_target(target_language: &str) -> bool {
    bookforge_core::language::is_russian_language(target_language)
}

/// Read the explicit `Genre: <label>` line emitted by `render_style_block`.
pub fn genre_from_style_block(style_hint: &str) -> Option<BookGenre> {
    style_hint.lines().find_map(|line| {
        let rest = line.strip_prefix("Genre:")?.trim().trim_end_matches('.');
        BookGenre::parse(rest)
    })
}

/// Default draft-sampling temperature for a Russian target profile; `None`
/// means the caller keeps its existing generic default.
pub fn default_temperature_for_target(
    target_language: &str,
    genre: Option<BookGenre>,
) -> Option<f32> {
    if !is_russian_target(target_language) {
        return None;
    }
    Some(genre.unwrap_or(BookGenre::Fiction).ru_temperature())
}

/// Static Russian editorial addendum appended to the system prompt (stable
/// across all segments/batches of a book so provider prefix caching stays hot).
pub fn russian_system_addendum(style_hint: &str) -> String {
    russian_system_addendum_for_genre(style_hint, None)
}

/// Same addendum with an explicit genre from the Book Bible / `--genre`.
pub fn russian_system_addendum_for_genre(style_hint: &str, genre: Option<BookGenre>) -> String {
    let genre = genre
        .or_else(|| genre_from_style_block(style_hint))
        .or_else(|| BookGenre::from_hint(style_hint))
        .unwrap_or(BookGenre::Fiction);
    let genre_block = if genre.is_nonfiction() {
        INSTRUCT_NONFICTION_FULL
    } else {
        INSTRUCT_FICTION_FULL
    };
    let few_shot = few_shot_for_genre(genre);
    format!(
        "\n\n[RU LITERARY & EDITORIAL CONTRACT]\n\
{COMMON_RULES_FULL}\n\n\
{genre_block}\n\n\
{NEGATIVE_RULES_BLOCK}\n\n\
GENDER, NAMES & TYPOGRAPHY (STRICT):\n\
- Согласуй род каждого героя во всех глаголах прошедшего времени, причастиях, прилагательных и местоимениях. Формат подсказки: «Имя — она (сказала)», «Имя — он (сказал)», «Имя — оно (сказало)», «Имя — они (сказали)»; не пиши английское «: feminine».\n\
- Имена, топонимы и названия периодики: практическая транскрипция и склонение по Д. И. Ермоловичу (Dr. Smith → доктор Смит, New Haven → Нью-Хейвен); список do_not_translate из Book Bible соблюдай буквально.\n\
- Типографика: кавычки «…» (вложенные „…“ — ТОЛЬКО внутри «…», никогда снаружи!), многоточие …, длинное тире с пробелами « — » (реплика начинается с «— », одна реплика = один абзац, перед словами автора обязательно закрывающее «— »).\n\
- Сохраняй точные имена, количество и вложенность инлайн-маркеров; порядок маркеров переноси свободно по грамматике русского языка.\n\
- Не смешивай алфавиты внутри слова (никаких «dошло», «оubliette», «живом-ness») и не оставляй непереведённые английские слова вроде «immortality» (кроме do_not_translate, единиц и кодов вроде 413b/pH).\n\
- Проверка на типовые срывы (Плохо → Хорошо):\n\
  • «Я кивнула… и сказала: — Готов.» → «— Готова.» (держи род в инверсии и коротких репликах!)\n\
  • «Я обеспокоены. Я запрограммировали дрон.» → «Меня это беспокоит. Мне удалось запрограммировать дрон.»\n\
  • «Взгляд Умбара… по её вине» → «Взгляд Умбар… по её вине» (женскую фамилию на согласную не склоняй!)\n\
  • «did not X and indirectly led» → сохраняй отрицание и направление действия («drawing a breath» = вдохнуть, не выдохнуть).\n\n\
{SYNTAX_TRANSFORMS_BLOCK}\n\n{few_shot}"
    )
}

/// STYLE-05: universal syntax transforms for literary EN→RU translation plus
/// a one-beat silent self-check. Static across the whole book so prefix
/// prompt caching stays hot.
pub const SYNTAX_TRANSFORMS_BLOCK: &str = "\
SYNTAX TRANSFORMS (перестраивай русскую фразу, а не копируй английскую):
- Отглагольное существительное → живой глагол: «осуществление контроля» → «контролировали»; «избегание ошибок» → «не ошибались».
- Громоздкий причастный хвост → два коротких предложения: «корабль, стоявший у причала, который построили ещё до войны» → «Корабль стоял у причала. Его построили ещё до войны».
- Рема (новое и важное) — в конец фразы: переноси ударное слово или оборот в конец предложения, сохраняя все факты и связи.
- Английская идиома → живой русский образ той же тональности: «cut corners» → «срезать углы» / «схалтурить». Для «did not X and Y» проверяй область отрицания: Y может быть утвердительным («не сделал X и сделал Y»), а не всегда «и даже не Y».
САМОПРОВЕРКА ПЕРЕД ОТВЕТОМ (1 такт, без вывода мыслей): сначала пойми сцену и смысл, потом скажи по-русски. Если получилось два и более родительных подряд или канцеляризмы «избегание», «осуществление», «достигшие этой точки» — перестрой фразу, не меняя факты.";

/// Russian editorial stage role (critic/editor/proofreader) wired into the
/// double-check prompts (`LIT-09`/`F10`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuEditorialStage {
    Critic,
    Editor,
    Proofreader,
}

pub fn russian_stage_prompt(stage: RuEditorialStage) -> &'static str {
    match stage {
        RuEditorialStage::Critic => CRITIC_PROMPT_TEMPLATE,
        RuEditorialStage::Editor => EDITOR_PROMPT_TEMPLATE,
        RuEditorialStage::Proofreader => PROOFREADER_PROMPT_TEMPLATE,
    }
}

pub fn inject_ru_stage_prompt(system: &mut String, target_language: &str, stage: RuEditorialStage) {
    if !is_russian_target(target_language) {
        return;
    }
    let marker = format!("[RU STAGE: {stage:?}]");
    if system.contains(&marker) {
        return;
    }
    system.push_str("\n\n");
    system.push_str(&marker);
    system.push('\n');
    system.push_str(russian_stage_prompt(stage));
}

pub fn inject_ru_system_addendum(system: &mut String, target_language: &str, style_hint: &str) {
    inject_ru_system_addendum_for_genre(system, target_language, style_hint, None);
}

pub fn inject_ru_system_addendum_for_genre(
    system: &mut String,
    target_language: &str,
    style_hint: &str,
    genre: Option<BookGenre>,
) {
    if !is_russian_target(target_language) {
        return;
    }
    if system.contains("[RU LITERARY & EDITORIAL CONTRACT]") {
        return;
    }
    system.push_str(&russian_system_addendum_for_genre(style_hint, genre));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn injects_only_for_russian_targets_and_is_idempotent() {
        let mut fr = "Base system".to_string();
        inject_ru_system_addendum(&mut fr, "fr", "");
        assert_eq!(fr, "Base system");

        let mut ru = "Base system".to_string();
        inject_ru_system_addendum(&mut ru, "ru", "Genre: science.");
        assert!(ru.contains("ЖИВОЙ РУССКИЙ ЯЗЫК"));
        assert!(ru.contains("GENRE: NONFICTION"));
        assert!(ru.contains("Опыт дал статистически значимый результат"));
        assert!(ru.contains("Имя — она (сказала)"));
        assert!(!ru.contains("Вашти"));
        assert!(!ru.contains("Артон"));
        let once = ru.clone();
        inject_ru_system_addendum(&mut ru, "Russian", "Genre: science.");
        assert_eq!(ru, once);
    }

    #[test]
    fn genre_table_classifies_fiction_and_nonfiction() {
        let cases = [
            ("hard sci-fi", false),
            ("corporate thriller", false),
            ("history", true),
            ("health", true),
            ("psych", true),
            ("econ", true),
        ];
        for (label, nonfiction) in cases {
            let genre = BookGenre::parse(label).unwrap_or_else(|| panic!("{label}"));
            assert_eq!(genre.is_nonfiction(), nonfiction, "{label}");
            let addendum = russian_system_addendum_for_genre("", Some(genre));
            if nonfiction {
                assert!(addendum.contains("GENRE: NONFICTION"), "{label}");
            } else {
                assert!(addendum.contains("GENRE: FICTION"), "{label}");
            }
        }
    }

    #[test]
    fn explicit_genre_selects_instruction_not_style_text() {
        let addendum =
            russian_system_addendum_for_genre("Genre: fiction.", Some(BookGenre::Nonfiction));
        assert!(addendum.contains("GENRE: NONFICTION"));
        assert!(!addendum.contains("GENRE: FICTION"));
    }

    #[test]
    fn russian_addendum_has_transcription_and_marker_rules() {
        let text = russian_system_addendum_for_genre("", Some(BookGenre::Fiction));
        assert!(text.contains("Ермоловичу"));
        assert!(text.contains("do_not_translate"));
        assert!(text.contains("порядок маркеров переноси свободно"));
        assert!(!text.contains("Preserve exact inline markers"));
        assert!(!text.contains("exactly in place"));
        assert!(!text.contains("article concord"));
    }

    #[test]
    fn style_05_syntax_transforms_and_self_check_are_static_addendum() {
        let addendum = russian_system_addendum_for_genre("", Some(BookGenre::Fiction));
        assert!(addendum.contains("SYNTAX TRANSFORMS"));
        assert!(addendum.contains("Отглагольное существительное → живой глагол"));
        assert!(addendum.contains("Рема (новое и важное) — в конец фразы"));
        assert!(addendum.contains("Английская идиома → живой русский образ"));
        assert!(addendum.contains("САМОПРОВЕРКА ПЕРЕД ОТВЕТОМ"));
        assert!(addendum.contains("избегание"));
    }

    #[test]
    fn t_b13_prompts_drop_private_glosses_and_condition_negation_scope() {
        let addendum = russian_system_addendum_for_genre("", Some(BookGenre::Fiction));
        assert!(!addendum.contains("band` = диапазон частот"));
        assert!(!addendum.contains("tank` = жилая капсула"));
        assert!(!addendum.contains("«did not X and Y» → «не X и даже не Y»"));
        assert!(addendum.contains("проверяй область отрицания"));
        assert!(addendum.contains("JSON text field"));
        assert!(addendum.contains("JSON"));
    }

    #[test]
    fn fiction_and_nonfiction_and_fiction_few_shots_are_selected() {
        assert!(
            russian_system_addendum_for_genre("", Some(BookGenre::SciFi))
                .contains("В 17:39 по палубе ударила тревога")
        );
        assert!(
            russian_system_addendum_for_genre("", Some(BookGenre::Drama)).contains("— Я ждала")
        );
        assert!(russian_system_addendum_for_genre("", Some(BookGenre::Ya)).contains("придурок"));
        assert!(
            russian_system_addendum_for_genre("", Some(BookGenre::Business))
                .contains("отчиталась о росте выручки")
        );
    }

    #[test]
    fn ru_profile_temperatures_by_genre() {
        assert_eq!(
            default_temperature_for_target("ru", Some(BookGenre::Fiction)),
            Some(0.50)
        );
        assert_eq!(
            default_temperature_for_target("ru", Some(BookGenre::BioMemoir)),
            Some(0.40)
        );
        assert_eq!(
            default_temperature_for_target("ru", Some(BookGenre::Nonfiction)),
            Some(0.30)
        );
        assert_eq!(
            default_temperature_for_target("fr", Some(BookGenre::Fiction)),
            None
        );
    }
}
