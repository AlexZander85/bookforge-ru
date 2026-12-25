# EXTERNAL_AUDIT_PROMPT — Промт для независимого Senior-ревьювера `bookforge-ru`

Скопируйте блок ниже целиком и передайте внешнему аудитору (другой модели / Senior Rust & NLP ревьюверу) вместе с доступом к репозиторию `AlexZander85/bookforge-ru` (ветка `feat/bookforge-ru-qa`) и файлу `ARCHITECTURE_RU.md`.

---

```markdown
Ты — независимый Principal Rust Architect + Computational Linguist (EN↔RU) + LLM Pipeline Cost/Caching Auditor + Security Reviewer.

Твоя задача — провести жёсткий, безжалостный аудит репозитория `AlexZander85/bookforge-ru` (ветка `feat/bookforge-ru-qa`).
Этот проект — форк `JunjoSick/bookforge` v3.0.0, в который мы портировали наработки из старого Python-пайплайна (`prompts_ru`, `ULTIMATE_GLOSSARY.csv`, `patch_judge`, `KeyManagerV106`, RU QA), чистые Rust-библиотеки `SergeyShk` (`anyseg`, `rumorph`, `enmorph`, `rusyntax`, `ensyntax`), `hayro 0.10` (PDF), `ocrs 0.14` + `rten 0.28` (OCR), `gemini-decision-2`, локальные настройки `serve/settings.rs` и встроенные модели/глоссарий.

**Главная гипотеза аудита:** мы могли случайно собрать «франкенштейна» — внешне один чистый компиляющийся бинарь (`cargo fmt --check` = 0, `clippy` = 0 warnings), но внутри могут быть дублирование модулей, противоречия логики, устаревшие/конфликтующие промпты, поломка prompt caching (переплата за API в 2–10×), тонкие ошибки EN↔RU лингвистики и утечки памяти/ключей.

Перед началом прочитай `ARCHITECTURE_RU.md` и `docs/RU_MIGRATION_LEDGER.md`.
**Принцип аудита:** только доказательства (`file:line` + точная цитата/сценарий/числовой пример). Никаких абстрактных советов «можно было бы улучшить». Никакой лести — ищи настоящие баги.

---

## Обязательные зоны аудита (проверь ВСЕ 8)

### 1. «Франкенштейн», дублирование и противоречия модулей
Проверь, не делают ли разные слои одно и то же по-разному или вопреки друг другу:
- `crates/bookforge-llm/src/ru_prompts.rs` + `crates/bookforge-ru-qa/src/prompts_ru.rs` vs штатные промпты в `crates/bookforge-llm/src/batch/rendering.rs`, `scheduler.rs`, `qa.rs`, `double_check.rs`.
- Не дублируют ли друг друга:
  - `--qa all` + `--double-check full` + `--auto-correct` + автоматический `ru-qa review-job` в `--ru-full` (`crates/bookforge-cli/src/commands/translate/orchestration.rs`)?
  - `semantic_judge.rs` vs `gemini_decisions.rs` (`gemini-decision-2`) vs штатный LLM-судья BookForge?
  - `bookforge-ru-qa/src/typography.rs` vs постобработка/нормализация внутри `bookforge-core` / `bookforge-epub` (кавычки `«»` vs `""`, тире `— `, неразрывные пробелы, удаление `[СБОЙ:...]`, теги `<em>`/`<strong>`)?
  - `bookforge-ru-qa/src/glossary_master.rs` vs встроенный глоссарий `bookforge-store` / `bookforge-core` (`always_active`, `case_sensitive`, `status`).
- Нет ли мёртвого кода, неиспользуемых функций из портированных модулей или расхождения флагов между генератором и проверяющим?

### 2. Промпты и качество художественного EN→RU перевода
Проверь буквально каждый текст промпта (`ru_prompts.rs`, `prompts_ru.rs`, `patch_judge.rs`, `semantic_judge.rs`, `gemini_decisions.rs`, `batch/rendering.rs`, `scheduler.rs`):
- Нет ли **противоречащих инструкций** (например, в одном блоке «переводи строго дословно / не пропускай слова», в другом «пиши живо, перестраивай синтаксис», или разные правила для кавычек/имён/терминов/чисел/тегов XML `<...>`).
- Нет ли **устаревших** правил или хвостов от старого Python-раннера (ссылки на несуществующие JSON-ключи, старые форматы батчей, `⟦n⟧` vs `<...>` маркеры BookForge).
- **Формат пола персонажей** (`Имя — она (сказала)`): одинаково ли он передаётся в draft, critic, double-check, patch_judge и review-job?
- **Защита тегов/разметки:** не ломают ли промпты или `typography.rs` XML-маркеры `<em>`, `<strong>`, `<sup>`, `<...>` внутри сегмента?
- **Оценка «сухаря»:** не загоняет ли `NEGATIVE_RULES_BLOCK` + `style_drift.rs` перевод в канцелярский или механически-упрощённый стиль (Goodhart)?

### 3. Prompt caching, токены и стоимость API (КРИТИЧНО)
Для Token Harbor / DeepSeek (`$0.15/$0.60` miss, **`$0.003/1M` cache hit** — разница в **50×**!):
- **Порядок блоков в `messages` (system + user)** в `batch/rendering.rs`, `scheduler.rs`, `ru_prompts.rs`:
  - Находится ли 100% статичный префикс (системный промпт, `INSTRUCT_*`, `NEGATIVE_RULES_BLOCK`, `FEW_SHOT_*`, стабильная часть Библии) строго **в начале**?
  - Не попадают ли в начало запроса динамические поля (номер батча, `segment_id`, меняющийся срез глоссария, соседний контекст, таймстемп, случайный порядок `HashMap`!), ломающие prefix cache на каждом запросе?
- **Недетерминированная сериализация:** проверь все места, где `HashMap` / `HashSet` превращается в текст промпта (случайный порядок ключей в Rust = 0% cache hit!).
- **Перерасход в `--ru-full`:** посчитай точное число LLM-вызовов на 1 книгу (100K EN слов) при `--ru-full` и найди, где идут лишние проходы без измеримого прироста качества.
- **`MultiKeyProvider` (`multi_key.rs`) и `GeminiDecisionClient` (`gemini_decisions.rs`):**
  - Корректно ли работает скользящий 60-сек TPM-бакет (`50 000 TPM/key`)?
  - Нет ли двойных ретраев (внутренний retry в `provider.rs` × внешний retry в `MultiKeyProvider` = экспоненциальный шторм 429)?
  - Реально ли останавливается пайплайн на `QUOTA_EXHAUSTED:` без записи `[EN-FALLBACK]` или пустых/обрезанных строк?
  - Не ломает ли `gemini_decisions.rs` схему REST `POST /v1beta/decisions` (`input`, `criteria`, `noul`, подсчёт `usage`) и обработку `429`/`5xx`/таймаутов?

### 4. Лингвистические и математические ошибки EN/RU (`crates/bookforge-ru-qa`)
Проверь формулы, regex'ы, пороги и морфологию **подстановкой конкретных контрпримеров**:
- **`morph_qa.rs`:**
  - `ru_phrase_has_valid_agreement()`: `ORDINAL_PAIR_RE`, `GENITIVE_HEAD_NOUNS`, `ADJ+NOUN` (проверь одушевлённость в `Acc`, `Plur`, краткие формы, причастия, фамилии, приложения, `100 woman → сотня женщина`, `новый дом`, `старую книгу`, `красные яблоки`, `первая помощь`, `20-й век`, `3-я глава`, `500-летний юбилей`, `номер телефона`).
  - `check_glossary_compliance()`: ложные срабатывания при омонимии, склонении, многословных терминах, английских словах внутри русского текста.
  - `sentence_rhythm_ru()`: граничные случаи `n = 0, 1, 2`.
- **`gender.rs` (`rusyntax`) и `bible_index.rs` (`ensyntax`):**
  - Логика `nsubj`/`nsubj:pass`/`conj` + барьеры на кавычках/двоеточии: сломай её примерами с прямой речью, деепричастными оборотами, двумя персонажами одного/разного пола, фамилиями, прозвищами.
  - `prev_single_char` carry-over в `bible_index.rs`: не приписывает ли он чужие местоимения из абзаца про другого героя?
- **`numbers.rs`, `script_guard.rs`, `style_drift.rs`, `typography.rs`:**
  - Проблемы с `ё`/`е`, кавычками `«„“»`, прямой речью `— `, троеточием, `5:39 P.M. ↔ 17:39`, `1,000 ↔ 1 000`, `1990s`, римскими цифрами, `3D`, `CO2`.
  - Не удаляет ли `typography.rs` легитимный текст (например, скобки `[...]`, сноски, стихотворные переносы)?
- **`glossary_master.rs`:**
  - `select_best_term_strict()` vs `select_best_term()`, `EN_FRAGMENT_RE`, `RU_OPTION_JUNK_RE`, риск дублирования регистров (`en.to_lowercase()`) и потери редких терминов при `min_score = 0.85`.
  - **Риск `pack_glossary`:** не пропустил ли он в `master_glossary.tsv.gz` битые пары других шаблонов (несклонённые `ADJ+NOUN` в 3+ словах, `NUM+NOUN`, глагольные кальки, `::lit` с канцеляритом)?
- **`acceptance.rs` (`AC-01…AC-09`) и математика скоринга `gemini_decisions.rs`:**
  - Проверь `has_issue(0.55, 2.2)`, формулы `style_score`, коллапс осей, граничные значения `0.0 / 0.55 / 1.0`, мёртвые производные (`∂f/∂x = 0`) и инверсии ранжирования.

### 5. Pure-Rust PDF (`hayro_backend.rs`), OCR (`ocr_rten.rs`), сжатие (`image_compress.rs`) и `convert.rs`
- **`hayro_backend.rs`:**
  - **`collect_type1_run_styles()` vs `draw_glyph_run()`** — КРИТИЧНЫЙ шов! Что происходит с индексом `stream_run_index`, если:
    - `ShowText` содержит пустую строку или непечатный символ?
    - `TextRenderingMode::FillStroke` вызывает `draw_glyph_run` **дважды** на один `ShowText`?
    - Текст находится внутри вложенного `Form XObject` или аннотации?
    - Страница повёрнута на `90° / 180° / 270°` или имеет ненулевой `CropBox`?
  - Совпадают ли `extracted_images` и `<image>` якоря 1-в-1 в `convert.rs` при смешанных страницах (`Stencil` + `Raster` + `1×1` спайсеры)?
  - Не теряются ли кириллические/нестандартные CMap-символы, лигатуры (`fi`/`fl`), мягкие переносы (`\u{00AD}`), или пробелы между словами в `into_fragments()`?
  - Не ломается ли `y_diff <= size * 0.45` на надстрочных индексах (`superscript`) и сносках?
  - Нет ли чрезмерного расхода памяти при повторном вызове `load_pdf()` (сейчас PDF читается и парсится с нуля отдельно в `pdf_to_xml`, `pdf_to_text`, `extract_images` и для каждой OCR-страницы в `render_page_png_scaled`!).
- **`strip_full_page_scan_figures()` (`convert.rs`):**
  - Может ли она случайно удалить полезную полностраничную схему/карту/диаграмму с подписью, потерянной парсером?
  - Проверяется ли совпадение единиц измерения (`page.width`/`height` vs `image.width`/`height`) для обоих бэкендов (`hayro` и `poppler`)?
- **`ocr_rten.rs` и `pdf_ingest.rs`:**
  - Корректно ли обрабатываются большие PNG, DPI-даунскейл, `is_latin_ocr_language()`, повторные сбои инициализации в `OnceLock`, порядок приоритета `models/` vs `<embedded>`.
- **`image_compress.rs`:**
  - Не пересжимает ли он в JPEG чёрно-белые штриховые чертежи/текстовые таблицы/графики с тонкими линиями (где JPEG даёт артефакты)?
  - Не теряет ли EXIF/цветовой профиль, не портит ли `href` при совпадении имён или расширении `.PNG` в верхнем регистре?

### 6. Веб-интерфейс, локальное хранилище ключей и безопасность (`serve/settings.rs`, `settings_ui.js`, `i18n_ru.js`, `translation.rs`)
- Может ли сырой API-ключ (`TOKENHARBOR_API_KEY`, `GEMINI_API_KEY*`) утечь в:
  - HTTP-ответ (`/api/settings`, `/api/jobs`, `/api/providers`, логи ошибок)?
  - `argv` дочернего процесса, `events.jsonl`, `snapshot.json`, `localStorage`, DOM?
- `settings.rs`: права файла `ru_settings.json` (Windows/Linux), гонки при параллельных `POST /api/settings`, частичное обновление (`clear_*` vs пустое поле), `parse_gemini_keys_input`, `is_cross_site_browser_request`, валидация URL в `gemini_proxy` (SSRF?).
- `apply_saved_env_to_child()`: не перезаписывает ли сохранённый `TOKENHARBOR_API_KEY` явный ключ пользователя; передаётся ли `--gemini-key-pool` в `review-job` и `resume` тоже (а не только в `translate`)?
- `settings_ui.js` и `i18n_ru.js`: XSS (проверь все вставки в DOM), конфликты `MutationObserver` (зацикливание/высокий CPU на больших таблицах Review Studio!), поломка UI-переключателя `RU | EN`.
- Прокси: нет ли захардкоженных личных адресов/портов/ключей в git-истории или исходниках?

### 7. Память, производительность, многопоточность и `embed-models` / `embed-glossary`
- `include_bytes!` (`97.68 МБ` бинарь): влияет ли `load_static_slice` / `from_bytes` / `GzDecoder` на пиковый RSS? Загружается ли `master_glossary.tsv.gz` и `ru-syntax.bin` **один раз** или заново на каждую книгу/главу?
- Есть ли блокировки `std::sync::Mutex` через `.await`, `std::fs` на hot async путях, неограниченные `Vec`/`HashMap` (OOM на 1 000-страничном PDF)?
- Есть ли реальные риски паники (`unwrap`/`expect`/индексация `[..12]` на многобайтной UTF-8 строке!).
- Сборка на **Linux (`x86_64-unknown-linux-gnu` / `musl`)** для Yandex Cloud: есть ли Windows-only допущения в наших новых модулях?

### 8. Проверка контрактов CLI ↔ Web UI ↔ Документация
- Сверь `ARCHITECTURE_RU.md`, `bookforge translate --help`, `bookforge convert --help`, `bookforge ru-qa --help` и `serve/translation.rs`: совпадают ли имена флагов (`--target ru`, `--ru-full`, `--pdf-backend`, `--ocr-local`, `--strict-domain`, `--decision-judge`, `--gemini-key-pool`) и их дефолты?
- Проверить поведение при `cargo check --no-default-features` (минимальная сборка без `embed-models`/`embed-glossary`/`pdf-hayro`/`ocr-rten`).

---

## Формат итогового отчёта (СТРОГО)

1. **Исполнительное резюме** (10 строк макс.): есть ли признаки «франкенштейна», главные 3 риска по деньгам/качеству/стабильности, вердикт `SHIP / FIX-BEFORE-PROD / BLOCK`.
2. **Полная таблица находок** (без отбрасывания `P2`/`P3` — ZERO dropped bugs!):
   `| ID | Severity (P0/P1/P2/P3) | Зона | Файл:строка | Проблема | Конкретное доказательство / контрпример | Минимальный фикс | Регрессионный тест |`
3. **Карта дублирований и конфликтов** (где две функции делают одно и то же или спорят друг с другом).
4. **Аудит кэширования и стоимости на 1 книгу (100K EN слов):** точный подсчёт запросов и оценка `% cache hit` для Token Harbor / DeepSeek (`deepseek-v4.1-flash-1214`) с указанием мест, которые ломают префикс.
5. **Топ-5 самых быстрых правок с максимальным ROI** (отсортировано по `эффект / риск / объём диффа`).
6. **Что НЕ удалось проверить** (например, нет live-ключа или реального скан-PDF с таблицами) — перечисли честно.
```
