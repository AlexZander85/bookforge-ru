use bookforge_ru_qa::{
    MorphEngine, Severity, audit_pair, check_first_person_gender_slips, check_style,
    find_chat_artifacts, find_prompt_leaks, missing_numbers, postprocess_russian_text,
};
use std::collections::HashSet;

fn morph() -> MorphEngine {
    MorphEngine::bundled().expect("bundled NLP")
}

fn has_error(report: &bookforge_ru_qa::RuQaReport) -> bool {
    report
        .findings
        .iter()
        .any(|f| f.severity == Severity::Error)
}

#[test]
fn ten_fragment_deterministic_benchmark() {
    let m = morph();
    let protected = HashSet::new();

    // 1. Irony and ты/вы: no chat artifact, no false errors on good Russian.
    let good1 = "— О, гениальный план, капитан. Вот уж действительно прыгнул выше головы.";
    assert!(find_chat_artifacts(good1).is_empty());
    let r1 = audit_pair(
        "Oh, brilliant plan, Captain. Truly, you've outdone yourself this time.",
        good1,
        &[],
        &protected,
        &m,
    );
    assert!(!has_error(&r1), "{:?}", r1.findings);

    // 2. Long EN period split 1→2: no false error/number loss.
    let good2 = "Мира шла по коридору, всё ещё пропахшему гарью озона и остывшим кофе. У двери она замерла — но поздно: замок вскрыли изнутри. Отрезанный путь, и никакого выхода.";
    assert!(
        missing_numbers(
            "Walking through the corridor still smelling of burnt ozone and stale coffee, Mira paused.",
            good2
        )
        .is_empty()
    );
    let r2 = audit_pair(
        "Walking through the corridor still smelling of burnt ozone and stale coffee, Mira paused, realizing too late that the lock had been forced from the inside, leaving her no obvious way back.",
        good2,
        &[],
        &protected,
        &m,
    );
    assert!(!has_error(&r2), "{:?}", r2.findings);

    // 3. Wordplay compensation: good RU is accepted.
    let good3 = "Компания обещала начать «с чистого листа», но после всех утечек это больше напоминало попытку просто замыть следы.";
    assert!(find_chat_artifacts(good3).is_empty());
    let r3 = audit_pair(
        "The company promised a \"clean slate,\" though given the leaks, it felt more like a wet mop.",
        good3,
        &[],
        &protected,
        &m,
    );
    assert!(!has_error(&r3), "{:?}", r3.findings);

    // 4. First-person gender: good `ждала` ok; broken `подошёл` caught for f.
    let good4 =
        "Я ждала у люка, дважды проверила герметичность скафандра и только потом вышла наружу.";
    assert!(check_first_person_gender_slips(good4, "f").is_empty());
    assert!(!check_first_person_gender_slips("Я подошёл к люку.", "f").is_empty());

    // 5. Science: good passive-free RU ok; double passive caught.
    let good5 = "Перед обучением модели данные нормализовали — это заметно снизило разброс на краевых случаях.";
    let good5_style = check_style(
        "The dataset was normalized before the model was trained, which significantly reduced variance across edge cases.",
        good5,
    );
    assert!(
        !good5_style
            .iter()
            .any(|f| f.code == "CALQUE-PASSIVE-PARTICIPLE"),
        "{good5_style:?}"
    );
    let broken5 = "Набор данных был нормализован перед тем, как модель была обучена.";
    let broken5_style = check_style(
        "The dataset was normalized before the model was trained.",
        broken5,
    );
    assert_eq!(
        broken5_style
            .iter()
            .filter(|f| f.code == "CALQUE-PASSIVE-PARTICIPLE")
            .count(),
        2,
        "{broken5_style:?}"
    );

    // 6. Living metaphor + attribution: no false error.
    let good6 =
        "— Всё в порядке, — выдохнула она, но улыбка вышла — словно трещина в сухой штукатурке.";
    assert!(find_chat_artifacts(good6).is_empty());

    // 7. Time: 17:39 log and colloquial dialogue ok; `5:39 утра` caught.
    assert!(
        missing_numbers(
            "LOG: 5:39 P.M. Airlock sealed.",
            "ЖУРНАЛ: 17:39. Шлюз загерметизирован."
        )
        .is_empty()
    );
    assert!(
        missing_numbers(
            "Around 5:39 P.M., I think.",
            "Около половины шестого вечера, кажется."
        )
        .is_empty()
    );
    assert_eq!(
        missing_numbers("LOG: 5:39 P.M. Airlock sealed.", "ЖУРНАЛ: 5:39 утра. Шлюз."),
        vec!["17:39"]
    );

    // 8. Nested quotes and <m1> marker preserved, paired marker not a leak.
    let good8 = "— И он и правда назвал это <m1>сменой парадигмы</m1>, не моргнув глазом процитировав „единственную важную метрику“.";
    let processed8 = postprocess_russian_text(good8);
    assert!(processed8.contains("<m1>сменой парадигмы</m1>"));
    assert!(processed8.contains("„единственную важную метрику“"));
    assert!(
        find_prompt_leaks(&processed8).is_empty(),
        "{:?}",
        find_prompt_leaks(&processed8)
    );
    assert!(!find_prompt_leaks("Текст с <m1>утечкой").is_empty());

    // 9. Intentional anaphora is not punished as a stamp/repeat.
    let good9 = "Ему хотелось тихой жизни. Тихих стен. Тихой смерти.";
    let style9 = check_style(
        "He wanted a quiet life. He wanted quiet walls. He wanted a quiet death.",
        good9,
    );
    assert!(
        !style9
            .iter()
            .any(|f| f.code == "COGNATE-REPEAT" || f.code.starts_with("STAMP")),
        "{style9:?}"
    );

    // 10. Nonbinary + `Конечно!` + contrastive possessive preserved.
    let good10 = "Алекс покачали головой. — Конечно! — рассмеялись они. — Я ненавидели свою работу, а не твою.";
    assert!(find_chat_artifacts(good10).is_empty());
    let processed10 = postprocess_russian_text(good10);
    assert!(
        processed10.contains("свою работу, а не твою"),
        "{processed10}"
    );
}

#[test]
#[ignore = "NOT RUN (no live key): live LLM benchmark requires paid API keys"]
fn live_llm_benchmark_requires_paid_key() {}
