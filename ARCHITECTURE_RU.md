# ARCHITECTURE_RU — Полная архитектура и пайплайн `bookforge-ru`

> Документ для быстрого онбординга нового разработчика или AI-агента.
> Описывает актуальное состояние форка `AlexZander85/bookforge-ru` (база — `JunjoSick/bookforge` v3.0.0, ветка `feat/bookforge-ru-qa`).
> Полная матрица переноса наработок из `d:\translator\new` и референсов: [docs/RU_MIGRATION_LEDGER.md](docs/RU_MIGRATION_LEDGER.md).
> Промт для независимого внешнего аудита: [EXTERNAL_AUDIT_PROMPT.md](EXTERNAL_AUDIT_PROMPT.md).

---

## 1. Назначение проекта

`bookforge-ru` — автономная **pure-Rust** фабрика перевода книг **EN → RU** (EPUB и PDF → EPUB) с целью качества, близкого к профессиональному литературному переводу и редактуре.

- **Ноль Python / spaCy / Natasha / pymorphy / Poppler / libpdfium / Docker в рантайме.**
- **Один автономный бинарник (all-in-one):** `target\release\bookforge.exe` (**`97.81 МБ`**, Rust Edition 2024, сборка с `--features "embed-models,embed-glossary"`):
  - **Вшиты внутрь (0 внешних файлов):** 4 локальные модели (`18.62 МБ`) + очищенный и сжатый мастер-глоссарий `master_glossary.tsv.gz` (`2.54 МБ`, `2662284` Б, `161163` строки).
  - Pure Rust стек: PDF `hayro 0.10` (`<b>`/`<i>`) + OCR `ocrs 0.14 / rten 0.28` + сжатие JPEG + NLP/BiLSTM.
- **Два режима оплаты API:**
  1. **Платный одноключевой:** Token Harbor (`deepseek-v4.1-flash-1214`, `https://tokenharbor.ai/v1`).
  2. **Бесплатный пул ключей Gemini:** ротация `GEMINI_API_KEY*` через `MultiKeyProvider` (`KeyManagerV106`) + калиброванный судья **`gemini-decision-2`** (`0` output tokens, Free Tier: 200 RPM / **50 000 TPM** / 10 000 RPD на ключ).

---

## 2. Карта рабочего пространства (8 крейтов)

```text
d:\translator\bookforge-ru\
├── Cargo.toml                           # Workspace (Edition 2024, resolver 3, Rust >=1.89)
├── models/                              # В .gitignore! Исходные веса для сборки (не коммитятся)
│   ├── ru-syntax.bin                    # 4.13 МБ (4 331 532 Б) — SergeyShk/ruSyntax 0.3.0 (CC BY-SA 4.0)
│   ├── en-syntax.bin                    # 2.84 МБ (2 978 394 Б) — SergeyShk/enSyntax 0.1.0 (CC BY-SA 4.0)
│   ├── text-detection.onnx              # 2.38 МБ (2 499 479 Б) — robertknight/ocrs (CC BY-SA 4.0)
│   ├── text-recognition.onnx            # 9.26 МБ (9 713 177 Б) — robertknight/ocrs (CC BY-SA 4.0)
│   └── master_glossary.tsv.gz           # 2.54 МБ (2662284 Б) — 161163 чистых строки (из 23.94 МБ CSV)
├── docs/RU_MIGRATION_LEDGER.md          # Реестр сохранения 1-в-1 (Dropped == 0)
└── crates/
    ├── bookforge-core/                  # IR (Book/Section/Block), маркеры <...>, провайдеры и цены
    │   ├── pricing/providers.json       # + tokenharbor (deepseek-v4.1-flash-1214)
    │   └── src/providers.rs             # PROVIDER_ENDPOINT_DEFAULTS (+ tokenharbor)
    ├── bookforge-epub/                  # Чтение, валидация, детерминированная пересборка EPUB
    ├── bookforge-pdf/                   # Pure-Rust PDF → EPUB (feature `pdf-hayro`: hayro 0.10 + `<b>`/`<i>`),
    │                                    # локальный OCR латиницы (`ocr-rten`: ocrs 0.14 + rten 0.28),
    │                                    # автоудаление фоновых сканов (`strip_full_page_scan_figures`),
    │                                    # PNG→JPEG сжатие иллюстраций (`image_compress.rs`), fallback Poppler
    ├── bookforge-store/                 # SQLite (rusqlite 0.41 bundled): jobs, segments, translations,
    │                                    # qa_findings (editorial_*), glossary_terms, кэш
    ├── bookforge-audio/                 # Опциональная генерация аудиокниг
    ├── bookforge-ru-qa/                 # ★ ВСЯ русская/английская лингвистика и ОТК (pure Rust)
    │   ├── Cargo.toml                   # features: "syntax" (rusyntax+ensyntax), "embed-glossary"
    │   ├── examples/pack_glossary.rs    # Воспроизводимый упаковщик CSV → master_glossary.tsv.gz
    │   ├── src/lib.rs                   # audit_pair(), RuQaReport, RuQaFinding, MqmDimension
    │   ├── src/morph_qa.rs              # anyseg + rumorph + enmorph + Aho-Corasick + ordinal/NOUN+NOUN
    │   ├── src/gender.rs                # RuSyntaxChecker (BiLSTM, from_path + from_bytes) + honorifics
    │   ├── src/bible_index.rs           # EN индексатор терминов + ensyntax проверка пола Библии
    │   ├── src/bible_import.rs          # Импорт 8 старых *_bible.json (включая raw_name/term_rules)
    │   ├── src/glossary_master.rs       # ULTIMATE_GLOSSARY + поэлементный rumorph + strict-domain + gzip
    │   ├── src/prompts_ru.rs            # Сохраненные промпты, NEGATIVE_RULES_BLOCK, 8 FEW_SHOT_*,
    │   │                                # формат пола «Имя — она (сказала)»
    │   ├── src/typography.rs            # Безопасная постобработка RU + детекторы TYPO-*
    │   ├── src/script_guard.rs          # Смешанные слова (dошло), лишняя латиница, leaks, CHAT-01/02
    │   ├── src/numbers.rs               # 1:24,000↔1:24 000, 5:39 P.M.↔17:39, #1↔первой, пропуск 3D
    │   ├── src/style_drift.rs           # EN↔RU кальки/канцелярит/штампы + дрейф not/must/should
    │   └── src/acceptance.rs            # Паспорт приёмки AC-01…AC-09 с SHA-256
    ├── bookforge-llm/                   # Провайдеры, батчинг, ретраи, промпты и LLM-судьи
    │   ├── src/provider.rs              # OpenAiCompatibleProvider (+ resolve_gemini_proxy для Gemini)
    │   ├── src/provider_dialects.rs     # WireDialect: OpenAiCompatible | Anthropic | Gemini
    │   ├── src/ru_prompts.rs            # Вшивает prompts_ru в batch/rendering.rs и scheduler.rs (target=ru)
    │   ├── src/multi_key.rs             # KeyManagerV106 + MultiKeyProvider + скользящий TPM-бакет 60с
    │   ├── src/gemini_decisions.rs      # GeminiDecisionClient (POST /v1beta/decisions, gemini-decision-2)
    │   ├── src/patch_judge.rs           # Хирургические патчи + fail-closed слепой судья
    │   ├── src/semantic_judge.rs        # Count-guided 1-word судья (yes/no + счётчики anyseg)
    │   ├── src/batch/rendering.rs       # Точка инъекции RU-промптов для батч-перевода
    │   └── src/scheduler.rs             # Точка инъекции RU-промптов для одиночных сегментов
    └── bookforge-cli/                   # Бинарник `bookforge.exe` (features: tui, serve, ocr-rten, pdf-hayro;
        │                                # опционально all-in-one: embed-models, embed-glossary)
        ├── src/accounting.rs            # AttachAttemptObserver (+ impl для MultiKeyProvider)
        └── src/commands/
            ├── convert.rs               # + --pdf-backend auto|hayro|poppler, --ocr-local, --ocr-models-dir
            ├── ru_qa.rs                 # Подкоманды `bookforge ru-qa ...` (+ --strict-domain, <embedded>)
            ├── serve.rs                 # + пресет Token Harbor + hydrate_state_keys()
            ├── serve/
            │   ├── assets.rs            # Подключает dashboard.js + i18n_ru.js + settings_ui.js
            │   ├── i18n_ru.js           # Локализация Review Studio v2 (RU | EN, default RU)
            │   ├── pdf_ingest.rs        # Ленивый авто-OCR латиницы (LazyRtenOcrEngine)
            │   ├── settings.rs          # GET/POST /api/settings, ru_settings.json (0600, masked)
            │   └── settings_ui.js       # Модалка «⚙ Настройки» (Token Harbor, Gemini pool, proxy)
            └── translate/
                ├── args.rs              # + --gemini-key-pool, --ru-full
                └── orchestration.rs     # Расширение --ru-full + пул ключей + авто review-job
```

Связанные внешние активы вне этого репозитория (`d:\translator\new\`):
- `d:\translator\new\glossary\ULTIMATE_GLOSSARY.csv` — исходный файл `23.94 МБ` (`315 766` строк EN→RU с тегами `::lit / ::sci / ::biz / ::pub / ::gen`). После поэлементной чистки `rumorph` + фильтров числительных/префиксов/`NOUN+NOUN`/3+ слов/лидирующих `! " # <` упакован в `models/master_glossary.tsv.gz` (**`2.54 МБ`**, **`2662284` Б**, **`161163` строки**, `10.6%`): `biz=54 730`, `sci=54 492`, `pub=28 596`, `gen=28 905`, `lit=17 179`.
- 8 готовых Библий `*_bible.json`: `Shroud`, `01_alien_clay`, `02_death_of_the_author`, `04_nova_scotia_house`, `05_some_desperate_glory`, `07_captives_war_1_5_livesuit`, `10_the_optimist_sam_altman`, `11_the_scaling_curve`.
- Очередь книг: `d:\translator\book\` (12 книг; `01_alien_clay` готова 100%, `02` частично переведена старым Python-раннером).

---

## 3. Полный пайплайн перевода и 3-слойный ОТК

```mermaid
flowchart TD
    A["Вход: EPUB или PDF<br/>(bookforge convert для PDF)"] --> B["Подготовка книги<br/>index-bible (Biga73 + ensyntax)<br/>+ import-master-glossary (ULTIMATE_GLOSSARY + rumorph)<br/>+ --auto-bible (1-call Библия + пол рассказчика)"]
    B --> C["Перевод (Draft)<br/>batch/rendering.rs + scheduler.rs<br/>+ ru_prompts.rs (только для target=ru):<br/>INSTRUCT_* + NEGATIVE_RULES_BLOCK +<br/>8 FEW_SHOT_* + пол «она (сказала)»"]
    C --> D{"Выбор провайдера"}
    D -->|"Платный"| D1["Token Harbor<br/>deepseek-v4.1-flash-1214<br/>(статичный префикс -> кэш $0.003/1M)"]
    D -->|"Бесплатный пул"| D2["--gemini-key-pool<br/>MultiKeyProvider (KeyManagerV106)<br/>+ Gemini proxy"]
    D1 --> E["Критик + Полиш + Сверка<br/>--qa all -> --double-check full<br/>-> --auto-correct -> --validate-output"]
    D2 --> E
    E --> F["Слой 1 ОТК (локально, 0 $, <5 мс)<br/>bookforge-ru-qa:<br/>rumorph + rusyntax (conj/nsubj) + anyseg +<br/>numbers + script_guard + style_drift + typography"]
    F --> G["Слой 2 ОТК (3 бесплатных ключа, 0 $)<br/>gemini-decision-2 (POST /v1beta/decisions):<br/>6 вопросов за 1 запрос, 0 output tokens,<br/>TPM-бакет 50 000/мин на ключ"]
    G --> H{"Есть риск >= 0.55<br/>или style < 2.2?"}
    H -->|"Да"| I["Слой 3 ОТК: Хирургическая правка<br/>patch_judge (только уникальные подстроки)<br/>-> слепой вердикт gemini-decision-2<br/>(p >= min_confidence)"]
    H -->|"Нет"| J["Сохранение в SQLite qa_findings<br/>(editorial_*) -> Review Studio v2"]
    I --> J
    J --> K["Финальная приёмка<br/>bookforge validate (--strict-epubcheck)<br/>+ ru-qa audit --json (AC-01…AC-09 + SHA-256)"]
```

### Что именно проверяет каждый слой

- **Слой 1 — `bookforge-ru-qa` (локально, 0 API-запросов):**
  - `rumorph 0.8.0`: неизвестные строчные русские слова (опечатки LLM типа `врутившая`), леммы, проверка согласования `ADJ+NOUN` с учётом `Animacy`.
  - `rusyntax 0.3.0` (`models/ru-syntax.bin`): UD-дерево, привязка `nsubj`/`nsubj:pass` + однородных глаголов `conj` к персонажу с барьерами на кавычках/двоеточии.
  - `anyseg 0.7.0`: точный счёт предложений EN/RU (для судьи и метрики ритма).
  - `aho-corasick 1.1.4`: проверка глоссария с fallback по леммам `rumorph`.
  - `script_guard.rs`: смешанные латино-кириллические слова (`dошло`), лишняя латиница, утечки промпта, AI-артефакты (`CHAT-01/02`).
  - `numbers.rs`: `1:24,000 ↔ 1:24 000`, `5:39 P.M. ↔ 17:39`, пропуск `3D`/`MP3`, числительные словами (`#1 ↔ первой`).
  - `style_drift.rs`: парные EN↔RU кальки/канцелярит/штампы/управление + дрейф отрицаний и модальности (`not`/`must`/`should`).
  - `typography.rs`: диалоги `— `, пробелы вокруг ` — `, удаление `[СБОЙ:...]` и висячих дублей, невидимый Unicode, прямые кавычки, `...` → `…`.
- **Слой 2 — `gemini-decision-2` (`POST /v1beta/decisions`, 0 output tokens):**
  - 1 запрос на пару EN/RU (вход считается 1 раз): `has_omission`, `has_hallucination`, `gender_error`, `glossary_violation`, `style_quality (0..3)`, `needs_patch`.
  - **Узкое горлышко Free Tier:** `50 000 TPM` на ключ (`KeyManagerV106` держит скользящее 60-секундное окно на каждую пару `(model, key_idx)`). На 3 ключах = `150 000 TPM` / `30 000 RPD`. Один shared `Arc<KeyManagerV106>` (`KeyManagerV106` клонируется как Arc) обслуживает translate + review-job + decision-судью; фактический `usage.total_input_tokens` возвращается в окно после ответа, а запрос больше per-key TPM-cap отвергается до отправки.
  - 429 различается по маркеру окна: `per day`/`daily`/`rpd` → дневной cooldown, иначе короткий `RateLimited` по `Retry-After` или JSON `retryDelay`; при 404 или невалидной схеме ответа — warning и автоматический fallback на `semantic_judge` без падения `review-job`.
- **Слой 3 — `patch_judge` + `semantic_judge`:**
  - Генеративная модель предлагает **только минимальные патчи** (`bad_ru` → `fixed_ru`, обязательная уникальность подстроки).
  - При `--decision-judge` каждый патч одобряется **калиброванной вероятностью `gemini-decision-2`** (`p >= min_confidence`); при отсутствии `--decision-judge` — слепым LLM-судьёй (`fail-closed` на битом JSON). `has_issue` — один калиброванный агрегат `max` по clamp-осям (`min_risk`, `min_style` настраиваются в `ru-qa review-job`; NaN → fail-closed).

---

## 4. Встроенные лингвистические библиотеки (`Cargo.lock`)

| Крейт | Версия | Назначение |
|---|---|---|
| `rumorph` + `rumorph-dict-ru` | `0.8.0` | Русская морфология OpenCorpora+Wiktionary (`17.7 мс` старт) |
| `enmorph` + `enmorph-dict-en` | `0.1.1` | Английская морфология (встроенный словарь) |
| `anyseg` | `0.7.0` | Токенизация и сплиттинг предложений EN/RU |
| `aho-corasick` | `1.1.4` | Мульти-поиск терминов глоссария |
| `rusyntax` | `0.3.0` | BiLSTM dependency parser RU (`models/ru-syntax.bin`, включён в `bookforge-cli`) |
| `ensyntax` | `0.1.0` | BiLSTM dependency parser EN (`models/en-syntax.bin`, включён в `bookforge-cli`) |
| `hayro` + `hayro-interpret` + `hayro-syntax` | `0.10.0` | Pure-Rust PDF парсер/рендерер (JBIG2/JPEG2000/CCITT, `#![forbid(unsafe_code)]`, замена Poppler) |
| `ocrs` + `rten` | `0.14.0` / `0.28.0` | Pure-Rust локальный OCR латиницы (EN-сканы без GPU, `models/text-*.onnx`) |
| `image` | `0.25` | Pure-Rust декодирование PNG и сжатие крупных непрозрачных иллюстраций в JPEG (`q=82`, `max 1400 px`) |

---

## 5. Переменные окружения и прокси (без секретов в Git!)

| Переменная | Назначение |
|---|---|
| `TOKENHARBOR_API_KEY` | Ключ платного Token Harbor (`deepseek-v4.1-flash-1214`, `$0.15/$0.60` peak, `$0.075/$0.30` off-peak `14:00–00:00 UTC` / `19:00–05:00 +05:00`, `$0.003` cache hit) |
| `GEMINI_API_KEYS` или `GEMINI_API_KEY`, `GEMINI_API_KEY_1..30` | Пул бесплатных ключей Gemini (сейчас обнаружено 3: `GEMINI_API_KEY`, `GEMINI_API_KEY_3`, `GEMINI_API_KEY_4`) |
| `BOOKFORGE_GEMINI_PROXY` | Runtime-прокси только для запросов к Gemini (`WireDialect::Gemini` и `gemini-decision-2`) |
| `HTTPS_PROXY` / `HTTP_PROXY` | Системный прокси (учитывается `reqwest` автоматически) |
| `BOOKFORGE_DEFAULT_GEMINI_PROXY` | **Build-time** переменная (`option_env!`): зашивает дефолтный прокси в локальный `bookforge.exe` без хардкода в исходниках Git |

Приоритет выбора прокси для Gemini: `--gemini-proxy` (доступен в `translate` и `ru-qa review-job`) → `BOOKFORGE_GEMINI_PROXY` → `BOOKFORGE_DEFAULT_GEMINI_PROXY` → системные `HTTPS_PROXY`/`HTTP_PROXY`. Явный `--gemini-proxy` пробрасывается и в `OpenAiCompatibleProvider` (Gemini dialect), и в `GeminiDecisionClient`.

Пул ключей Gemini: один shared `KeyManagerV106` (`max_tokens_per_minute = Some(50_000)` на ключ) переиспользуется между translate, review-job и `gemini-decision-2`; в `ru-qa review-job --decision-judge` доступны пороги `--min-confidence` (0..1), `--min-risk` (0..1) и `--min-style` (0..3) с отказом на `NaN` и выходом за диапазон.

> **Важно:** В исходном коде и GitHub-репозитории нет ни одного API-ключа или личного адреса прокси.

---

## 6. Справочник CLI-команд (`bookforge.exe`)

> Внимание: флаг целевого языка в `bookforge translate` — **`--target ru`** (не `--to ru`!).

```powershell
# 1. Проверка ключей, бэкенда PDF (hayro), моделей rusyntax/ensyntax/ocrs и прокси (секреты не выводятся)
bookforge.exe ru-qa keys-status

# 1b. Конвертация PDF / скана в EPUB (pure-Rust hayro + локальный EN OCR, без Poppler)
bookforge.exe convert book.pdf --out book_en.epub
bookforge.exe convert scan.pdf --ocr-local --out book_en.epub
# Запасной внешний бэкенд при необходимости: --pdf-backend poppler

# 2. Индексация терминов EN и проверка пола Библии через ensyntax
bookforge.exe ru-qa index-bible --source book.epub --bible book_bible.json --json bible_check.json

# 3. Импорт очищенных терминов из вшитого master_glossary.tsv.gz (или явный --csv) со строгим доменом
bookforge.exe ru-qa import-master-glossary `
  --book-id my_book --source book.epub --tag lit --min-score 0.85 --limit 500 --strict-domain=true

# 4. Полный издательский перевод ОДНИМ флагом --ru-full (Token Harbor)
#    Включает: --auto-bible, --qa all, --double-check full, --auto-correct,
#    --validate-output и автозапуск ru-qa review-job (--semantic-judge --patch-judge --decision-judge)
bookforge.exe translate book.epub --target ru `
  --provider tokenharbor --model deepseek-v4.1-flash-1214 --ru-full

# 5. Тот же перевод на бесплатном пуле 3 ключей Gemini
bookforge.exe translate book.epub --target ru `
  --provider gemini --model gemini-3.1-flash-lite --gemini-key-pool --ru-full

# 6. Отдельный 3-слойный ОТК готовой задачи с записью в Review Studio v2
bookforge.exe ru-qa review-job <job_id> `
  --bible book_bible.json --decision-judge --patch-judge `
  --provider tokenharbor --model deepseek-v4.1-flash-1214

# 7. Финальный аудит EPUB + паспорт AC-01…AC-09 с SHA-256
bookforge.exe ru-qa audit --source book_en.epub --target book_ru.epub --bible book_bible.json --json acceptance.json
bookforge.exe validate book_ru.epub --strict-epubcheck

# 8. Веб-интерфейс Review Studio v2 (1-click правки и Undo)
bookforge.exe serve
```

---

## 7. Сборка, тесты и известные нюансы Windows

```powershell
# Изолированный профиль Antigravity требует проброса RUSTUP_HOME/CARGO_HOME:
$env:RUSTUP_HOME='C:\Users\AlexZander\.rustup'
$env:CARGO_HOME='C:\Users\AlexZander\.cargo'
Set-Location 'd:\translator\bookforge-ru'

# Тесты ядра лингвистики (с rusyntax + ensyntax)
cargo test --release -p bookforge-ru-qa --features syntax

# Тесты ротатора, промптов и gemini-decision-2
cargo test --release -p bookforge-llm --lib gemini_decisions
cargo test --release -p bookforge-llm --lib multi_key
cargo test --release -p bookforge-llm --lib ru_prompts
cargo test --release -p bookforge-cli --bin bookforge ru_full_tests

# Пересборка локального all-in-one release-бинарника со встроенными моделями, глоссарием и прокси
$env:BOOKFORGE_DEFAULT_GEMINI_PROXY='http://127.0.0.1:<PORT>'
cargo build --release -p bookforge-cli --features "embed-models,embed-glossary"
```

### Известные зоны риска для внешнего аудита («швы» сборки)
1. **Пересечение проходов в `--ru-full`:** связка `--qa all` + `--double-check full` + `--auto-correct` + авто `ru-qa review-job` (`semantic_judge` + `gemini-decision-2` + `patch_judge`) — проверить на избыточные вызовы API.
2. **Стабильность prefix cache (Token Harbor / DeepSeek):** убедиться, что `ru_prompts.rs` + динамические глоссарии/Библия/контекст в `batch/rendering.rs` и `scheduler.rs` не ломают кэш-префикс.
3. **`hayro_backend.rs` (`collect_type1_run_styles`):** последовательный индекс `stream_run_index` для Type1-шрифтов при пустых строках, `FillStroke` (двойной вызов `draw_glyph_run`) и вложенных `Form XObject`; повторный `load_pdf()` на каждый метод.
4. **Доменный глоссарий:** `ULTIMATE_GLOSSARY` (жёсткие правила должны оставаться в Book Bible; проверить, не попадает ли тривиальная лексика в промпт и не остались ли обрубки вроде `100 woman → сотня женщина`).
5. **Web Settings (`serve/settings.rs`, `settings_ui.js`):** проверить наследование `TOKENHARBOR_API_KEY`/`GEMINI_API_KEYS`/`BOOKFORGE_GEMINI_PROXY` в `resume` и `review-job`, права `ru_settings.json` и отсутствие утечек ключей.
6. **Вес и память:** `97.81 МБ` бинарь (`embed-models` + `embed-glossary`); проверить пиковый RSS при загрузке моделей и декомпрессии `master_glossary.tsv.gz`.
7. **Linux-совместимость для Yandex Cloud:** прогнать `x86_64-unknown-linux-gnu` / `musl` и убедиться в отсутствии Windows-only допущений.
8. **Внешние проверки (`cargo fmt` / `clippy` / `D:\ohmyrust`):** `cargo fmt --check` = 0, `clippy` (`embed-models,embed-glossary`) = 0 warnings; `ohmyrust audit` подсвечивает upstream `audio`/`store` (`unsafe`, `blocking in async`) и `LazyLock` regex `.expect()`.

### Обязательные правила для следующего агента
1. **Диск `D:` ограничен по месту** (~8.5 ГБ свободно после очистки `target\debug`, который весил 10.3 ГБ). Запускайте **`cargo test --release`** / **`cargo build --release`**, не плодите `target\debug` без нужды.
2. **Git-сеть на Windows:** используйте системный `& "C:\Program Files\Git\cmd\git.exe"` со сброшенным `HTTPS_PROXY=''` / `HTTP_PROXY=''` (иначе `deepai-code-desktop` git может зависать на credential helper).
3. **Не коммитьте `models/*.bin`, API-ключи и личный прокси.** Прокси задаётся только через env (`BOOKFORGE_DEFAULT_GEMINI_PROXY` при сборке или `BOOKFORGE_GEMINI_PROXY` / `--gemini-proxy` при запуске).
4. **Пресет `--ru-full` уважает явные флаги** (`--qa`, `--double-check`), но не перетирает их; `ru_prompts.rs` активируется строго при `target=ru`.
5. **Остановка при исчерпании квоты:** `MultiKeyProvider` и `GeminiDecisionClient` возвращают `LlmError::Provider("QUOTA_EXHAUSTED: ...")` — никогда не подменяйте переведённые сегменты заглушками `[EN-FALLBACK]`.
6. **Точность аудита EPUB:** `ru-qa audit` сравнивает сегменты попарно EN↔RU только при совпадении числа блоков; если EPUB собран сторонним скриптом и число блоков разное, он честно переключается на моноязычный RU QA.
