/* BookForge-RU Studio i18n layer (RU / EN switcher, default RU).
 * Non-invasive: leaves dashboard.js logic, IDs, API payloads, and book prose untouched. */
(function () {
  "use strict";

  const STORAGE_KEY = "bf_ui_lang";
  const SKIP_TAGS = new Set(["SCRIPT", "STYLE", "TEXTAREA", "CODE", "PRE", "NOSCRIPT"]);

  const DICT = {
    // Navigation & shell
    "Skip to content": "Перейти к содержимому",
    "Library": "Библиотека",
    "Book workspace": "Рабочая область",
    "Glossary": "Глоссарий",
    "Styles": "Стили",
    "Entities": "Персонажи и сущности",
    "Audiobooks": "Аудиокниги",
    "Audiobook studio": "Студия аудиокниг",
    "Review studio": "Студия редактуры",
    "Review": "Редактура",
    "Progress": "Прогресс",
    "Validation": "Валидация",
    "Sign out": "Выйти",
    "Collapse sidebar": "Свернуть панель",
    "Toggle navigation menu": "Открыть меню",
    "Toggle color theme": "Переключить тему",
    "Switch light or dark theme": "Переключить светлую или тёмную тему",
    "End this browser session and return to the login screen": "Завершить сессию в браузере",
    "+ Translate": "+ Перевод",
    "+ New translation": "+ Новый перевод",
    "+ New audiobook": "+ Новая аудиокнига",
    "New translation": "Новый перевод",
    "Translate a new book": "Перевести новую книгу",
    "Edition plan": "План издания",
    "Review & start": "Проверка и старт",
    "Ready to translate": "Готово к переводу",
    "Open Library": "Открыть библиотеку",
    "Primary": "Основное меню",
    "Studio navigation": "Навигация студии",
    "Mobile navigation": "Мобильная навигация",
    "Book workspace views": "Разделы книги",
    "No active book selected": "Активная книга не выбрана",

    // Library
    "Your library": "Ваша библиотека",
    "Open a translation workspace, inspect quality findings, or narrate a finished edition.":
      "Откройте рабочую область перевода, проверьте замечания качества или озвучьте готовую книгу.",
    "Books": "Книги",
    "Completed": "Готово",
    "Needs review": "Нужна проверка",
    "Narrate this book": "Озвучить книгу",
    "Audiobook edition": "Аудиокнига",
    "Translation edition": "Издание перевода",
    "Drop an EPUB to begin a new edition": "Перетащите EPUB, чтобы начать новый перевод",
    "No books match your current filter.": "Нет книг по текущему фильтру.",
    "Reset filters": "Сбросить фильтры",
    "Search library": "Поиск по библиотеке",
    "All": "Все",
    "Download EPUB": "Скачать EPUB",
    "Download draft EPUB": "Скачать черновой EPUB",

    // Statuses
    "Translating": "Переводится",
    "Running": "Выполняется",
    "Paused": "На паузе",
    "Stopped": "Остановлено",
    "Failed": "Ошибка",
    "Retry queued": "Повтор в очереди",
    "Succeeded with warnings": "Завершено с предупреждениями",
    "Pending": "Ожидание",
    "Warning": "Предупреждение",
    "Error": "Ошибка",
    "Warnings": "Предупреждения",
    "Errors": "Ошибки",
    "Enabled": "Включено",
    "Pre-existing": "Было ранее",
    "New regression": "Новая регрессия",

    // Wizard & translation setup
    "Back": "Назад",
    "Cancel": "Отмена",
    "Close": "Закрыть",
    "Clear": "Очистить",
    "Clear search": "Очистить поиск",
    "Clear filter": "Сбросить фильтр",
    "Translate from": "Язык оригинала",
    "Into": "На язык",
    "Target language": "Целевой язык",
    "Popular targets": "Популярные языки",
    "Browse & search all models →": "Все модели и поиск →",
    "Search models": "Поиск моделей",
    "No models match": "Модели не найдены",
    "Selected": "Выбрано",
    "Recommended": "Рекомендуется",
    "Cancel schedule": "Отменить расписание",
    "Start now": "Запустить сейчас",
    "Output layout": "Формат вывода",
    "Bilingual CSS style": "Стиль двуязычной вёрстки",
    "Inline separator": "Разделитель",
    "Primary translation estimate": "Оценка стоимости перевода",
    "Author style": "Стилистический паспорт",
    "Automatic author style": "Автоматический стилистический паспорт",
    "Saved passport": "Паспорт найден",
    "Local scan": "Локальный анализ",
    "Custom style": "Задан вручную",
    "Not enough English text": "Недостаточно английского текста",
    "Not English": "Другой язык оригинала",
    "Analyzing…": "Анализ книги…",
    "Preview unavailable": "Предпросмотр недоступен",
    "The selected style takes priority.": "Будет использован выбранный стиль.",
    "Only the automatic passport is disabled.": "Автоподбор выключен. Ручные настройки сохраняются.",
    "Local analysis for English to Russian. No extra model requests.": "Локальный анализ для перевода с английского на русский. Дополнительных запросов к модели нет.",
    "Analyzed locally without extra model calls": "Локально, без дополнительных запросов к модели",
    "Protected openings": "Защищённые повторы",
    "Sections with cues": "Разделы с подсказками",
    "Sentences": "Предложения",
    "Fiction": "Художественная проза",
    "Nonfiction": "Нон-фикшен",
    "Off": "Выкл.",
    "Disabled": "Выключено",
    "Provider": "Провайдер",
    "Model": "Модель",
    "Base URL": "Базовый URL",
    "API key": "API-ключ",
    "Paste once for this session": "Вставьте один раз на эту сессию",
    "Manual model ID (optional)": "ID модели вручную (необяз.)",
    "Concurrency": "Параллельность",
    "Reasoning / thinking": "Рассуждения (thinking)",
    "Validate output": "Проверять результат",
    "QA pass": "Проход QA",
    "Context window": "Окно контекста",
    "Editorial reviewer pass (optional)": "Редакторский проход (необяз.)",
    "Reviewer provider": "Провайдер критика",
    "Same as translator": "Как у переводчика",
    "Reviewer model ID (optional)": "Модель критика (необяз.)",
    "Reviewer base URL": "URL критика",
    "Reviewer reasoning": "Рассуждения критика",
    "Reviewer commentary language": "Язык комментариев критика",
    "Search reviewer models": "Поиск моделей критика",
    "Review-first (suggest redlines)": "Сначала проверка (предлагать правки)",
    "Preview ready": "Превью готово",
    "Narrative tense": "Время повествования",
    "Loanword policy": "Политика заимствований",
    "Do not translate (comma-separated)": "Не переводить (через запятую)",
    "Typography / punctuation (comma-separated)": "Типографика / пунктуация (через запятую)",
    "Book-specific editorial instructions": "Особые редакторские указания для книги",
    "This book only": "Только для этой книги",
    "Global": "Глобально",
    "Auto (recommended)": "Авто (рекомендуется)",
    "+ Add entity": "+ Добавить сущность",
    "+ Add term": "+ Добавить термин",
    "Entity source": "Оригинал сущности",
    "Entity target": "Перевод сущности",
    "Target rendering": "Перевод",
    "Term source": "Термин (EN)",
    "Term target": "Перевод (RU)",
    "Gender": "Род",
    "Add a file": "Добавить файл",
    "PDF conversion error:": "Ошибка конвертации PDF:",
    "Could not generate Book Bible": "Не удалось создать Библию книги",
    "Could not save Book Bible": "Не удалось сохранить Библию книги",
    "Advanced": "Дополнительно",

    // Progress & runtime controls
    "Pause": "Пауза",
    "Resume": "Продолжить",
    "Resume now": "Продолжить сейчас",
    "Stop": "Остановить",
    "Stop job": "Остановить задачу",
    "Retry failed / needs-review": "Повторить ошибки / проверку",
    "Retry all unresolved": "Повторить все нерешённые",
    "Queue retry": "Поставить повтор в очередь",
    "Live activity": "Живой журнал",
    "Issues": "Замечания",
    "No issues recorded.": "Замечаний нет.",
    "Could not load this job.": "Не удалось загрузить задачу.",
    "Runtime settings": "Настройки запуска",
    "Save runtime settings": "Сохранить настройки запуска",
    "Batch output tokens": "Макс. токенов ответа батча",
    "Batch max items": "Макс. элементов в батче",
    "Batch target tokens": "Целевой размер батча (токены)",
    "Provider attempts": "Попыток провайдера",
    "QA": "QA",
    "Double-check": "Двойная проверка",
    "Adaptive concurrency": "Адаптивная параллельность",
    "Adaptive batch sizing": "Адаптивный размер батча",
    "Next boundary": "Следующая граница",
    "Maintenance": "Обслуживание",
    "Find stale files": "Найти устаревшие файлы",

    // Review Studio v2 & Validation
    "Could not load review.": "Не удалось загрузить редактуру.",
    "Review is not available for this job.": "Редактура недоступна для этой задачи.",
    "No segments match this filter.": "Нет сегментов по этому фильтру.",
    "No translated segments yet.": "Переведённых сегментов пока нет.",
    "Filter segments": "Фильтр сегментов",
    "Previous segment": "Предыдущий сегмент",
    "Next segment": "Следующий сегмент",
    "Save & rebuild (Ctrl/Cmd+S)": "Сохранить и пересобрать (Ctrl/Cmd+S)",
    "Save & rebuild": "Сохранить и пересобрать",
    "Revert to model original": "Откатить к оригиналу модели",
    "Apply suggestion": "Применить правку",
    "Copy into editor": "Копировать в редактор",
    "Dismiss": "Отклонить",
    "Finding dismissed.": "Замечание отклонено.",
    "Cancel review": "Отменить проверку",
    "Editorial review failed:": "Ошибка редакторской проверки:",
    "Missing formatting markers:": "Отсутствуют маркеры разметки:",
    "Restore missing": "Восстановить недостающие",
    "Protected formatting markers intact:": "Защищённые маркеры в порядке:",
    "Validation failed": "Валидация не пройдена",
    "Validation could not run.": "Не удалось запустить валидацию.",

    // Glossary, Styles, Entities
    "Scope": "Область",
    "Book": "Книга",
    "Series": "Серия",
    "Book ID": "ID книги",
    "Series ID": "ID серии",
    "Category": "Категория",
    "Source": "Оригинал",
    "Target": "Перевод",
    "Translation": "Перевод",
    "Languages": "Языки",
    "Notes (optional)": "Заметки (необяз.)",
    "Add term": "Добавить термин",
    "Filter glossary terms": "Фильтр терминов глоссария",
    "Style sheets": "Таблицы стилей",
    "Style TOML": "TOML стиля",
    "Add sheet": "Добавить стиль",
    "Filter style sheets": "Фильтр стилей",
    "Add entity": "Добавить сущность",
    "Filter entities": "Фильтр сущностей",
    "Entity": "Сущность",
    "Save changes": "Сохранить изменения",
    "Edit": "Изменить",
    "Delete": "Удалить",
    "Remove": "Удалить",
    "Delete failed.": "Не удалось удалить.",

    // Audiobook Studio
    "Source EPUB": "Исходный EPUB",
    "Click to choose another EPUB": "Нажмите, чтобы выбрать другой EPUB",
    "Speech provider": "Провайдер озвучки",
    "Choose a voice": "Выберите голос",
    "Voice": "Голос",
    "Voice name": "Имя голоса",
    "Voice ID": "ID голоса",
    "Speed": "Скорость",
    "Chars per request": "Символов на запрос",
    "Format": "Формат",
    "Chunks": "Чанки",
    "Output": "Результат",
    "Status": "Статус",
    "Narration instructions": "Инструкции озвучки",
    "Optional OpenAI-compatible base URL": "Опциональный OpenAI-совместимый URL",
    "Advanced narration options": "Дополнительные настройки озвучки",
    "Chapter pause": "Пауза между главами",
    "None": "Нет",
    "Short (600ms)": "Короткая (600 мс)",
    "Medium (1200ms)": "Средняя (1200 мс)",
    "Long (2000ms)": "Длинная (2000 мс)",
    "Flat audio file for on-the-go": "Единый аудиофайл",
    "Normalize loudness": "Нормализация громкости",
    "Seed": "Зерно (Seed)",
    "Language": "Язык",
    "Chapters subset": "Подмножество глав",
    "Text normalization": "Нормализация текста",
    "Request timeout (s)": "Таймаут запроса (с)",
    "Output packaging": "Упаковка вывода",
    "Stitch each chapter": "Склеивать каждую главу",
    "Start audiobook": "Запустить озвучку",
    "Audiobook progress": "Прогресс аудиокниги",
    "Could not load this audiobook operation.": "Не удалось загрузить операцию озвучки.",
    "Audio playback is unavailable for this book.": "Воспроизведение аудио недоступно.",
    "Held in memory for this dashboard session": "Хранится в памяти только на время сессии",
  };

  const origTextMap = new WeakMap();
  const origAttrMap = new WeakMap();
  let observer = null;
  let applying = false;
  let pendingNodes = [];
  let rafPending = false;

  function flushPendingNodes() {
    rafPending = false;
    const nodes = pendingNodes;
    pendingNodes = [];
    if (applying || !nodes.length) return;
    const curLang = getLang();
    if (curLang !== "ru") return;
    applying = true;
    try {
      for (let i = 0; i < nodes.length; i++) walkAndApply(nodes[i], curLang);
    } finally {
      applying = false;
    }
  }

  function scheduleFlush() {
    if (rafPending) return;
    rafPending = true;
    const raf = window.requestAnimationFrame || function (cb) { return setTimeout(cb, 16); };
    raf(flushPendingNodes);
  }

  function getLang() {
    try {
      const saved = window.localStorage.getItem(STORAGE_KEY);
      return saved === "en" ? "en" : "ru";
    } catch (_e) {
      return "ru";
    }
  }

  function setLang(lang) {
    const next = lang === "en" ? "en" : "ru";
    try {
      window.localStorage.setItem(STORAGE_KEY, next);
    } catch (_e) {}
    document.documentElement.lang = next;
    applyAll(next);
    updateSwitcherButtons(next);
  }

  function translateExact(raw, lang) {
    if (!raw || raw.length > 130) return null;
    const match = /^(\s*)([\s\S]*?)(\s*)$/.exec(raw);
    if (!match) return null;
    const core = match[2];
    if (!core) return null;
    if (lang === "ru" && Object.prototype.hasOwnProperty.call(DICT, core)) {
      return match[1] + DICT[core] + match[3];
    }
    return null;
  }

  function processTextNode(node, lang) {
    const parent = node.parentElement;
    if (!parent || SKIP_TAGS.has(parent.tagName)) return;
    if (parent.closest && parent.closest("[data-bf-no-i18n], pre, code, textarea")) return;

    if (!origTextMap.has(node)) {
      origTextMap.set(node, node.nodeValue);
    }
    const orig = origTextMap.get(node);
    const target = lang === "ru" ? (translateExact(orig, "ru") ?? orig) : orig;
    if (node.nodeValue !== target) {
      node.nodeValue = target;
    }
  }

  function processAttrs(el, lang) {
    if (!el || el.nodeType !== 1 || SKIP_TAGS.has(el.tagName)) return;
    if (el.hasAttribute("data-bf-no-i18n")) return;
    const attrs = ["placeholder", "title", "aria-label"];
    let saved = origAttrMap.get(el);
    for (let i = 0; i < attrs.length; i++) {
      const name = attrs[i];
      if (!el.hasAttribute(name)) continue;
      if (!saved) {
        saved = {};
        origAttrMap.set(el, saved);
      }
      if (!Object.prototype.hasOwnProperty.call(saved, name)) {
        saved[name] = el.getAttribute(name);
      }
      const orig = saved[name];
      const next = lang === "ru" ? (translateExact(orig, "ru") ?? orig) : orig;
      if (el.getAttribute(name) !== next) {
        el.setAttribute(name, next);
      }
    }
  }

  function walkAndApply(root, lang) {
    if (!root) return;
    if (root.nodeType === 3) {
      processTextNode(root, lang);
      return;
    }
    if (root.nodeType !== 1) return;
    if (SKIP_TAGS.has(root.tagName)) return;
    processAttrs(root, lang);
    const tw = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
    let cur = tw.nextNode();
    while (cur) {
      if (cur.nodeType === 3) {
        processTextNode(cur, lang);
      } else if (cur.nodeType === 1) {
        processAttrs(cur, lang);
      }
      cur = tw.nextNode();
    }
  }

  function applyAll(lang) {
    applying = true;
    try {
      walkAndApply(document.body, lang);
      // Special theme toggle labels containing HTML entities.
      const sun = document.getElementById("sun");
      const moon = document.getElementById("moon");
      if (sun) sun.textContent = lang === "ru" ? "\u2600 Светлая" : "\u2600 Light";
      if (moon) moon.textContent = lang === "ru" ? "\u263E Тёмная" : "\u263E Dark";
    } finally {
      applying = false;
    }
  }

  function updateSwitcherButtons(lang) {
    document.querySelectorAll(".bf-lang-btn").forEach(function (btn) {
      const bLang = btn.getAttribute("data-lang");
      btn.classList.toggle("is-active", bLang === lang);
      btn.setAttribute("aria-pressed", bLang === lang ? "true" : "false");
    });
  }

  function injectStyleAndSwitchers() {
    if (!document.getElementById("bf-i18n-style")) {
      const st = document.createElement("style");
      st.id = "bf-i18n-style";
      st.textContent =
        ".bf-lang-switch{display:inline-flex;gap:2px;padding:2px;border:1px solid var(--line,rgba(128,128,128,.28));border-radius:8px;margin-bottom:6px;}" +
        ".bf-lang-btn{background:transparent;border:0;color:var(--muted,#888);font:600 11px/1 var(--sans,system-ui,sans-serif);padding:5px 8px;border-radius:6px;cursor:pointer;}" +
        ".bf-lang-btn.is-active{background:var(--accent,#2563eb);color:#fff;}";
      document.head.appendChild(st);
    }

    function makeSwitch(id) {
      const wrap = document.createElement("div");
      wrap.id = id;
      wrap.className = "bf-lang-switch";
      wrap.setAttribute("role", "group");
      wrap.setAttribute("aria-label", "Language / Язык");
      wrap.setAttribute("data-bf-no-i18n", "1");
      ["ru", "en"].forEach(function (code) {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "bf-lang-btn";
        b.setAttribute("data-lang", code);
        b.textContent = code.toUpperCase();
        b.onclick = function () { setLang(code); };
        wrap.appendChild(b);
      });
      return wrap;
    }

    const foot = document.querySelector(".sidebar-foot");
    if (foot && !document.getElementById("bf-lang-sidebar")) {
      foot.insertBefore(makeSwitch("bf-lang-sidebar"), foot.firstChild);
    }
    const mobile = document.querySelector(".mobilebar");
    if (mobile && !document.getElementById("bf-lang-mobile")) {
      const sw = makeSwitch("bf-lang-mobile");
      sw.style.marginBottom = "0";
      mobile.appendChild(sw);
    }
  }

  function boot() {
    injectStyleAndSwitchers();
    const lang = getLang();
    document.documentElement.lang = lang;
    applyAll(lang);
    updateSwitcherButtons(lang);

    if (observer) observer.disconnect();
    observer = new MutationObserver(function (mutations) {
      if (applying) return;
      if (getLang() !== "ru") return;
      let queued = false;
      for (let i = 0; i < mutations.length; i++) {
        const m = mutations[i];
        if (m.type === "childList") {
          m.addedNodes.forEach(function (n) { pendingNodes.push(n); queued = true; });
        } else if (m.type === "characterData") {
          pendingNodes.push(m.target);
          queued = true;
        }
      }
      if (queued) scheduleFlush();
    });
    observer.observe(document.body, { childList: true, subtree: true, characterData: true });
  }

  window.bfSetUiLang = setLang;
  window.bfGetUiLang = getLang;

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", boot);
  } else {
    boot();
  }
})();
