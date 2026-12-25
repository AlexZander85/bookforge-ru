// BookForge Studio — Local Settings & API Keys modal (Token Harbor, Gemini pool, proxy, RU defaults).
// Raw secrets are never stored in localStorage or returned by GET /api/settings.
(function () {
  if (typeof window === "undefined" || window.__bfSettingsLoaded) return;
  window.__bfSettingsLoaded = true;

  const isRu = () => (localStorage.getItem("bf_ui_lang") || "ru") === "ru";
  const T = (ru, en) => (isRu() ? ru : en);

  const STYLE = `
#bf-settings-btn {
  display: inline-flex; align-items: center; gap: 6px;
  padding: 5px 11px; border-radius: 999px;
  border: 1px solid var(--line, #d8cfc0);
  background: var(--card, #fff); color: var(--ink, #1f1a16);
  font: 600 12px/1.2 system-ui, -apple-system, sans-serif;
  cursor: pointer; margin-left: 8px;
}
#bf-settings-btn:hover { border-color: var(--accent, #b86f18); }
#bf-settings-backdrop {
  position: fixed; inset: 0; z-index: 9999;
  background: rgba(15, 12, 10, 0.52); backdrop-filter: blur(2px);
  display: flex; align-items: center; justify-content: center; padding: 16px;
}
#bf-settings-modal {
  width: 100%; max-width: 560px; max-height: 92vh; overflow-y: auto;
  background: var(--card, #fff); color: var(--ink, #1f1a16);
  border: 1px solid var(--line, #e4dccb); border-radius: 14px;
  box-shadow: 0 20px 50px rgba(0, 0, 0, 0.28); padding: 22px 24px;
  font: 13.5px/1.45 system-ui, -apple-system, sans-serif;
}
#bf-settings-modal h2 { margin: 0 0 4px; font-size: 18px; }
#bf-settings-modal .bfs-sub { color: var(--muted, #665d53); font-size: 12px; margin-bottom: 16px; word-break: break-all; }
#bf-settings-modal .bfs-field { margin-bottom: 14px; }
#bf-settings-modal label { display: flex; justify-content: space-between; align-items: center; font-weight: 600; font-size: 12.5px; margin-bottom: 5px; }
#bf-settings-modal .bfs-badge { font-weight: 600; font-size: 11px; padding: 2px 7px; border-radius: 999px; background: var(--soft, #f4efe4); color: var(--muted, #665d53); }
#bf-settings-modal .bfs-badge.ok { background: #e3f5e8; color: #196934; }
#bf-settings-modal input[type="password"], #bf-settings-modal input[type="text"], #bf-settings-modal select, #bf-settings-modal textarea {
  width: 100%; box-sizing: border-box; padding: 8px 10px;
  border: 1px solid var(--line, #d8cfc0); border-radius: 8px;
  background: var(--bg, #f9f6f0); color: var(--ink, #1f1a16);
  font: 13px ui-monospace, SFMono-Regular, Consolas, monospace;
}
#bf-settings-modal textarea { min-height: 68px; resize: vertical; }
#bf-settings-modal .bfs-row { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; }
#bf-settings-modal .bfs-checks { display: flex; flex-direction: column; gap: 7px; margin: 12px 0; }
#bf-settings-modal .bfs-checks label { justify-content: flex-start; gap: 8px; font-weight: 500; margin: 0; cursor: pointer; }
#bf-settings-modal .bfs-actions { display: flex; justify-content: space-between; align-items: center; gap: 8px; margin-top: 18px; }
#bf-settings-modal button {
  padding: 7px 14px; border-radius: 8px; border: 1px solid var(--line, #d8cfc0);
  background: var(--card, #fff); color: var(--ink, #1f1a16); font-weight: 600; cursor: pointer;
}
#bf-settings-modal button.bfs-primary { background: var(--accent, #b86f18); border-color: var(--accent, #b86f18); color: #fff; }
#bf-settings-modal button.bfs-link { border: none; background: transparent; color: #b42318; font-size: 11.5px; padding: 2px 4px; }
#bf-settings-modal .bfs-msg { font-size: 12px; color: #196934; min-height: 16px; }
#bf-settings-modal .bfs-msg.err { color: #b42318; }
`;

  function injectStyle() {
    if (document.getElementById("bf-settings-style")) return;
    const s = document.createElement("style");
    s.id = "bf-settings-style";
    s.textContent = STYLE;
    document.head.appendChild(s);
  }

  async function apiSettings(method, body) {
    const opts = { method, credentials: "same-origin", headers: {} };
    if (body !== undefined) {
      opts.headers["content-type"] = "application/json";
      opts.body = JSON.stringify(body);
    }
    const fn = typeof window.bfFetch === "function" ? window.bfFetch : fetch;
    const r = await fn("/api/settings", opts);
    const data = await r.json().catch(() => ({}));
    if (!r.ok) throw new Error(data.error || `HTTP ${r.status}`);
    return data;
  }

  function el(tag, attrs, ...children) {
    const node = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs || {})) {
      if (k === "class") node.className = v;
      else if (k === "text") node.textContent = v;
      else if (k.startsWith("on") && typeof v === "function") node.addEventListener(k.slice(2), v);
      else if (v !== undefined && v !== null) node.setAttribute(k, v);
    }
    for (const c of children) {
      if (c) node.appendChild(typeof c === "string" ? document.createTextNode(c) : c);
    }
    return node;
  }

  function closeModal() {
    const old = document.getElementById("bf-settings-backdrop");
    if (old) old.remove();
  }

  async function openSettingsModal() {
    closeModal();
    injectStyle();
    let data;
    try {
      data = await apiSettings("GET");
    } catch (e) {
      alert(T("Не удалось загрузить настройки: ", "Failed to load settings: ") + e.message);
      return;
    }

    const thInput = el("input", {
      type: "password",
      autocomplete: "off",
      placeholder: data.tokenharbor.set
        ? T("Оставить текущий (…", "Keep current (…") + (data.tokenharbor.last4 || "****") + ")"
        : "sk-...",
    });
    const gemInput = el("textarea", {
      autocomplete: "off",
      placeholder: data.gemini_pool.count > 0
        ? T(
            `Сохранено ключей: ${data.gemini_pool.count} (${data.gemini_pool.last4s.join(", ")}). Введите новые, чтобы заменить.`,
            `Saved keys: ${data.gemini_pool.count} (${data.gemini_pool.last4s.join(", ")}). Paste to replace.`
          )
        : T("По одному ключу на строку или через запятую", "One key per line or comma-separated"),
    });
    const proxyInput = el("input", {
      type: "text",
      autocomplete: "off",
      value: "",
      placeholder: data.gemini_proxy
        ? T(
            `Сохранён: ${data.gemini_proxy} (введите новый, чтобы заменить)`,
            `Saved: ${data.gemini_proxy} (type a new one to replace)`
          )
        : "http://127.0.0.1:<PORT>",
    });
    const providerSel = el(
      "select",
      {},
      ...[
        ["tokenharbor", "Token Harbor (DeepSeek V4.1 Flash)"],
        ["gemini", "Google Gemini (Free Pool)"],
        ["deepseek", "DeepSeek Official"],
        ["openrouter", "OpenRouter"],
        ["anthropic", "Anthropic (Claude)"],
        ["openai-compatible", "OpenAI-compatible"],
      ].map(([val, lbl]) => {
        const o = el("option", { value: val, text: lbl });
        if ((data.default_provider || "tokenharbor") === val) o.selected = true;
        return o;
      })
    );
    const modelInput = el("input", {
      type: "text",
      value: data.default_model || "deepseek-v4.1-flash-1214",
      placeholder: "deepseek-v4.1-flash-1214",
    });
    providerSel.addEventListener("change", () => {
      if (providerSel.value === "tokenharbor") modelInput.value = "deepseek-v4.1-flash-1214";
      else if (providerSel.value === "gemini") modelInput.value = "gemini-3.1-flash-lite";
    });
    const ruFullCb = el("input", { type: "checkbox" });
    ruFullCb.checked = !!data.default_ru_full;
    const decCb = el("input", { type: "checkbox" });
    decCb.checked = data.default_decision_judge !== false;

    const msg = el("div", { class: "bfs-msg" });
    const setMsg = (txt, err) => {
      msg.textContent = txt;
      msg.className = "bfs-msg" + (err ? " err" : "");
    };

    const save = async (extra) => {
      try {
        const payload = Object.assign(
          {
            tokenharbor_api_key: thInput.value || undefined,
            gemini_api_keys: gemInput.value || undefined,
            gemini_proxy: proxyInput.value || undefined,
            default_provider: providerSel.value,
            default_model: modelInput.value,
            default_ru_full: ruFullCb.checked,
            default_decision_judge: decCb.checked,
          },
          extra || {}
        );
        await apiSettings("POST", payload);
        setMsg(T("Сохранено локально (0600)", "Saved locally (0600)"), false);
        setTimeout(openSettingsModal, 350);
      } catch (e) {
        setMsg(e.message, true);
      }
    };

    const thBadge = el("span", {
      class: "bfs-badge" + (data.tokenharbor.set ? " ok" : ""),
      text: data.tokenharbor.set
        ? `${T("Задан", "Set")} (…${data.tokenharbor.last4 || ""}, ${data.tokenharbor.source})`
        : T("Не задан", "Not set"),
    });
    const gemBadge = el("span", {
      class: "bfs-badge" + (data.gemini_pool.count > 0 ? " ok" : ""),
      text:
        data.gemini_pool.count > 0
          ? `${data.gemini_pool.count} ${T("ключ.", "keys")} (${data.gemini_pool.file_count ? "file" : "env"})`
          : T("Не задан", "Not set"),
    });

    const modal = el(
      "div",
      { id: "bf-settings-modal", onclick: (e) => e.stopPropagation() },
      el("h2", { text: T("Настройки и API-ключи", "Settings & API Keys") }),
      el("div", {
        class: "bfs-sub",
        text: `${T("Локальный защищённый файл:", "Private local file:")} ${data.storage_path}`,
      }),
      el(
        "div",
        { class: "bfs-field" },
        el(
          "label",
          {},
          el("span", { text: "Token Harbor API Key (TOKENHARBOR_API_KEY)" }),
          el(
            "span",
            {},
            thBadge,
            data.tokenharbor.source === "file"
              ? el("button", {
                  type: "button",
                  class: "bfs-link",
                  text: T("Удалить", "Clear"),
                  onclick: () => save({ clear_tokenharbor_key: true }),
                })
              : null
          )
        ),
        thInput
      ),
      el(
        "div",
        { class: "bfs-field" },
        el(
          "label",
          {},
          el("span", { text: T("Пул ключей Gemini (GEMINI_API_KEYS)", "Gemini Key Pool (GEMINI_API_KEYS)") }),
          el(
            "span",
            {},
            gemBadge,
            data.gemini_pool.file_count > 0
              ? el("button", {
                  type: "button",
                  class: "bfs-link",
                  text: T("Удалить", "Clear"),
                  onclick: () => save({ clear_gemini_keys: true }),
                })
              : null
          )
        ),
        gemInput
      ),
      el(
        "div",
        { class: "bfs-field" },
        el(
          "label",
          {},
          el("span", { text: T("Прокси для Gemini (BOOKFORGE_GEMINI_PROXY)", "Gemini Proxy (BOOKFORGE_GEMINI_PROXY)") }),
          data.gemini_proxy_source === "file"
            ? el("button", {
                type: "button",
                class: "bfs-link",
                text: T("Сбросить", "Clear"),
                onclick: () => save({ clear_gemini_proxy: true }),
              })
            : null
        ),
        proxyInput
      ),
      el(
        "div",
        { class: "bfs-row bfs-field" },
        el("div", {}, el("label", { text: T("Провайдер по умолчанию", "Default provider") }), providerSel),
        el("div", {}, el("label", { text: T("Модель по умолчанию", "Default model") }), modelInput)
      ),
      el(
        "div",
        { class: "bfs-checks" },
        el("label", {}, ruFullCb, el("span", { text: T("Режим --ru-full по умолчанию", "Enable --ru-full preset by default") })),
        el("label", {}, decCb, el("span", { text: T("Судья gemini-decision-2 (--decision-judge)", "Enable gemini-decision-2 judge") }))
      ),
      msg,
      el(
        "div",
        { class: "bfs-actions" },
        el("button", { type: "button", text: T("Закрыть", "Close"), onclick: closeModal }),
        el("button", {
          type: "button",
          class: "bfs-primary",
          text: T("Сохранить настройки", "Save settings"),
          onclick: () => save(),
        })
      )
    );

    const backdrop = el("div", { id: "bf-settings-backdrop", onclick: closeModal }, modal);
    document.body.appendChild(backdrop);
  }

  function mountButton() {
    if (document.getElementById("bf-settings-btn")) return;
    injectStyle();
    const anchor =
      document.getElementById("bf-lang-sidebar") ||
      document.getElementById("bf-lang-mobile") ||
      document.querySelector(".top-actions, .topbar-right, header .actions, header");
    if (!anchor) return;
    const btn = el("button", {
      id: "bf-settings-btn",
      type: "button",
      text: T("⚙ Настройки", "⚙ Settings"),
      onclick: openSettingsModal,
    });
    if (anchor.tagName === "HEADER") anchor.appendChild(btn);
    else anchor.parentNode.insertBefore(btn, anchor.nextSibling);
  }

  window.addEventListener("keydown", (e) => {
    if (e.key === "Escape") closeModal();
  });

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", mountButton);
  } else {
    mountButton();
  }
  let mountRafPending = false;
  const scheduleMountButton = () => {
    if (mountRafPending || document.getElementById("bf-settings-btn")) return;
    mountRafPending = true;
    const raf = window.requestAnimationFrame || function (cb) { return setTimeout(cb, 16); };
    raf(() => {
      mountRafPending = false;
      mountButton();
    });
  };
  const obs = new MutationObserver(scheduleMountButton);
  obs.observe(document.documentElement, { childList: true, subtree: true });
})();
