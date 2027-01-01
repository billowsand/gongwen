/* 年度重点工作路线图工作台：战略全景、责任矩阵、推进看板、可编辑网格。
   四个视图共用 MDEX 外壳、筛选上下文、节点弹窗与草稿。 */
(function () {
  "use strict";
  const GW = window.GW;
  const ico = GW.icon;
  const esc = GW.esc;
  const DATA = window.GW_FINAL.roadmap;
  const STORE = "gw-work-plan-final:v1:roadmap";
  const VIEWS = [
    { id: "gantt", label: "战略全景", icon: "gantt", desc: "类别分组、任务成行，节点以到期月份落在十六个月时间轴上" },
    { id: "matrix", label: "责任矩阵", icon: "grid", desc: "按责任人 × 月份聚合节点，单元格点开看明细" },
    { id: "kanban", label: "推进看板", icon: "kanban", desc: "四列状态过节点，每列先展示前四项，其余按需展开" },
    { id: "grid", label: "可编辑网格", icon: "table", desc: "按任务分页；格内改文字、勾验收，点行打开节点详情" }
  ];
  const PAGE = { gantt: 10, grid: 6 };
  const COLUMN_PREVIEW = 4;
  const STATUS_ORDER = { delayed: 0, doing: 1, todo: 2, done: 3 };
  const app = document.getElementById("app");
  const overlay = document.getElementById("overlay");
  const initial = GW.clone(DATA);
  let data = GW.readStorage(STORE, initial);
  const owners = data.owners;
  const ownerMap = Object.fromEntries(owners.map((o) => [o.short, o]));
  const catMap = Object.fromEntries(data.categories.map((c) => [c.id, c]));
  const months = data.months;
  const YEARS = [];
  for (const m of months) {
    const y = m.slice(0, 4);
    let g = YEARS.find((x) => x.year === y);
    if (!g) { g = { year: y, months: [] }; YEARS.push(g); }
    g.months.push(m);
  }
  function hashView() {
    const h = (window.location.hash || "").replace(/^#/, "");
    return VIEWS.some((v) => h === v.id) ? h : "gantt";
  }
  const ui = {
    view: hashView(), category: "all", owner: "all", status: "all", keyword: "",
    editing: false, nodeModal: null, pages: { gantt: 1, grid: 1 },
    cell: null, density: "compact", expandedColumns: {}, lastSaved: ""
  };
  let saveTimer = null;
  let modalFocusKey = "";

  const viewDef = (id) => VIEWS.find((v) => v.id === id) || VIEWS[0];
  const short = (name) => GW.shortOwner(name);
  const nodeById = (id) => GW.findNode(data, id);
  const catOf = (task) => catMap[task.categoryId] || data.categories[0];
  function recalc(node) {
    const p = GW.progress(node.acceptance);
    node.done = p.done;
    if (p.total > 0 && p.done === p.total) node.status = "done";
    else if (node.due < data.meta.referenceMonth) node.status = "delayed";
    else if (p.done > 0) node.status = "doing";
    else node.status = "todo";
  }
  function nodeTextMatch(node, task, q) {
    return [task.name, task.code, node.name, node.deliverable, node.units.join(" "), node.owners.join(" "), node.acceptance.map((a) => a.text).join(" ")].join(" ").toLowerCase().includes(q);
  }
  // Node-level filter shared by the four roadmap views.
  // Keyword may match a task name (all of its remaining nodes) or a specific node.
  function filteredRefs() {
    const q = ui.keyword.toLowerCase();
    const refs = [];
    for (const cat of data.categories) {
      if (ui.category !== "all" && cat.id !== ui.category) continue;
      for (const task of data.tasks.filter((t) => t.categoryId === cat.id)) {
        const taskHit = q && [task.code, task.name].join(" ").toLowerCase().includes(q);
        for (const node of task.nodes) {
          if (ui.owner !== "all" && !node.owners.some((o) => short(o) === ui.owner)) continue;
          if (ui.status !== "all" && node.status !== ui.status) continue;
          if (q && !taskHit && !nodeTextMatch(node, task, q)) continue;
          refs.push({ node, task, category: cat });
        }
      }
    }
    return refs;
  }
  function acceptanceStats(refs) {
    let done = 0, total = 0;
    for (const { node } of refs) {
      const p = GW.progress(node.acceptance);
      done += p.done; total += p.total;
    }
    return { done, total, pct: total ? Math.round(done / total * 100) : 0 };
  }
  function taskProgress(task) {
    let done = 0, total = 0;
    for (const node of task.nodes) { const p = GW.progress(node.acceptance); done += p.done; total += p.total; }
    return { done, total, pct: total ? Math.round(done / total * 100) : 0 };
  }
  function taskStatus(task) {
    if (task.nodes.some((n) => n.status === "delayed")) return "delayed";
    if (task.nodes.every((n) => n.status === "done")) return "done";
    if (task.nodes.every((n) => n.status === "todo")) return "todo";
    return "doing";
  }
  function pageInfo(total, page, size) {
    if (!total) return { from: 0, to: 0, pages: 1, page: 1, text: "共 0 项任务" };
    const pages = Math.max(1, Math.ceil(total / size));
    const p = Math.min(Math.max(1, page), pages);
    const from = (p - 1) * size + 1;
    const to = Math.min(total, p * size);
    return { from, to, pages, page: p, text: `第 ${from}–${to} 项任务，共 ${total} 项任务` };
  }
  function compareNodes(a, b) {
    const SA = STATUS_ORDER[a.node.status] ?? 9, SB = STATUS_ORDER[b.node.status] ?? 9;
    const d = a.node.due.localeCompare(b.node.due);
    if (d !== 0) return d;
    return a.task.code.localeCompare(b.task.code, "zh-CN", { numeric: true }) || a.node.index - b.node.index;
  }
  function monthPct(ym) {
    const i = Math.max(0, months.indexOf(ym));
    return ((i + 0.5) / months.length) * 100;
  }
  function ownerPill(o) {
    return `<span class="wf-owner"><i>${esc(o.short.slice(-1))}</i>${esc(o.short)}</span>`;
  }
  function searchBox() {
    return `<span class="wf-search">${ico("search", 14)}<input type="search" data-search-input value="${esc(ui.keyword)}" placeholder="任务、节点、责任人" aria-label="搜索路线图"><span class="wf-search-clear ${ui.keyword ? "" : "hidden"}"><button type="button" data-search-clear aria-label="清除搜索">${ico("x", 13)}</button></span></span><button type="button" class="md-btn" data-search-go>查询</button>`;
  }
  function categoryTabsHTML() {
    const all = [`<button type="button" data-r-category="all" class="${ui.category === "all" ? "is-active" : ""}">全部 <em>${data.tasks.length}</em></button>`];
    for (const c of data.categories) {
      const count = data.tasks.filter((t) => t.categoryId === c.id).length;
      all.push(`<button type="button" data-r-category="${c.id}" class="${ui.category === c.id ? "is-active" : ""}"><span class="cate-sq" style="--c:${c.color}"></span>${esc(c.name)} <em>${count}</em></button>`);
    }
    return `<div class="wf-groupbar" role="group" aria-label="按类别筛选">${all.join("")}</div>`;
  }
  function ownerSelect() {
    return `<label class="wf-select"><select data-r-filter-owner aria-label="责任人筛选">${[["all", "全部责任人"], ...owners.map((o) => [o.short, o.short])].map(([v, l]) => `<option value="${v}" ${ui.owner === v ? "selected" : ""}>${l}</option>`).join("")}</select>${ico("chevron-down", 13)}</label>`;
  }
  function statusSelect() {
    return `<label class="wf-select"><select data-r-filter-status aria-label="节点状态筛选">${[["all", "全部状态"], ["doing", "进行中"], ["todo", "未开始"], ["done", "已完成"], ["delayed", "已延期"]].map(([v, l]) => `<option value="${v}" ${ui.status === v ? "selected" : ""}>${l}</option>`).join("")}</select>${ico("chevron-down", 13)}</label>`;
  }
  function keywordTag() {
    if (!ui.keyword) return "";
    return `<span class="wf-filter-tag">搜索：${esc(ui.keyword)}<button type="button" data-search-clear aria-label="清除搜索">${ico("x", 12)}</button></span>`;
  }
  function topbar() {
    return `<div class="wf-topline"><div class="wf-brand"><span class="wf-mark">文</span><span class="wf-brand-name">公文助手</span></div><div class="wf-crumb"><span>工作计划</span><i>/</i><b>年度重点工作路线图</b></div><div class="wf-top-right"><span class="wf-theme-tag"><i></i>MDEX 纸墨</span><a class="wf-top-link" href="index.html">${ico("arrow-left", 13)} 终稿索引</a></div></div>`;
  }
  function docline() {
    const editLabel = ui.editing ? ico("check", 14) + "完成编辑" : ico("edit", 14) + "编辑节点";
    return `<div class="wf-docline"><div class="wf-doc-head"><div class="wf-doc-name">${esc(data.meta.title)}</div><div class="wf-doc-meta"><span>${esc(data.meta.period)}</span><span class="sep"></span><span>基准月 ${esc(data.meta.referenceMonth.replace("-", "."))}</span><span class="sep"></span><span><b>${data.tasks.length}</b> 项任务 / <b>${data.tasks.reduce((n, t) => n + t.nodes.length, 0)}</b> 个节点 / <b>${data.categories.length}</b> 个类别</span><span class="sep"></span><span class="md-tag accent">${esc(data.meta.scaleLabel)}</span></div></div><div class="wf-actions">${ui.editing ? `<span class="wf-edit-state"><i></i>编辑中</span>` : ""}<button type="button" class="md-btn ${ui.editing ? "primary" : ""}" data-edit-toggle>${editLabel}</button><button type="button" class="md-btn ghost" data-export title="导出当前筛选节点（CSV）">${ico("download", 14)}导出</button></div></div>`;
  }
  function tabs() {
    return `<div class="wf-viewtabs"><div class="wf-viewtab-set" role="tablist" aria-label="工作视图">${VIEWS.map((v) => `<button type="button" class="wf-viewtab ${ui.view === v.id ? "is-active" : ""}" data-view="${v.id}" role="tab" aria-selected="${ui.view === v.id}">${ico(v.icon, 15)}${v.label}</button>`).join("")}</div><div class="wf-scale"><i class="wf-sq"></i><b>规模演示</b> · 6 类 × 20 项 · 共 ${data.tasks.length} 项任务 / ${data.tasks.reduce((n, t) => n + t.nodes.length, 0)} 个节点</div></div>`;
  }
  function filterbar() {
    return `<div class="wf-filterbar">${categoryTabsHTML()}<span class="wf-spacer"></span>${ownerSelect()}${statusSelect()}${searchBox()}</div>`;
  }
  function viewhead(title, desc, right = "") {
    return `<div class="wf-viewhead"><span class="wf-viewhead-title">${ico(viewDef(ui.view).icon, 15)}${title}</span><span class="wf-viewhead-desc">${desc}</span><span class="wf-viewhead-right">${right}</span></div>`;
  }
  function pager(total, page, size, cls = "") {
    const info = pageInfo(total, page, size);
    return `<div class="wf-pager ${cls}"><span class="wf-pager-info">${info.text}</span><div class="wf-pager-controls"><button type="button" class="md-btn" data-page-prev ${info.page <= 1 ? "disabled" : ""}>${ico("chevron-left", 14)}上一页</button><span class="wf-page-num">${info.page} / ${info.pages}</span><button type="button" class="md-btn" data-page-next ${info.page >= info.pages ? "disabled" : ""}>下一页${ico("chevron-right", 14)}</button></div></div>`;
  }
  function empty(message) {
    return `<div class="wf-empty">${ico("search", 28)}<b>当前条件下没有节点</b><p>${esc(message || "可以换一个类别、责任人、状态，或清除搜索关键词。")}</p><button type="button" class="md-btn" data-clear-filters>清除筛选</button></div>`;
  }

  // -------------------------------------------------------------------------
  // R01 战略全景
  // -------------------------------------------------------------------------
  function ganttView() {
    const refs = filteredRefs();
    const grouped = new Map();
    for (const ref of refs) {
      if (!grouped.has(ref.task.id)) grouped.set(ref.task.id, { task: ref.task, category: ref.category, nodes: [] });
      grouped.get(ref.task.id).nodes.push(ref.node);
    }
    const items = Array.from(grouped.values());
    const info = pageInfo(items.length, ui.pages.gantt, PAGE.gantt);
    ui.pages.gantt = info.page;
    const pageItems = items.slice((info.page - 1) * PAGE.gantt, info.page * PAGE.gantt);
    let body = "";
    let lastCat = null;
    for (const item of pageItems) {
      if (item.category.id !== lastCat) {
        lastCat = item.category.id;
        body += `<div class="r-gantt-catband"><span class="cate-sq" style="--c:${item.category.color}"></span><b>${esc(item.category.ordinal)}、${esc(item.category.name)}</b><span>${catTaskCount(item.category.id)} 项任务 / ${catNodeCount(item.category.id)} 个节点</span></div>`;
      }
      const task = item.task;
      const nodes = item.nodes.slice().sort((a, b) => a.due.localeCompare(b.due) || a.index - b.index);
      const p = taskProgress(task);
      const idxs = nodes.map((n) => Math.max(0, months.indexOf(n.due)));
      const first = Math.min(...idxs), last = Math.max(...idxs);
      const barLeft = ((first + 0.5) / months.length) * 100;
      const barWidth = ((last - first) / months.length) * 100;
      const markers = nodes.map((n) => `<button type="button" class="r-gantt-marker st-${n.status}" style="left:${monthPct(n.due)}%" data-open-node="${n.id}" title="${esc(task.code)}.${n.index} ${esc(n.name)}&#10;${GW.monthLabel(n.due, "cn")} · ${GW.roadStatus[n.status].label}"><span>${n.index}</span></button>`).join("");
      body += `<div class="r-gantt-row"><div class="r-gantt-task"><div class="r-gantt-tasktop"><span class="r-gantt-code">${esc(task.code)}</span><span class="md-tag ${task.priority === "重点" ? "accent" : ""}">${esc(task.priority)}</span><span class="r-gantt-name" title="${esc(task.name)}">${esc(task.name)}</span></div><div class="r-gantt-sub">验收 ${p.done}/${p.total} · 显示节点 ${nodes.length}/${task.nodes.length}</div></div><div class="r-gantt-track"><div class="r-gantt-bar" style="left:${barLeft}%;width:${barWidth}%"></div>${markers}</div></div>`;
    }
    const yearHead = YEARS.map((g) => `<span style="grid-column:span ${g.months.length}">${g.year} 年</span>`).join("");
    const monthHead = months.map((m) => `<span>${Number(m.slice(5))} 月</span>`).join("");
    const acc = acceptanceStats(refs);
    const delayed = refs.filter((r) => r.node.status === "delayed").length;
    return `${viewhead("战略全景", "左侧任务、右侧十六个月；点节点打开详情弹窗", `<span class="wf-kv">任务 <b>${items.length}</b></span><span class="wf-kv">节点 <b>${refs.length}</b></span><span class="wf-kv key">验收 <b>${acc.done}/${acc.total}</b></span><span class="wf-kv">延期 <b>${delayed}</b></span>${keywordTag()}`)}
      ${items.length ? `<div class="r-gantt-panel wf-panel"><div class="r-gantt-scroll"><div class="r-gantt-inner"><div class="r-gantt-head"><div class="r-gantt-taskhead">重点任务 / 节点</div><div class="r-gantt-months"><div class="r-gantt-years">${yearHead}</div><div class="r-gantt-monthrow">${monthHead}</div></div></div>${body}</div></div></div>` : empty()}
      ${pager(items.length, ui.pages.gantt, PAGE.gantt)}`;
  }
  function catTaskCount(catId) { return data.tasks.filter((t) => t.categoryId === catId).length; }
  function catNodeCount(catId) { return data.tasks.filter((t) => t.categoryId === catId).reduce((n, t) => n + t.nodes.length, 0); }

  // -------------------------------------------------------------------------
  // R05 责任矩阵
  // -------------------------------------------------------------------------
  function matrixView() {
    const refs = filteredRefs();
    const rowsOwners = ui.owner === "all" ? owners : [ownerMap[ui.owner]].filter(Boolean);
    const matrix = rowsOwners.map((owner) => {
      const cells = months.map((month, mi) => {
        const entries = refs.filter(({ node }) => node.due === month && node.owners.some((o) => short(o) === owner.short));
        const primary = entries.filter(({ node }) => short(node.owners[0]) === owner.short).length;
        return { month, mi, entries, primary, coop: entries.length - primary, total: entries.length };
      });
      const rowTotal = cells.reduce((n, c) => n + c.total, 0);
      return { owner, cells, rowTotal };
    });
    let selected = ui.cell && matrix.some((r) => r.owner.short === ui.cell.owner)
      ? matrix.find((r) => r.owner.short === ui.cell.owner).cells.find((c) => c.month === ui.cell.month)
      : null;
    if (!selected || selected.total === 0) {
      let first = null;
      for (const r of matrix) { const c = r.cells.find((x) => x.total > 0); if (c) { first = { owner: r.owner.short, month: c.month }; break; } }
      if (first) { ui.cell = first; selected = matrix.find((r) => r.owner.short === first.owner).cells.find((c) => c.month === first.month); }
      else { ui.cell = null; selected = null; }
    }
    const acc = acceptanceStats(refs);
    const assignments = refs.reduce((n, { node }) => n + node.owners.filter((o) => ui.owner === "all" || short(o) === ui.owner).length, 0);
    const monthCellsHead = months.map((m) => `<th>${Number(m.slice(5))}</th>`).join("");
    const yearCells = YEARS.map((g) => `<th colspan="${g.months.length}">${g.year} 年</th>`).join("");
    const monthTotals = months.map((month) => matrix.reduce((n, row) => n + row.cells.find((c) => c.month === month).total, 0));
    const matrixRows = matrix.map((row) => {
      const cells = row.cells.map((cell) => {
        const isSelected = ui.cell && ui.cell.owner === row.owner.short && ui.cell.month === cell.month;
        if (!cell.total) return `<td class="r05-celltd is-empty"><span class="r05-zero">·</span></td>`;
        const level = Math.min(4, cell.total);
        return `<td class="r05-celltd lvl-${level} ${isSelected ? "is-selected" : ""}"><button type="button" class="r05-cellbtn" data-r05-cell="1" data-r05-owner="${esc(row.owner.short)}" data-r05-month="${cell.month}" title="${esc(row.owner.short)} · ${GW.monthLabel(cell.month, "cn")} · ${cell.total} 个节点"><b>${cell.total}</b><small>主 ${cell.primary} / 协 ${cell.coop}</small></button></td>`;
      }).join("");
      return `<tr><th class="r05-owner" scope="row"><span class="r05-owner-id"><span class="r05-mono">${esc(row.owner.short.slice(-1))}</span><span><b>${esc(row.owner.short)}</b><small>${esc(row.owner.role)}</small></span></span><span class="r05-owner-total">${row.rowTotal} 人次</span></th>${cells}</tr>`;
    }).join("");
    const side = selected && ui.cell ? matrixSide(selected, ui.cell.owner) : "";
    return `${viewhead("责任矩阵", "按责任人 × 到期月份聚合节点；颜色越深，当月投入越多", `<span class="wf-kv">节点 <b>${refs.length}</b></span><span class="wf-kv">人次 <b>${assignments}</b></span><span class="wf-kv key">验收 <b>${acc.done}/${acc.total}</b></span>${keywordTag()}`)}
      ${refs.length && matrix.length ? `<div class="r05-layout"><div class="r05-matrix-panel wf-panel"><div class="r05-scroll wf-scroll"><table class="r05-table"><colgroup><col style="width:156px">${months.map(() => '<col>').join("")}</colgroup><thead><tr><th rowspan="2" class="r05-headowner">责任人 / 月份</th>${yearCells}</tr><tr>${monthCellsHead}</tr></thead><tbody>${matrixRows}</tbody><tfoot><tr><th class="r05-totlabel" scope="row">当月人次</th>${monthTotals.map((v) => `<td class="r05-totalcell">${v}</td>`).join("")}</tr></tfoot></table></div><div class="r05-legend"><span><i class="r05-leg lvl-1"></i>1</span><span><i class="r05-leg lvl-2"></i>2</span><span><i class="r05-leg lvl-3"></i>3</span><span><i class="r05-leg lvl-4"></i>4+</span><em>数字为当月节点数，小字为主责 / 协作</em></div></div>${side}</div>` : empty()}
      `;
  }
  function matrixSide(cell, ownerShort) {
    const owner = ownerMap[ownerShort];
    const list = cell.entries.slice().sort((a, b) => a.task.code.localeCompare(b.task.code, "zh-CN", { numeric: true }) || a.node.index - b.node.index).map(({ node, task, category }) => {
      const isPrimary = short(node.owners[0]) === ownerShort;
      return `<button type="button" class="r05-side-item" data-open-node="${node.id}"><span class="r05-side-top"><span class="cate-sq" style="--c:${category.color}"></span><span>${esc(task.code)}</span><em>${isPrimary ? "主责" : "协作"}</em>${GW.statusChip("road", node.status)}</span><b>${esc(node.name)}</b><small>${esc(task.name)}</small></button>`;
    }).join("");
    return `<aside class="r05-side wf-panel"><div class="r05-side-head"><div class="r05-side-id"><span class="r05-mono">${esc(owner.short.slice(-1))}</span><div><b>${esc(owner.short)}</b><small>${esc(owner.role)}</small></div></div><div class="r05-side-stat"><b>${GW.monthLabel(cell.month, "cn")}</b><span>${cell.total} 个节点 · 主 ${cell.primary} / 协 ${cell.coop}</span></div></div><div class="r05-side-list wf-scroll">${list}</div><div class="r05-side-foot">${ico("info", 13)}<span>点任意节点查看成果、验收与责任单位</span></div></aside>`;
  }

  // -------------------------------------------------------------------------
  // R07 推进看板
  // -------------------------------------------------------------------------
  function kanbanView() {
    const refs = filteredRefs();
    const acc = acceptanceStats(refs);
    const cols = [
      { id: "todo", label: "未开始", hint: "尚未启动，等待排期", cls: "st-todo" },
      { id: "doing", label: "进行中", hint: "正在推进，验收部分达成", cls: "st-doing" },
      { id: "done", label: "已完成", hint: "验收条目全部达成", cls: "st-done" },
      { id: "delayed", label: "已延期", hint: "过了节点月仍未闭环", cls: "st-delayed" }
    ];
    const colsHtml = cols.map((col) => {
      const all = refs.filter((r) => r.node.status === col.id).sort(compareNodes);
      const expanded = !!ui.expandedColumns[col.id];
      const shown = expanded ? all : all.slice(0, COLUMN_PREVIEW);
      const cards = shown.map(({ node, task, category }) => {
        const p = GW.progress(node.acceptance);
        return `<article class="r07-card" data-open-node="${node.id}" tabindex="0" role="button" aria-label="打开节点：${esc(node.name)}"><div class="r07-card-top"><span class="cate-sq" style="--c:${category.color}"></span><span class="r07-cat">${esc(category.short)}</span><span class="r07-code">${esc(task.code)}.${node.index}</span><span class="r07-due">${GW.monthLabel(node.due, "dot")}</span></div><h3>${esc(node.name)}</h3><p class="r07-task" title="${esc(task.name)}">${esc(task.name)}</p><div class="r07-progress"><span class="wf-progress"><i style="width:${p.pct}%"></i></span><span>验收 ${p.done}/${p.total}</span></div><div class="r07-foot"><span>${esc(node.owners.map(short).join("、"))}</span><span class="r07-units" title="${esc(node.units.join(" / "))}">${esc(node.units[0])}${node.units.length > 1 ? " +" + (node.units.length - 1) : ""}</span></div></article>`;
      }).join("");
      const more = all.length > COLUMN_PREVIEW ? `<button type="button" class="r07-more" data-board-more="${col.id}">${expanded ? "收起" : `展开其余 ${all.length - COLUMN_PREVIEW} 项`}${ico(expanded ? "chevron-up" : "chevron-down", 13)}</button>` : "";
      return `<section class="r07-col"><header class="r07-col-head"><div><span class="r07-colsq ${col.cls}"></span><h2>${col.label}</h2><b>${all.length}</b></div><p>${col.hint}</p></header><div class="r07-cards">${cards || `<div class="r07-empty">${ico("circle", 20)}<span>当前筛选下没有${col.label}节点</span></div>`}</div>${more}</section>`;
    }).join("");
    return `${viewhead("推进看板", "四列状态过节点；每列先展示前四项，其余按需展开", `<span class="wf-kv">节点 <b>${refs.length}</b></span><span class="wf-kv key">验收 <b>${acc.done}/${acc.total} · ${acc.pct}%</b></span>${keywordTag()}`)}
      <div class="r07-board">${colsHtml}</div>`;
  }

  // -------------------------------------------------------------------------
  // R10 可编辑网格
  // -------------------------------------------------------------------------
  function gridView() {
    const refs = filteredRefs();
    const byTask = new Map();
    for (const ref of refs) {
      if (!byTask.has(ref.task.id)) byTask.set(ref.task.id, { task: ref.task, category: ref.category, nodes: [] });
      byTask.get(ref.task.id).nodes.push(ref.node);
    }
    const taskItems = Array.from(byTask.values());
    const info = pageInfo(taskItems.length, ui.pages.grid, PAGE.grid);
    ui.pages.grid = info.page;
    const pageTasks = taskItems.slice((info.page - 1) * PAGE.grid, info.page * PAGE.grid);
    const acc = acceptanceStats(refs);
    const catSummary = new Map();
    for (const item of taskItems) {
      let s = catSummary.get(item.category.id);
      if (!s) { s = { tasks: 0, nodes: 0, c: item.category }; catSummary.set(item.category.id, s); }
      s.tasks += 1; s.nodes += item.nodes.length;
    }
    let rows = "";
    let lastCat = null;
    for (const item of pageTasks) {
      const { task, category, nodes } = item;
      if (category.id !== lastCat) {
        lastCat = category.id;
        const s = catSummary.get(category.id);
        rows += `<tr class="r-grid-catrow"><td colspan="5"><span class="cate-sq" style="--c:${category.color}"></span><b>${esc(category.name)}</b><em>${s.tasks} 项任务 / ${s.nodes} 个节点</em><i></i><small>验收 ${acceptanceStats(refs.filter((r) => r.category.id === category.id)).done}/${acceptanceStats(refs.filter((r) => r.category.id === category.id)).total}</small></td></tr>`;
      }
      const p = taskProgress(task);
      nodes.forEach((node, ni) => {
        const np = GW.progress(node.acceptance);
        const checks = node.acceptance.map((item2, i) => `<div class="r-grid-check ${item2.done ? "is-done" : ""}"><label class="r-grid-checklist"><input type="checkbox" data-r-check="${node.id}" data-r-ri="${i}" ${item2.done ? "checked" : ""} ${ui.editing ? "" : "disabled"}><span class="r-grid-box">${ico("check", 11)}</span></label>${ui.editing ? `<span class="r-grid-acc-text r-grid-editable" contenteditable="true" spellcheck="false" data-r-edit data-node-id="${node.id}" data-r-field="accept" data-ri="${i}">${esc(item2.text)}</span>` : `<span class="r-grid-acc-text" title="${esc(item2.text)}">${esc(item2.text)}</span>`}</div>`).join("");
        rows += `<tr class="r-grid-row" data-open-node="${node.id}">${ni === 0 ? `<th class="r-grid-task" rowspan="${nodes.length}" scope="row"><div class="r-grid-tasktop"><span class="r-gantt-code">${esc(task.code)}</span><span class="md-tag ${task.priority === "重点" ? "accent" : ""}">${esc(task.priority)}</span></div><h3>${esc(task.name)}</h3><div class="r-grid-taskmeta"><span>${esc(category.short)} · 验收 ${p.done}/${p.total}</span></div><div class="wf-progress"><i style="width:${p.pct}%"></i></div></th>` : ""}
          <td class="r-grid-nodecell"><div class="r-grid-nodetop"><span class="r-grid-nodecode">${esc(task.code)}.${node.index}</span><span class="r-grid-due">${GW.monthLabel(node.due, "dot")}</span>${GW.statusChip("road", node.status)}</div><div class="r-grid-nodename">${rEd(node.id, node.name, "name")}</div></td>
          <td class="r-grid-deliver"><div class="r-grid-deliver-text">${rEd(node.id, node.deliverable, "deliverable")}</div></td>
          <td class="r-grid-accept"><div class="r-grid-checks">${checks}</div></td>
          <td class="r-grid-owner"><div class="r-grid-units">${node.units.map((u) => `<span>${esc(u)}</span>`).join("")}</div><div class="r-grid-owners">${node.owners.map((o) => `<span>${esc(short(o))}</span>`).join("")}<em>验收 ${np.done}/${np.total}</em></div></td>
        </tr>`;
      });
    }
    return `${viewhead("可编辑网格", "按任务分页；格内改文字、勾验收，点行打开节点详情", `<div class="r-density" role="group" aria-label="表格密度"><button type="button" data-grid-density="compact" class="${ui.density === "compact" ? "is-active" : ""}">紧凑</button><button type="button" data-grid-density="comfortable" class="${ui.density === "comfortable" ? "is-active" : ""}">舒展</button></div><span class="wf-kv">任务 <b>${taskItems.length}</b></span><span class="wf-kv">节点 <b>${refs.length}</b></span><span class="wf-kv key">验收 <b>${acc.done}/${acc.total}</b></span>${keywordTag()}`)}
      ${taskItems.length ? `<div class="r-grid-panel wf-panel ${ui.density === "comfortable" ? "is-comfortable" : "is-compact"}"><div class="r-grid-scroll wf-scroll"><table class="r-grid-table"><colgroup><col style="width:18%"><col style="width:21%"><col style="width:18%"><col style="width:24%"><col style="width:19%"></colgroup><thead><tr><th>重点任务</th><th>节点 / 时间</th><th>成果形式</th><th>验收标准</th><th>责任单位 / 责任人</th></tr></thead><tbody>${rows}</tbody></table></div></div>` : empty()}
      ${pager(taskItems.length, ui.pages.grid, PAGE.grid)}`;
  }
  function rEd(nodeId, text, field, ri = null) {
    if (!ui.editing) return `<span>${esc(text)}</span>`;
    return `<span class="r-grid-editable" contenteditable="true" spellcheck="false" data-r-edit data-node-id="${nodeId}" data-r-field="${field}" ${ri === null ? "" : `data-ri="${ri}"`}>${esc(text)}</span>`;
  }

  // -------------------------------------------------------------------------
  // Node modal
  // -------------------------------------------------------------------------
  function nodeModalHTML() {
    const ref = ui.nodeModal ? nodeById(ui.nodeModal) : null;
    if (!ref) return "";
    const { node, task, category } = ref;
    const p = GW.progress(node.acceptance);
    const edit = ui.editing;
    const statusControl = GW.statusChip("road", node.status, "label");
    const checks = node.acceptance.map((item, i) => {
      const text = edit
        ? `<input class="md-input wf-check-input" data-r-input data-node-id="${node.id}" data-r-field="accept" data-ri="${i}" value="${esc(item.text)}">`
        : `<span class="wf-check-text">${esc(item.text)}</span>`;
      return `<div class="wf-checkrow ${item.done ? "is-done" : ""}"><label class="wf-check-toggle"><input type="checkbox" data-r-check="${node.id}" data-r-ri="${i}" ${item.done ? "checked" : ""} ${edit ? "" : "disabled"}><span class="wf-checkbox">${ico("check", 12)}</span></label>${text}</div>`;
    }).join("");
    const nameField = edit
      ? `<input class="md-input" data-r-input data-node-id="${node.id}" data-r-field="name" value="${esc(node.name)}">`
      : `<p class="md-readtext">${esc(node.name)}</p>`;
    const dueField = edit
      ? `<input class="md-input" type="month" data-r-due="${node.id}" value="${node.due}" aria-label="到期月份">`
      : `<p class="md-readtext">${GW.monthLabel(node.due, "cn")}</p>`;
    const deliverable = edit
      ? `<textarea class="md-textarea" data-r-input data-node-id="${node.id}" data-r-field="deliverable">${esc(node.deliverable)}</textarea>`
      : `<p class="md-readtext">${esc(node.deliverable)}</p>`;
    return `<div class="wf-modal-layer" data-close-node-backdrop>
      <section class="wf-modal is-node" role="dialog" aria-modal="true" aria-labelledby="roadmapModalTitle" tabindex="-1">
        <div class="wf-modal-head"><div><div class="wf-modal-kicker"><span class="cate-sq" style="--c:${category.color}"></span>${esc(category.name)} · ${esc(task.code)} ${esc(task.name)}</div><h2 class="wf-modal-title" id="roadmapModalTitle">${edit ? "编辑节点" : esc(node.name)}</h2></div><button type="button" class="md-btn icon-only ghost wf-modal-close" data-close-node-modal aria-label="关闭节点详情">${ico("x", 17)}</button></div>
        <div class="wf-modal-body">
          <div class="wf-meta-row">${statusControl}<span>${GW.monthLabel(node.due, "cn")}</span><span class="sep"></span><span class="md-tag ${node.priority === "关键" ? "accent" : ""}">${esc(node.priority || "常规")}节点</span><span class="md-tag">节点 ${node.index} / ${task.nodes.length}</span></div>
          <div class="wf-modal-field"><div class="wf-modal-label">验收达成 <em>${p.done} / ${p.total} 条</em></div><div class="wf-progress-line"><span class="wf-progress"><i style="width:${p.pct}%"></i></span><b>${p.pct}%</b><span>状态由验收与到期月份自动推导</span></div></div>
          <div class="wf-modal-cols">
            <div class="wf-modal-field"><div class="wf-modal-label">节点任务</div>${nameField}</div>
            <div class="wf-modal-field"><div class="wf-modal-label">时间节点</div>${dueField}</div>
          </div>
          <div class="wf-modal-field"><div class="wf-modal-label">成果形式</div>${deliverable}</div>
          <div class="wf-modal-field"><div class="wf-modal-label">验收标准 <em>${p.total} 条</em></div>${checks}${edit ? `<button type="button" class="md-btn r-add-accept" data-r-add="${node.id}">${ico("plus", 14)}添加验收标准</button>` : ""}</div>
          <div class="wf-modal-field"><div class="wf-modal-label">责任单位 / 责任人</div><div class="wf-meta-row" style="margin-bottom:0">${ownerPill(ownerMap[short(node.owners[0])] || { short: short(node.owners[0]) })}${node.owners.slice(1).map((o) => ownerPill(ownerMap[short(o)] || { short: short(o) })).join("")}<span class="sep"></span>${node.units.map((u) => `<span class="md-tag">${esc(u)}</span>`).join("")}</div></div>
        </div>
        <div class="wf-modal-foot">${edit ? `<span class="wf-modal-foot-note">${ico("save", 14)}勾选或改月份后状态自动重算，修改自动保存</span>` : `<span class="wf-modal-foot-note">${ico("info", 14)}只读；状态由验收推导</span>`}<div class="wf-modal-actions"><button type="button" class="md-btn ${edit ? "primary" : ""}" data-close-node-modal>${edit ? "完成" : "关闭"}</button>${edit ? "" : `<button type="button" class="md-btn primary" data-edit-node>${ico("edit", 14)}编辑节点</button>`}</div></div>
      </section>
    </div>`;
  }

  // -------------------------------------------------------------------------
  // Shell
  // -------------------------------------------------------------------------
  function viewHTML() {
    if (ui.view === "gantt") return ganttView();
    if (ui.view === "matrix") return matrixView();
    if (ui.view === "kanban") return kanbanView();
    return gridView();
  }
  function shellHTML() {
    const left = ui.editing
      ? `<i></i>编辑中 · 修改自动写入本机草稿${ui.lastSaved ? `（${esc(ui.lastSaved)}）` : ""}`
      : (ui.lastSaved ? `<i></i>草稿已从本机读取 · ${esc(ui.lastSaved)}` : `<i></i>就绪 · 当前为规模演示数据，草稿仅存在本机浏览器`);
    return `${topbar()}${docline()}${tabs()}${filterbar()}<main class="wf-view ${ui.editing ? "wf-editing" : ""}" id="wfView">${viewHTML()}</main><div class="wf-statusbar"><span class="wf-status-left ${ui.editing ? "is-editing" : ""}">${left}</span><span class="wf-status-right"><span>${esc(data.meta.scaleLabel)}</span><span><b>${data.categories.length}</b> 个类别 / <b>${data.tasks.length}</b> 项任务 / <b>${data.tasks.reduce((n, t) => n + t.nodes.length, 0)}</b> 个节点</span></span></div>`;
  }
  function render() {
    app.innerHTML = shellHTML();
    overlay.innerHTML = nodeModalHTML();
    const modal = overlay.querySelector(".wf-modal");
    if (modal) app.setAttribute("inert", ""); else app.removeAttribute("inert");
    document.body.classList.toggle("has-modal", !!modal);
    const modalKey = ui.nodeModal ? `${ui.nodeModal}:${ui.editing ? "edit" : "view"}` : "";
    if (modal && modalKey !== modalFocusKey) GW.focusModal(modal);
    modalFocusKey = modal ? modalKey : "";
    paintSave();
  }
  function paintSave() {
    const left = app.querySelector(".wf-status-left");
    if (!left) return;
    left.classList.toggle("is-editing", ui.editing);
    const text = ui.editing
      ? `编辑中 · 修改自动写入本机草稿${ui.lastSaved ? `（${ui.lastSaved}）` : ""}`
      : (ui.lastSaved ? `草稿已从本机读取 · ${ui.lastSaved}` : "就绪 · 当前为规模演示数据，草稿仅存在本机浏览器");
    left.innerHTML = `<i></i>${esc(text)}`;
  }
  function saveNow() {
    const ok = GW.writeStorage(STORE, data);
    const d = new Date();
    ui.lastSaved = `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
    if (!ok) GW.toast("浏览器未允许保存草稿，当前修改仅在本页有效");
    paintSave();
  }
  function saveSoon() {
    if (saveTimer) window.clearTimeout(saveTimer);
    saveTimer = window.setTimeout(() => { saveTimer = null; saveNow(); }, 220);
  }
  function closeModal() {
    if (!ui.nodeModal) return;
    ui.nodeModal = null;
    render();
  }
  function setView(view) {
    if (!VIEWS.some((v) => v.id === view) || view === ui.view) return;
    ui.view = view;
    ui.nodeModal = null;
    history.replaceState(null, "", `${window.location.pathname}${window.location.search}#${view}`);
    render();
  }
  function changeFilter(patch) {
    Object.assign(ui, patch);
    ui.pages = { gantt: 1, grid: 1 };
    ui.nodeModal = null;
    ui.expandedColumns = {};
    render();
  }
  function applySearch() {
    const input = app.querySelector("[data-search-input]");
    if (!input) return;
    changeFilter({ keyword: input.value.trim() });
  }
  function exportCurrent() {
    const refs = filteredRefs();
    if (!refs.length) { GW.toast("当前筛选下没有可导出的节点"); return; }
    const rows = [["类别", "任务编号", "任务名称", "节点序号", "节点任务", "到期月", "节点状态", "验收达成", "验收总数", "成果形式", "责任单位", "责任人", "验收标准"]];
    for (const { node, task, category } of refs) {
      rows.push([category.name, task.code, task.name, `${task.code}.${node.index}`, node.name, node.due, GW.roadStatus[node.status] ? GW.roadStatus[node.status].label : node.status, node.done, node.acceptance.length, node.deliverable, node.units.join(" / "), node.owners.join(" / "), node.acceptance.map((item) => item.text).join("\n")]);
    }
    GW.downloadCSV(`年度重点工作路线图_${refs.length}个节点_${data.meta.referenceMonth}.csv`, rows);
    GW.toast(`已导出 ${refs.length} 个节点的 CSV`);
  }
  function nodeFieldInput(el) {
    const ref = nodeById(el.dataset.nodeId);
    if (!ref) return;
    const field = el.dataset.rField;
    const value = el.value !== undefined ? el.value : GW.plainText(el);
    if (field === "name") ref.node.name = value;
    else if (field === "deliverable") ref.node.deliverable = value;
    else if (field === "accept") {
      const item = ref.node.acceptance[Number(el.dataset.ri)];
      if (item) item.text = value;
    }
    saveSoon();
  }
  function handleClick(event) {
    const target = event.target;
    if (target.classList && target.classList.contains("wf-modal-layer")) { closeModal(); return; }
    if (target.closest("[data-close-node-modal]")) { closeModal(); return; }
    if (target.closest("[data-edit-toggle]")) {
      const next = !ui.editing;
      ui.editing = next;
      if (!next) ui.nodeModal = null;
      render();
      return;
    }
    if (target.closest("[data-edit-node]")) { ui.editing = true; render(); return; }
    if (target.closest("[data-export]")) { exportCurrent(); return; }
    const viewBtn = target.closest("[data-view]");
    if (viewBtn) { setView(viewBtn.dataset.view); return; }
    const catBtn = target.closest("[data-r-category]");
    if (catBtn) { changeFilter({ category: catBtn.dataset.rCategory }); return; }
    if (target.closest("[data-search-go]")) { applySearch(); return; }
    if (target.closest("[data-search-clear]")) { changeFilter({ keyword: "" }); return; }
    if (target.closest("[data-clear-filters]")) { changeFilter({ category: "all", owner: "all", status: "all", keyword: "" }); return; }
    if (target.closest("[data-page-prev]") || target.closest("[data-page-next]")) {
      const dir = target.closest("[data-page-next]") ? 1 : -1;
      const refs = filteredRefs();
      let total;
      if (ui.view === "gantt") {
        const set = new Set(refs.map((r) => r.task.id)); total = set.size;
      } else if (ui.view === "grid") {
        const set = new Set(refs.map((r) => r.task.id)); total = set.size;
      } else return;
      const size = PAGE[ui.view];
      const max = Math.max(1, Math.ceil(total / size));
      ui.pages[ui.view] = Math.min(max, Math.max(1, (ui.pages[ui.view] || 1) + dir));
      render();
      return;
    }
    const addBtn = target.closest("[data-r-add]");
    if (addBtn) {
      const ref = nodeById(addBtn.dataset.rAdd);
      if (ref) {
        ref.node.acceptance.push({ text: "新增验收标准", done: false });
        recalc(ref.node);
        saveNow(); render();
      }
      return;
    }
    const densityBtn = target.closest("[data-grid-density]");
    if (densityBtn) { ui.density = densityBtn.dataset.gridDensity; render(); return; }
    const expandBtn = target.closest("[data-board-more]");
    if (expandBtn) { const k = expandBtn.dataset.boardMore; ui.expandedColumns[k] = !ui.expandedColumns[k]; render(); return; }
    const cellBtn = target.closest("[data-r05-cell]");
    if (cellBtn) { ui.cell = { owner: cellBtn.dataset.r05Owner, month: cellBtn.dataset.r05Month }; render(); return; }
    if (target.closest("input, textarea, select, label, a, [contenteditable='true']")) return;
    const open = target.closest("[data-open-node]");
    if (open) { ui.nodeModal = open.dataset.openNode; render(); return; }
  }
  function handleChange(event) {
    const t = event.target;
    if (t.matches("[data-r-filter-owner]")) { changeFilter({ owner: t.value }); return; }
    if (t.matches("[data-r-filter-status]")) { changeFilter({ status: t.value }); return; }
    if (t.matches("[data-r-check]")) {
      const ref = nodeById(t.dataset.rCheck);
      if (!ref) return;
      const item = ref.node.acceptance[Number(t.dataset.rRi)];
      if (item) {
        item.done = t.checked;
        recalc(ref.node);
        saveNow(); render();
      }
      return;
    }
    if (t.matches("[data-r-due]")) {
      const ref = nodeById(t.dataset.rDue);
      if (!ref || !/^\d{4}-\d{2}$/.test(t.value)) return;
      if (!months.includes(t.value)) { GW.toast("到期月份超出 2026.03—2027.06 范围"); render(); return; }
      ref.node.due = t.value;
      recalc(ref.node);
      saveNow(); render();
    }
  }
  function handleInput(event) {
    const t = event.target;
    if (!t.matches) return;
    if (t.matches("[data-r-input]") || t.matches("[data-r-edit]")) nodeFieldInput(t);
  }
  function handleKeydown(event) {
    const modal = overlay.querySelector(".wf-modal");
    if (GW.trapFocus(event, modal)) return;
    if (event.key === "Escape") { closeModal(); return; }
    if (event.key === "Enter" && event.target.matches && event.target.matches("[data-search-input]")) { event.preventDefault(); applySearch(); }
    if (event.key === "Enter" && event.target.matches && event.target.matches("[data-r-edit]")) { event.preventDefault(); event.target.blur(); }
  }
  document.addEventListener("keydown", (event) => {
    const modal = overlay.querySelector(".wf-modal");
    if (GW.trapFocus(event, modal)) return;
    if (event.key === "Escape") closeModal();
  });
  function bind() {
    app.onclick = overlay.onclick = handleClick;
    app.onchange = overlay.onchange = handleChange;
    app.oninput = overlay.oninput = handleInput;
    app.onkeydown = overlay.onkeydown = handleKeydown;
  }
  bind();
  render();
})();
