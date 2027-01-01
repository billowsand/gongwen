/* Shared primitives for the two MDEX workbenches. No external dependencies. */
(function () {
  "use strict";
  const GW = (window.GW = window.GW || {});
  const ICONS = {
    "flow": '<circle cx="5" cy="6" r="2"/><circle cx="19" cy="14" r="2"/><circle cx="9" cy="18" r="2"/><path d="M7 6h4a3 3 0 0 1 3 3v1a3 3 0 0 0 3 3M9 16v-3h6"/>',
    "columns": '<rect x="3" y="4" width="18" height="16" rx="1"/><path d="M9 4v16M15 4v16M5.5 8h1.5M5.5 12h1.5M11.5 8h1.5M11.5 12h1.5M17.5 8h1.5M17.5 12h1.5"/>',
    "book": '<path d="M4 5a3 3 0 0 1 3-2h5v18H7a3 3 0 0 0-3 2zM12 3h5a3 3 0 0 1 3 3v15a3 3 0 0 0-3-2h-5"/>',
    "users": '<circle cx="9" cy="8" r="3"/><path d="M3 20c0-3 2.5-5 6-5s6 2 6 5M16 5.5a3 3 0 0 1 0 5.5M17 15c2.5.4 4 2 4 5"/>',
    "user": '<circle cx="12" cy="8" r="4"/><path d="M4 21c0-4 3-6.5 8-6.5S20 17 20 21"/>',
    "gantt": '<path d="M4 6h10M8 12h12M4 18h7"/><path d="M4 3v18"/>',
    "grid": '<rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><rect x="14" y="14" width="7" height="7" rx="1"/>',
    "kanban": '<rect x="3" y="4" width="5" height="16" rx="1"/><rect x="9.5" y="4" width="5" height="16" rx="1"/><rect x="16" y="4" width="5" height="16" rx="1"/><path d="M5 7.5h1M11.5 7.5h1M18 7.5h1"/>',
    "table": '<rect x="3" y="4" width="18" height="16" rx="1"/><path d="M3 9h18M3 14h18M9 4v16M15 4v16"/>',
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
    "x": '<path d="m6 6 12 12M18 6 6 18"/>',
    "edit": '<path d="m4 20 4-.8L19 8.2 15.8 5 4.8 16zM14 6.8l3.2 3.2"/>',
    "download": '<path d="M12 3v12M7 10l5 5 5-5M4 20h16"/>',
    "eye": '<path d="M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>',
    "calendar": '<rect x="3" y="5" width="18" height="16" rx="1"/><path d="M8 3v4M16 3v4M3 10h18"/>',
    "clock": '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
    "alert": '<path d="m12 3 10 18H2zM12 9v5M12 17h.01"/>',
    "flag": '<path d="M5 21V4M5 4h12l-2 4 2 4H5"/>',
    "target": '<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="5"/><circle cx="12" cy="12" r="1.2"/>',
    "clipboard": '<rect x="5" y="4" width="14" height="17" rx="1"/><path d="M9 4V2h6v2M8 10h8M8 14h8M8 18h5"/>',
    "info": '<circle cx="12" cy="12" r="9"/><path d="M12 11v6M12 7h.01"/>',
    "folder": '<path d="M3 7a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
    "link": '<path d="M10 14a4 4 0 0 0 5.7 0l2.8-2.8a4 4 0 0 0-5.7-5.7L11.5 7M14 10a4 4 0 0 0-5.7 0l-2.8 2.8a4 4 0 0 0 5.7 5.7l1.3-1.3"/>',
    "circle": '<circle cx="12" cy="12" r="8.5"/>',
    "circle-check": '<circle cx="12" cy="12" r="9"/><path d="m8 12 3 3 5-6"/>',
    "square-check": '<rect x="4" y="4" width="16" height="16"/><path d="m8 12 3 3 5-6"/>',
    "layers": '<path d="m12 3 9 5-9 5-9-5zM3 12l9 5 9-5M3 16l9 5 9-5"/>',
    "panel": '<rect x="3" y="4" width="18" height="16"/><path d="M15 4v16"/>',
    "bookmark": '<path d="M6 4h12v18l-6-4-6 4z"/>',
    "menu": '<path d="M4 7h16M4 12h16M4 17h16"/>',
    "save": '<path d="M5 3h12l3 3v15H4V4zM8 3v6h7V3M8 21v-8h8v8"/>'
  };

  GW.icon = function (name, size = 16, stroke = 1.7) {
    const body = ICONS[name] || ICONS.circle;
    return `<svg class="ico" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${stroke}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${body}</svg>`;
  };
  GW.esc = function (value) {
    return String(value == null ? "" : value)
      .replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;").replace(/'/g, "&#39;");
  };
  GW.plainText = function (el) {
    return (el.innerText || el.textContent || "").replace(/\u00a0/g, " ").replace(/\r/g, "");
  };
  GW.clone = function (obj) { return JSON.parse(JSON.stringify(obj)); };
  GW.unique = function (items) { return Array.from(new Set(items)); };
  GW.shortOwner = function (name) {
    return String(name || "").replace(/[（(].*?[)）]/g, "").trim();
  };
  GW.initial = function (name) {
    const s = GW.shortOwner(name);
    return s ? s.slice(-1) : "人";
  };
  GW.monthLabel = function (ym, style = "dot") {
    if (!ym) return "未定";
    const [y, m] = ym.split("-");
    if (style === "cn") return `${y} 年 ${Number(m)} 月`;
    if (style === "short") return `${Number(m)} 月`;
    return `${y}.${m}`;
  };
  GW.progress = function (items) {
    const total = items.length;
    const done = items.filter((i) => i.done).length;
    return { done, total, pct: total ? Math.round((done / total) * 100) : 0 };
  };
  GW.toast = function (message) {
    const host = document.getElementById("wfToastHost");
    if (!host) return;
    const node = document.createElement("div");
    node.className = "wf-toast";
    node.textContent = message;
    host.appendChild(node);
    window.setTimeout(() => {
      node.classList.add("is-out");
      window.setTimeout(() => node.remove(), 220);
    }, 2100);
  };

  GW.weeklyStatus = {
    normal: { label: "正常推进", short: "正常", cls: "ok" },
    watch: { label: "需要关注", short: "关注", cls: "warn" },
    lag: { label: "节点滞后", short: "滞后", cls: "danger" },
    none: { label: "未评价", short: "未评", cls: "muted" }
  };
  GW.roadStatus = {
    done: { label: "已完成", short: "完成", cls: "ok" },
    doing: { label: "进行中", short: "推进", cls: "info" },
    todo: { label: "未开始", short: "待启", cls: "muted" },
    delayed: { label: "已延期", short: "延期", cls: "danger" }
  };
  GW.statusChip = function (kind, status, text = "short") {
    const meta = kind === "week" ? GW.weeklyStatus[status] : GW.roadStatus[status];
    const info = meta || (kind === "week" ? GW.weeklyStatus.none : GW.roadStatus.todo);
    return `<span class="md-chip md-chip-${info.cls}"><i class="md-sq"></i>${GW.esc(info[text] || info.short)}</span>`;
  };
  GW.metric = function (value) {
    return `<span class="wf-mono">${GW.esc(value)}</span>`;
  };
  GW.getWeek = function (data, start) {
    return data.weeks.find((w) => w.start === start) || data.weeks[0];
  };
  GW.weekIndex = function (data, start) {
    return data.weeks.findIndex((w) => w.start === start);
  };
  GW.findTask = function (data, id) {
    return data.tasks.find((t) => t.id === id) || null;
  };
  GW.findNode = function (data, id) {
    for (const task of data.tasks) {
      const node = task.nodes.find((n) => n.id === id);
      if (node) return { node, task, category: data.categories.find((c) => c.id === task.categoryId) };
    }
    return null;
  };
  GW.readStorage = function (key, initial) {
    try {
      const raw = localStorage.getItem(key);
      if (raw) {
        const data = JSON.parse(raw);
        if (data && data.meta && data.meta.scaleLabel) return data;
      }
    } catch (error) { /* ignore broken drafts */ }
    return GW.clone(initial);
  };
  GW.writeStorage = function (key, data) {
    try { localStorage.setItem(key, JSON.stringify(data)); return true; } catch (error) { return false; }
  };
  GW.csv = function (rows) {
    return rows.map((row) => row.map((value) => {
      const text = String(value == null ? "" : value);
      return /[",\r\n]/.test(text) ? `"${text.replace(/"/g, '""')}"` : text;
    }).join(",")).join("\r\n");
  };
  GW.downloadCSV = function (filename, rows) {
    const blob = new Blob(["\uFEFF", GW.csv(rows)], { type: "text/csv;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = filename;
    link.style.display = "none";
    document.body.appendChild(link);
    link.click();
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  };
  GW.focusModal = function (modal) {
    if (!modal) return;
    window.requestAnimationFrame(() => {
      if (!modal.isConnected) return;
      const target = modal.querySelector(".wf-modal-close") || modal;
      target.focus({ preventScroll: true });
    });
  };
  GW.trapFocus = function (event, modal) {
    if (event.key !== "Tab" || !modal) return false;
    const selector = 'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [contenteditable="true"], [tabindex]:not([tabindex="-1"])';
    const items = Array.from(modal.querySelectorAll(selector)).filter((el) => el.getClientRects().length > 0);
    if (!items.length) { event.preventDefault(); modal.focus(); return true; }
    const first = items[0];
    const last = items[items.length - 1];
    const active = document.activeElement;
    if (event.shiftKey && (active === first || !modal.contains(active))) {
      event.preventDefault(); last.focus(); return true;
    }
    if (!event.shiftKey && (active === last || !modal.contains(active))) {
      event.preventDefault(); first.focus(); return true;
    }
    return false;
  };
})();
