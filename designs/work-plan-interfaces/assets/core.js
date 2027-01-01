/* Shared prototype runtime: icons, formatting helpers, local drafts and the review dock. */
(function () {
  "use strict";
  const GW = (window.GW = window.GW || {});

  const ICONS = {
    "arrow-left": '<path d="M19 12H5M11 18l-6-6 6-6"/>',
    "arrow-right": '<path d="M5 12h14M13 6l6 6-6 6"/>',
    "arrow-up-right": '<path d="M7 17 17 7M8 7h9v9"/>',
    "chevron-left": '<path d="m15 18-6-6 6-6"/>',
    "chevron-right": '<path d="m9 18 6-6-6-6"/>',
    "chevron-down": '<path d="m6 9 6 6 6-6"/>',
    "chevron-up": '<path d="m18 15-6-6-6 6"/>',
    "plus": '<path d="M12 5v14M5 12h14"/>',
    "minus": '<path d="M5 12h14"/>',
    "search": '<circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/>',
    "check": '<path d="m5 12.5 4.5 4.5L19 7"/>',
    "check-square": '<rect x="4" y="4" width="16" height="16" rx="3"/><path d="m8 12 3 3 5-6"/>',
    "calendar": '<rect x="3" y="5" width="18" height="16" rx="3"/><path d="M8 3v4M16 3v4M3 10h18"/>',
    "clock": '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
    "users": '<circle cx="9" cy="8" r="3"/><path d="M3 20c0-3 2.5-5 6-5s6 2 6 5M16 5.5a3 3 0 0 1 0 5.5M17 15c2.5.4 4 2 4 5"/>',
    "user": '<circle cx="12" cy="8" r="4"/><path d="M4 21c0-4 3-6.5 8-6.5S20 17 20 21"/>',
    "building": '<path d="M4 21V5l8-2 8 2v16M9 9h1M14 9h1M9 13h1M14 13h1M9 17h1M14 17h1M2 21h20"/>',
    "file": '<path d="M6 3h8l4 4v14H6zM14 3v5h5M9 13h6M9 17h6"/>',
    "file-plus": '<path d="M6 3h8l4 4v14H6zM14 3v5h5M12 11v6M9 14h6"/>',
    "download": '<path d="M12 3v12M7 11l5 5 5-5M4 21h16"/>',
    "edit": '<path d="m4 20 4-.8L19 8.2 15.8 5 4.8 16zM14 6.8l3.2 3.2"/>',
    "eye": '<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>',
    "x": '<path d="m6 6 12 12M18 6 6 18"/>',
    "alert": '<path d="m12 3 10 18H2zM12 9v5M12 17h.01"/>',
    "flag": '<path d="M5 21V4M5 4h12l-2 4 2 4H5"/>',
    "more": '<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>',
    "grid": '<rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/>',
    "rows": '<rect x="4" y="4" width="16" height="5" rx="1.5"/><rect x="4" y="10.5" width="16" height="5" rx="1.5"/><rect x="4" y="17" width="16" height="3.5" rx="1.75"/>',
    "filter": '<path d="M3 5h18l-7 8v6l-4 2v-8z"/>',
    "undo": '<path d="M4 8h9a6 6 0 0 1 0 12H8M4 8l4-4M4 8l4 4"/>',
    "link": '<path d="M10 14a4 4 0 0 0 5.7 0l2.8-2.8a4 4 0 0 0-5.7-5.7L11.5 7M14 10a4 4 0 0 0-5.7 0l-2.8 2.8a4 4 0 0 0 5.7 5.7l1.3-1.3"/>',
    "circle-check": '<circle cx="12" cy="12" r="9"/><path d="m8 12 3 3 5-6"/>',
    "circle": '<circle cx="12" cy="12" r="8.5"/>',
    "target": '<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="5"/><circle cx="12" cy="12" r="1.2"/>',
    "layers": '<path d="m12 3 9 5-9 5-9-5zM3 12l9 5 9-5M3 16l9 5 9-5"/>',
    "folder": '<path d="M3 7a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
    "folder-open": '<path d="M3 8V6a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v1M3 9h18l-2 10H4z"/>',
    "sliders": '<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>',
    "quote": '<path d="M5 11h5v6H5zM14 11h5v6h-5zM5 11c0-4 2-6 5-6M14 11c0-4 2-6 5-6"/>',
    "book": '<path d="M4 5a3 3 0 0 1 3-2h5v18H7a3 3 0 0 0-3 2zM12 3h5a3 3 0 0 1 3 3v15a3 3 0 0 0-3-2h-5"/>',
    "bookmark": '<path d="M6 4a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v18l-6-4-6 4z"/>',
    "panel-right": '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M14 4v16"/>',
    "maximize": '<path d="M8 3H3v5M16 3h5v5M8 21H3v-5M16 21h5v-5"/>',
    "refresh": '<path d="M20 7v5h-5M4 17v-5h5M6.1 8a7 7 0 0 1 11.4-1L20 12M4 12l2.5 5a7 7 0 0 0 11.4-1"/>',
    "clipboard": '<rect x="5" y="4" width="14" height="17" rx="2"/><path d="M9 4V2h6v2M8 10h8M8 14h8M8 18h5"/>',
    "send": '<path d="m21 3-7 18-4-7-7-4zM10 14 21 3"/>',
    "spark": '<path d="M12 3v4M12 17v4M3 12h4M17 12h4M5.6 5.6l2.8 2.8M15.6 15.6l2.8 2.8M18.4 5.6l-2.8 2.8M8.4 15.6l-2.8 2.8"/>'
  };

  GW.icon = function (name, size = 18, stroke = 1.8) {
    const body = ICONS[name] || ICONS.circle;
    return `<svg class="ico" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${stroke}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${body}</svg>`;
  };

  GW.esc = function (value) {
    return String(value == null ? "" : value)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  };

  GW.nl2br = function (value) {
    return GW.esc(value).replace(/\n/g, "<br>");
  };

  GW.plainText = function (el) {
    return (el.innerText || el.textContent || "").replace(/\u00a0/g, " ").replace(/\r/g, "").trim();
  };

  GW.shortOwner = function (name) {
    return String(name || "").replace(/[（(].*?[)）]/g, "").trim();
  };

  GW.ownerInitial = function (name) {
    const short = GW.shortOwner(name);
    return short ? short.slice(-1) : "人";
  };

  GW.ownerColor = function (name) {
    const palette = ["#37635a", "#8a4d3a", "#415d8a", "#7b5a8d", "#8a763a", "#3d6f70", "#985a64"];
    let sum = 0;
    for (const ch of GW.shortOwner(name)) sum += ch.codePointAt(0);
    return palette[sum % palette.length];
  };

  GW.unique = function (items) {
    return Array.from(new Set(items));
  };

  GW.weeklyStatus = {
    normal: { label: "正常推进", long: "正常推进 / 阶段完成", short: "正常" },
    watch: { label: "需关注", long: "推进有难度 / 需关注", short: "关注" },
    lag: { label: "节点滞后", long: "节点滞后 / 未完成", short: "滞后" },
    none: { label: "未评", long: "尚未评价", short: "未评" }
  };

  GW.roadStatus = {
    done: { label: "已完成", short: "完成" },
    doing: { label: "进行中", short: "推进" },
    todo: { label: "未开始", short: "待启" },
    delayed: { label: "已延期", short: "延期" }
  };

  GW.progressOf = function (items) {
    const total = items.length;
    const done = items.filter((item) => item.done).length;
    return { done, total, pct: total ? Math.round((done / total) * 100) : 0 };
  };

  GW.monthLabel = function (ym, style = "dot") {
    if (!ym) return "未定";
    const [year, month] = ym.split("-");
    if (style === "cn") return `${year} 年 ${Number(month)} 月`;
    if (style === "short") return `${Number(month)} 月`;
    if (style === "slash") return `${year}/${month}`;
    return `${year}.${month}`;
  };

  GW.monthRange = function (start, end) {
    const [sy, sm] = start.split("-").map(Number);
    const [ey, em] = end.split("-").map(Number);
    const list = [];
    let y = sy, m = sm;
    while (y < ey || (y === ey && m <= em)) {
      list.push(`${y}-${String(m).padStart(2, "0")}`);
      m += 1;
      if (m > 12) { m = 1; y += 1; }
    }
    return list;
  };

  GW.monthIndex = function (ym) {
    const [y, m] = ym.split("-").map(Number);
    return y * 12 + m - 1;
  };

  GW.quarterOf = function (ym) {
    return Math.ceil(Number(ym.split("-")[1]) / 3);
  };

  GW.deepClone = function (obj) {
    return JSON.parse(JSON.stringify(obj));
  };

  GW.toast = function (message, tone = "dark") {
    let host = document.querySelector(".gw-toast-host");
    if (!host) {
      host = document.createElement("div");
      host.className = "gw-toast-host";
      document.body.appendChild(host);
    }
    const node = document.createElement("div");
    node.className = `gw-toast gw-toast-${tone}`;
    node.setAttribute("role", "status");
    node.innerHTML = `${GW.icon(tone === "dark" ? "check" : "alert", 16)}<span>${GW.esc(message)}</span>`;
    host.appendChild(node);
    window.setTimeout(() => node.classList.add("is-out"), 2200);
    window.setTimeout(() => node.remove(), 2600);
  };

  GW.relativePath = function (concept) {
    return concept.kind === "weekly" ? `weekly/${concept.id}.html` : `roadmap/${concept.id}.html`;
  };

  GW.mountConcept = function (spec) {
    const concept = window.GW_CONCEPT_META[spec.id];
    if (!concept) throw new Error(`Unknown concept ${spec.id}`);
    const STORAGE_KEY = `gw-work-plan-redesign:v1:${spec.id}`;
    const initial = GW.deepClone(spec.initial);
    const params = new URLSearchParams(window.location.search);
    let mode = params.get("mode") === "edit" ? "edit" : "view";
    let data = initial;
    try {
      const stored = localStorage.getItem(STORAGE_KEY);
      if (stored) {
        const parsed = JSON.parse(stored);
        const valid = spec.kind === "weekly" ? Array.isArray(parsed.groups) && Array.isArray(parsed.tasks) : Array.isArray(parsed.categories) && Array.isArray(parsed.tasks);
        if (valid) data = parsed;
      }
    } catch (error) { data = initial; }

    const app = document.getElementById("app");
    const ui = spec.createUi ? spec.createUi() : {};
    if (mode === "edit" && spec.onEnterEdit) spec.onEnterEdit(ui, data);
    let savedTimer = null;
    const ctx = { data, ui, mode, edit: mode === "edit", concept };
    const api = {};

    api.save = function (quiet = false) {
      try {
        localStorage.setItem(STORAGE_KEY, JSON.stringify(data));
        const stamp = new Date();
        const label = `草稿已保存 ${String(stamp.getHours()).padStart(2, "0")}:${String(stamp.getMinutes()).padStart(2, "0")}`;
        const el = document.querySelector(".dock-saved");
        if (el) {
          el.textContent = quiet ? "草稿已保存" : label;
          el.classList.add("is-dirty");
          window.clearTimeout(savedTimer);
          savedTimer = window.setTimeout(() => el.classList.remove("is-dirty"), 1800);
        }
      } catch (error) { /* file:// or private mode: the in-memory prototype still works */ }
    };

    api.mutate = function (fn, options = {}) {
      fn(data);
      api.save();
      if (options.rerender !== false) api.refresh();
    };

    api.setUi = function (key, value, rerender = true) {
      ui[key] = value;
      if (rerender) api.refresh();
    };

    api.refresh = function () {
      ctx.data = data; ctx.ui = ui; ctx.edit = mode === "edit"; ctx.mode = mode;
      if (spec.beforeRender) spec.beforeRender(ctx);
      window.scrollTo(0, 0);
      app.innerHTML = spec.render(data, ctx);
      if (spec.bind) spec.bind(app, ctx, api);
      paintDock();
    };

    api.data = function () { return data; };

    function makeDock() {
      const list = window.GW_CATALOG_GROUPS[spec.kind];
      const position = list.findIndex((item) => item.id === spec.id);
      const prev = list[(position - 1 + list.length) % list.length];
      const next = list[(position + 1) % list.length];
      const dock = document.createElement("div");
      dock.className = "gw-dock";
      dock.setAttribute("aria-label", "方案预览导航");
      dock.innerHTML = `
        <div class="dock-lead">
          <a class="dock-home" href="../index.html" aria-label="返回全部方案" title="全部 20 个方案">${GW.icon("grid", 17)}</a>
          <span class="dock-code">${concept.code}</span>
          <span class="dock-title">${GW.esc(concept.name)}</span>
          <span class="dock-family">${GW.esc(concept.family)}</span>
        </div>
        <div class="dock-mode" role="group" aria-label="查看或编辑">
          <button type="button" data-dock-mode="view">${GW.icon("eye", 15)}查看</button>
          <button type="button" data-dock-mode="edit">${GW.icon("edit", 15)}编辑</button>
        </div>
        <div class="dock-tail">
          <span class="dock-saved">${localStorage.getItem(STORAGE_KEY) ? "本地草稿" : "演示数据"}</span>
          <button type="button" class="dock-reset" title="还原演示数据">${GW.icon("refresh", 15)}重置</button>
          <span class="dock-sep"></span>
          <a class="dock-nav" href="${GW.relativePath(prev)}" title="上一个：${GW.esc(prev.name)}" aria-label="上一个方案">${GW.icon("chevron-left", 17)}</a>
          <span class="dock-pos">${position + 1}/${list.length}</span>
          <a class="dock-nav" href="${GW.relativePath(next)}" title="下一个：${GW.esc(next.name)}" aria-label="下一个方案">${GW.icon("chevron-right", 17)}</a>
        </div>`;
      dock.addEventListener("click", (event) => {
        const modeBtn = event.target.closest("[data-dock-mode]");
        if (modeBtn) {
          const nextMode = modeBtn.dataset.dockMode;
          if (nextMode === mode) return;
          mode = nextMode;
          if (mode === "edit" && spec.onEnterEdit) spec.onEnterEdit(ui, data);
          const url = new URL(window.location.href);
          if (mode === "edit") url.searchParams.set("mode", "edit"); else url.searchParams.delete("mode");
          history.replaceState(null, "", url);
          api.refresh();
          return;
        }
        const resetBtn = event.target.closest(".dock-reset");
        if (resetBtn) {
          if (!window.confirm("恢复到导入样例时的演示数据？当前浏览器中的原型草稿将被清除。")) return;
          try { localStorage.removeItem(STORAGE_KEY); } catch (error) { /* ignore */ }
          data = GW.deepClone(spec.initial);
          Object.keys(ui).forEach((key) => delete ui[key]);
          if (spec.createUi) Object.assign(ui, spec.createUi());
          if (mode === "edit" && spec.onEnterEdit) spec.onEnterEdit(ui, data);
          api.save(true);
          api.refresh();
          GW.toast("已恢复演示数据");
        }
      });
      document.body.appendChild(dock);
      document.body.classList.add("has-dock");
      paintDock();
      return dock;
    }

    function paintDock() {
      const dock = document.querySelector(".gw-dock");
      if (!dock) return;
      dock.querySelectorAll("[data-dock-mode]").forEach((btn) => {
        const active = btn.dataset.dockMode === mode;
        btn.classList.toggle("is-active", active);
        btn.setAttribute("aria-pressed", active ? "true" : "false");
      });
      const saved = dock.querySelector(".dock-saved");
      if (saved) saved.textContent = localStorage.getItem(STORAGE_KEY) ? "本地草稿" : "演示数据";
    }

    document.body.classList.add("gw-concept");
    document.body.dataset.concept = spec.id;
    makeDock();
    api.refresh();

    if (spec.bindGlobal) spec.bindGlobal(api);
    return api;
  };

  // Generic helpers used by individual concept binders.
  GW.bindOutsideClose = function (root, selector, onClose) {
    root.addEventListener("click", (event) => {
      const target = event.target.closest(selector);
      if (target && !event.target.closest(".gw-drawer, .gw-modal, .gw-sheet, .gw-popover")) {
        try { onClose(); } catch (error) { /* ignore */ }
      }
    });
  };

  GW.focusFirst = function (root, selector) {
    const el = root.querySelector(selector);
    if (el) window.setTimeout(() => el.focus(), 40);
  };

  GW.listenEscape = function (ctx, handler) {
    const key = `esc-${Math.random()}`;
    ctx._escKey = key;
    document.addEventListener("keydown", function onKey(event) {
      if (event.key !== "Escape") return;
      if (!document.body.contains(ctx._root)) {
        document.removeEventListener("keydown", onKey);
        return;
      }
      handler();
    });
  };
})();
