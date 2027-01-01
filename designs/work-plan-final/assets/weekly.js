/* 周工作计划工作台：四个视图共享 MDEX 外壳、筛选上下文、任务弹窗与草稿。 */
(function () {
  "use strict";
  const GW = window.GW;
  const ico = GW.icon;
  const esc = GW.esc;
  const DATA = window.GW_FINAL.weekly;
  const STORE = "gw-work-plan-final:v1:weekly";
  const W = DATA;
  const VIEWS = [
    { id: "chain", label: "推进链", icon: "flow", desc: "把本周计划、执行情况与下周承接串成一条线" },
    { id: "matrix", label: "周棋盘", icon: "columns", desc: "按周横向对比，点格在下方托盘展开双周内容" },
    { id: "taskbook", label: "任务册", icon: "book", desc: "左侧索引全部任务，右侧一次展开一项任务的七周记录" },
    { id: "owner", label: "责任人", icon: "users", desc: "先看每个人的任务负荷与异常，再进入具体任务" }
  ];
  const PAGE_SIZE = { chain: 6, matrix: 6, taskbook: 15, owner: 6 };
  const STATUS_ORDER = { lag: 0, watch: 1, normal: 2, none: 3 };
  const app = document.getElementById("app");
  const overlay = document.getElementById("overlay");
  const initial = GW.clone(DATA);
  let data = GW.readStorage(STORE, initial);
  const ownerMap = Object.fromEntries(data.owners.map((o) => [o.short, o]));
  const groupMap = Object.fromEntries(data.groups.map((g) => [g.id, g]));

  function hashView() {
    const h = (window.location.hash || "").replace(/^#/, "");
    return VIEWS.some((v) => v.id === h) ? h : "chain";
  }
  const ui = {
    view: hashView(),
    week: data.meta.referenceWeek,
    group: "all",
    owner: "all",
    status: "all",
    keyword: "",
    editing: false,
    modalTask: null,
    pages: { chain: 1, matrix: 1, taskbook: 1, owner: 1 },
    matrixTask: null,
    bookTask: null,
    expandedColumns: {},
    lastSaved: ""
  };
  let saveTimer = null;
  let modalFocusKey = "";

  const viewDef = (id) => VIEWS.find((v) => v.id === id) || VIEWS[0];
  const groupOf = (task) => groupMap[task.groupId] || { name: "", color: "#216B45" };
  const ownerOf = (task) => task.owners.map((o) => ownerMap[GW.shortOwner(o)] || { short: GW.shortOwner(o), full: o, role: "" });
  const entryOf = (task, week = ui.week) => task.entries[week] || { plan: "", exec: "", status: "none" };
  function nextWeekOf(week) {
    const i = GW.weekIndex(data, week);
    return i >= 0 && i < data.weeks.length - 1 ? data.weeks[i + 1] : null;
  }
  function nextPlanOf(task, week) {
    const n = nextWeekOf(week);
    return n ? entryOf(task, n.start).plan : "";
  }
  function statusCounts(tasks) {
    const out = { normal: 0, watch: 0, lag: 0, none: 0 };
    for (const t of tasks) out[entryOf(t).status] += 1;
    return out;
  }
  function keywordMatch(task, q) {
    const e = entryOf(task);
    return [task.code, task.name, task.source, task.issue || "", task.owners.join(" "), e.plan, e.exec].join(" ").toLowerCase().includes(q);
  }
  function filterTasks(opts = {}) {
    const q = ui.keyword.toLowerCase();
    return data.tasks.filter((t) => {
      if (ui.group !== "all" && t.groupId !== ui.group) return false;
      if (!opts.ignoreOwner && ui.owner !== "all" && !t.owners.some((o) => GW.shortOwner(o) === ui.owner)) return false;
      if (!opts.ignoreStatus && ui.status !== "all" && entryOf(t).status !== ui.status) return false;
      if (!opts.ignoreKeyword && q && !keywordMatch(t, q)) return false;
      return true;
    });
  }
  function ownerCounts(baseTasks) {
    return data.owners.map((o) => ({ ...o, count: baseTasks.filter((t) => t.owners.some((f) => GW.shortOwner(f) === o.short)).length }));
  }
  function sortBySeverity(tasks) {
    return tasks.slice().sort((a, b) => {
      const sa = STATUS_ORDER[entryOf(a).status] ?? 3;
      const sb = STATUS_ORDER[entryOf(b).status] ?? 3;
      if (sa !== sb) return sa - sb;
      if (a.priority !== b.priority) return a.priority === "重点" ? -1 : 1;
      return a.code.localeCompare(b.code, "zh-CN", { numeric: true });
    });
  }
  function pagesOf(total, size) {
    return Math.max(1, Math.ceil(total / size));
  }
  function pagerInfo(total, page, size) {
    if (!total) return { from: 0, to: 0, pages: 1, page: 1, text: "共 0 项" };
    const pages = pagesOf(total, size);
    const p = Math.min(Math.max(1, page), pages);
    const from = (p - 1) * size + 1;
    const to = Math.min(total, p * size);
    return { from, to, pages, page: p, text: `第 ${from}–${to} 项，共 ${total} 项` };
  }
  function taskModalHTML() {
    const task = ui.modalTask ? GW.findTask(data, ui.modalTask) : null;
    if (!task) return "";
    const e = entryOf(task);
    const next = nextWeekOf(ui.week);
    const g = groupOf(task);
    const stMeta = GW.weeklyStatus[e.status];
    const edit = ui.editing;
    const field = (name, label, value, tag = "textarea", hint = "") => {
      if (!edit) return `<div class="wf-modal-field"><div class="wf-modal-label">${label}${hint ? `<em>${hint}</em>` : ""}</div><p class="md-readtext">${esc(value || "—")}</p></div>`;
      const control = tag === "input"
        ? `<input class="md-input" data-w-field="${name}" data-w-task="${task.id}" data-w-week="${ui.week}" value="${esc(value)}">`
        : `<textarea class="md-textarea" data-w-field="${name}" data-w-task="${task.id}" data-w-week="${ui.week}">${esc(value)}</textarea>`;
      return `<label class="md-form-field wf-modal-field"><span>${label}${hint ? `<em>${hint}</em>` : ""}</span>${control}</label>`;
    };
    const statusControl = edit
      ? `<label class="wf-select sm"><select data-w-status data-w-task="${task.id}" data-w-week="${ui.week}" aria-label="周状态">${["normal", "watch", "lag"].map((s) => `<option value="${s}" ${s === e.status ? "selected" : ""}>${GW.weeklyStatus[s].label}</option>`).join("")}</select>${ico("chevron-down", 13)}</label>`
      : GW.statusChip("week", e.status, "label");
    return `<div class="wf-modal-layer" data-close-modal-backdrop>
      <section class="wf-modal" role="dialog" aria-modal="true" aria-labelledby="weeklyModalTitle" tabindex="-1">
        <div class="wf-modal-head">
          <div><div class="wf-modal-kicker"><span class="cate-sq" style="--c:${g.color}"></span>${esc(task.code)} · ${esc(g.name)} · ${GW.getWeek(data, ui.week).label}</div><h2 class="wf-modal-title" id="weeklyModalTitle">${edit ? "编辑任务" : esc(task.name)}</h2></div>
          <button type="button" class="md-btn icon-only ghost wf-modal-close" data-close-modal aria-label="关闭任务详情">${ico("x", 17)}</button>
        </div>
        <div class="wf-modal-body">
          <div class="wf-meta-row">${ownerOf(task).map((o) => `<span class="wf-owner"><i>${esc(o.short.slice(-1))}</i>${esc(o.short)}</span>`).join("")}<span class="sep"></span><span>${esc(task.source)}</span><span class="md-tag ${task.priority === "重点" ? "accent" : ""}">${esc(task.priority)}</span>${statusControl}</div>
          ${edit ? field("name", "任务名称", task.name, "input") : ""}
          <div class="wf-modal-cols">${field("plan", "本周计划", e.plan)}${field("exec", "执行情况", e.exec)}</div>
          ${next ? field("next", `下周承接 · 第${next.isoWeek}周`, nextPlanOf(task, ui.week)) : `<div class="wf-modal-field"><div class="wf-modal-label">下周承接</div><p class="md-readtext muted">样例最后一周，无后续周次。</p></div>`}
          ${task.issue ? `<div class="wf-modal-field"><div class="wf-modal-label">关注提示</div><p class="md-readtext">${esc(task.issue)}</p></div>` : ""}
        </div>
        <div class="wf-modal-foot">
          ${edit ? `<span class="wf-modal-foot-note">${ico("save", 14)}修改会自动保存到本机草稿</span>` : `<span class="wf-modal-foot-note">${ico("eye", 14)}只读模式</span>`}
          <div class="wf-modal-actions">
            <button type="button" class="md-btn" data-open-taskbook="${task.id}">${ico("book", 14)}在任务册看七周</button>
            ${edit ? `<button type="button" class="md-btn primary" data-close-modal>完成</button>` : `<button type="button" class="md-btn primary" data-edit-this>${ico("edit", 14)}编辑此项</button>`}
          </div>
        </div>
      </section>
    </div>`;
  }

  function doclineHTML() {
    const counts = statusCounts(filterTasks());
    return `<div class="wf-docline">
      <div class="wf-doc-head">
        <div class="wf-doc-name">${esc(data.meta.title)}</div>
        <div class="wf-doc-meta"><span>${esc(data.meta.period)}</span><span class="sep"></span><span>${GW.getWeek(data, ui.week).label} · ${GW.getWeek(data, ui.week).range}</span><span class="sep"></span><span><b>${data.tasks.length}</b> 项任务 / <b>${data.groups.length}</b> 个组 / <b>${data.weeks.length}</b> 周</span><span class="sep"></span><span class="md-tag accent">${esc(data.meta.scaleLabel)}</span></div>
      </div>
      <div class="wf-actions">
        ${ui.editing ? `<span class="wf-edit-state"><i></i>编辑中</span>` : ""}
        <button type="button" class="md-btn ${ui.editing ? "primary" : ""}" data-edit-toggle>${ui.editing ? ico("check", 14) + "完成编辑" : ico("edit", 14) + "编辑"}</button>
        <button type="button" class="md-btn ghost" data-export title="导出当前周筛选结果（CSV）">${ico("download", 14)}导出</button>
      </div>
    </div>`;
  }
  function tabsHTML() {
    const tabs = VIEWS.map((v) => `<button type="button" class="wf-viewtab ${ui.view === v.id ? "is-active" : ""}" data-view="${v.id}" role="tab" aria-selected="${ui.view === v.id}">${ico(v.icon, 15)}${v.label}</button>`).join("");
    return `<div class="wf-viewtabs"><div class="wf-viewtab-set" role="tablist" aria-label="工作视图">${tabs}</div><div class="wf-scale"><i class="wf-sq"></i><b>规模演示</b> · ${data.groups.length} 组 × 15 项 · 共 ${data.tasks.length} 项 / ${data.weeks.length} 周</div></div>`;
  }
  function weekSelect(extra = "") {
    return `<label class="wf-select ${extra}"><select data-filter-week aria-label="选择周次">${data.weeks.map((w) => `<option value="${w.start}" ${w.start === ui.week ? "selected" : ""}>第${w.isoWeek}周 · ${w.range}</option>`).join("")}</select>${ico("chevron-down", 13)}</label>`;
  }
  function statusSelect() {
    const opts = [["all", "全部状态"], ["normal", "正常推进"], ["watch", "需要关注"], ["lag", "节点滞后"]];
    return `<label class="wf-select"><select data-filter-status aria-label="状态筛选">${opts.map(([v, l]) => `<option value="${v}" ${ui.status === v ? "selected" : ""}>${l}</option>`).join("")}</select>${ico("chevron-down", 13)}</label>`;
  }
  function ownerSelect() {
    const opts = [["all", "全部责任人"], ...data.owners.map((o) => [o.short, o.short])];
    return `<label class="wf-select"><select data-filter-owner aria-label="责任人筛选">${opts.map(([v, l]) => `<option value="${v}" ${ui.owner === v ? "selected" : ""}>${l}</option>`).join("")}</select>${ico("chevron-down", 13)}</label>`;
  }
  function searchBox() {
    return `<span class="wf-search">${ico("search", 14)}<input type="search" data-search-input value="${esc(ui.keyword)}" placeholder="任务、责任人、内容" aria-label="搜索任务"><span class="wf-search-clear ${ui.keyword ? "" : "hidden"}"><button type="button" data-search-clear aria-label="清除搜索">${ico("x", 13)}</button></span></span><button type="button" class="md-btn" data-search-go>查询</button>`;
  }
  function groupTabsHTML() {
    const total = data.tasks.length;
    const items = [`<button type="button" data-group-value="all" class="${ui.group === "all" ? "is-active" : ""}">全部 <em>${total}</em></button>`];
    for (const g of data.groups) {
      const count = data.tasks.filter((t) => t.groupId === g.id).length;
      items.push(`<button type="button" data-group-value="${g.id}" class="${ui.group === g.id ? "is-active" : ""}"><span class="cate-sq" style="--c:${g.color}"></span>${esc(g.name)} <em>${count}</em></button>`);
    }
    return `<div class="wf-groupbar" role="group" aria-label="按组筛选">${items.join("")}</div>`;
  }
  function keywordTag() {
    if (!ui.keyword) return "";
    return `<span class="wf-filter-tag">搜索：${esc(ui.keyword)}<button type="button" data-search-clear aria-label="清除搜索">${ico("x", 12)}</button></span>`;
  }
  function filterbarHTML() {
    if (ui.view === "owner") {
      return `<div class="wf-filterbar">${groupTabsHTML()}<span class="wf-spacer"></span>${weekSelect()}${statusSelect()}${searchBox()}</div>`;
    }
    return `<div class="wf-filterbar">${groupTabsHTML()}<span class="wf-spacer"></span>${weekSelect()}${statusSelect()}${ownerSelect()}${searchBox()}</div>`;
  }
  function viewheadHTML(title, desc, right = "") {
    return `<div class="wf-viewhead"><span class="wf-viewhead-title">${ico(viewDef(ui.view).icon, 15)}${title}</span><span class="wf-viewhead-desc">${desc}</span><span class="wf-viewhead-right">${right}</span></div>`;
  }
  function statusMetrics(tasks) {
    const c = statusCounts(tasks);
    return `<span class="wf-kv key">正常 <b>${c.normal}</b></span><span class="wf-kv">关注 <b>${c.watch}</b></span><span class="wf-kv">滞后 <b>${c.lag}</b></span>`;
  }
  function pagerHTML(total, page, size, extraClass = "") {
    const info = pagerInfo(total, page, size);
    return `<div class="wf-pager ${extraClass}"><span class="wf-pager-info">${info.text}</span><div class="wf-pager-controls"><button type="button" class="md-btn" data-page-prev ${info.page <= 1 ? "disabled" : ""}>${ico("chevron-left", 14)}上一页</button><span class="wf-page-num">${info.page} / ${info.pages}</span><button type="button" class="md-btn" data-page-next ${info.page >= info.pages ? "disabled" : ""}>下一页${ico("chevron-right", 14)}</button></div></div>`;
  }
  function emptyHTML(message) {
    return `<div class="wf-empty">${ico("search", 28)}<b>没有符合当前筛选条件的任务</b><p>${esc(message || "可以换一个组别、责任人，或清除搜索关键词再试。")}</p><button type="button" class="md-btn" data-clear-filters>清除筛选</button></div>`;
  }

  // -------------------------------------------------------------------------
  // W02 推进链
  // -------------------------------------------------------------------------
  function chainView() {
    const tasks = filterTasks();
    const size = PAGE_SIZE.chain;
    const info = pagerInfo(tasks.length, ui.pages.chain, size);
    ui.pages.chain = info.page;
    const pageTasks = tasks.slice((info.page - 1) * size, info.page * size);
    const next = nextWeekOf(ui.week);
    const rows = pageTasks.map((task) => {
      const e = entryOf(task);
      const g = groupOf(task);
      const editable = ui.editing;
      const stage = (field, value, cls) => editable
        ? `<div class="w-chain-stage ${cls}"><textarea class="wf-inline-area" data-w-field="${field}" data-w-task="${task.id}" data-w-week="${ui.week}" aria-label="${cls === "plan" ? "本周计划" : cls === "exec" ? "执行情况" : "下周承接"}">${esc(value)}</textarea></div>`
        : `<div class="w-chain-stage ${cls}"><div class="w-chain-read">${esc(value || "—")}</div></div>`;
      return `<article class="w-chain-row" data-open-task="${task.id}" tabindex="0" role="button" aria-label="打开任务：${esc(task.name)}">
        <div class="w-chain-id">
          <div class="w-chain-top"><span class="w-chain-code">${esc(task.code)}</span><span class="md-tag ${task.priority === "重点" ? "accent" : ""}">${esc(task.priority)}</span>${editable ? `<label class="wf-select sm"><select data-w-status data-w-task="${task.id}" data-w-week="${ui.week}" aria-label="周状态">${["normal", "watch", "lag"].map((s) => `<option value="${s}" ${s === e.status ? "selected" : ""}>${GW.weeklyStatus[s].label}</option>`).join("")}</select>${ico("chevron-down", 12)}</label>` : GW.statusChip("week", e.status)}</div>
          <div class="w-chain-name">${esc(task.name)}</div>
          <div class="w-chain-ownerline"><span class="cate-sq" style="--c:${g.color}"></span>${esc(g.name)}<span>·</span>${esc(ownerOf(task).map((o) => o.short).join("、"))}</div>
          <div class="w-chain-source">${esc(task.source)}</div>
        </div>
        ${stage("plan", e.plan, "plan")}
        <div class="w-chain-step" aria-hidden="true">${ico("chevron-right", 14)}</div>
        ${stage("exec", e.exec, "exec")}
        <div class="w-chain-step" aria-hidden="true">${ico("chevron-right", 14)}</div>
        ${next ? stage("next", nextPlanOf(task, ui.week), "next") : `<div class="w-chain-stage next"><span class="muted">样例最后一周，无后续承接。</span></div>`}
      </article>`;
    }).join("");
    return `${viewheadHTML("推进链", "本周计划 → 执行情况 → 下周承接，一屏把一项任务读完", `${statusMetrics(tasks)}<span class="wf-kv">共 <b>${tasks.length}</b> 项</span>${keywordTag()}`)}
      ${pageTasks.length ? `<div class="w-chain-panel"><div class="w-chain-headrow"><span>任务 / 责任人</span><span>本周计划</span><span></span><span>本周执行</span><span></span><span>${next ? "下周承接" : "后续周次"}</span></div><div class="w-chain-scroll">${rows}</div></div>` : emptyHTML()}
      ${pagerHTML(tasks.length, ui.pages.chain, size)}`;
  }

  // -------------------------------------------------------------------------
  // W05 周棋盘
  // -------------------------------------------------------------------------
  function matrixView() {
    let tasks = filterTasks();
    const size = PAGE_SIZE.matrix;
    let info = pagerInfo(tasks.length, ui.pages.matrix, size);
    ui.pages.matrix = info.page;
    let pageTasks = tasks.slice((info.page - 1) * size, info.page * size);
    if (!ui.matrixTask || !pageTasks.some((t) => t.id === ui.matrixTask)) ui.matrixTask = pageTasks[0] ? pageTasks[0].id : null;
    const trayTask = ui.matrixTask ? GW.findTask(data, ui.matrixTask) : null;
    const years = data.weeks.filter((w) => w.start.startsWith("2026")).length;
    const months = [5, 2];
    const head2 = data.weeks.map((w) => `<th class="${w.start === ui.week ? "is-current" : ""}" scope="col"><button type="button" data-week-pick="${w.start}"><b>第${w.isoWeek}周</b><small>${w.range}</small></button></th>`).join("");
    const rows = pageTasks.map((task) => {
      const g = groupOf(task);
      const e = entryOf(task);
      const cells = data.weeks.map((w) => {
        const cur = entryOf(task, w.start);
        const selected = task.id === ui.matrixTask && w.start === ui.week;
        return `<td class="w-m-cell ${cur.status === "watch" ? "has-warn" : ""} ${cur.status === "lag" ? "has-danger" : ""} ${w.start === ui.week ? "is-week" : ""}"><button type="button" class="w-m-cellbtn ${selected ? "is-selected" : ""}" data-cell-task="${task.id}" data-cell-week="${w.start}" title="${esc(cur.exec || cur.plan)}"><span class="w-m-state st-${cur.status}"><i></i>${GW.weeklyStatus[cur.status].short}</span><span class="w-m-text">${esc(cur.exec || cur.plan)}</span></button></td>`;
      }).join("");
      return `<tr><th class="w-m-task" scope="row"><div class="w-m-tasktop"><span class="w-m-code">${esc(task.code)}</span><span class="md-tag ${task.priority === "重点" ? "accent" : ""}">${esc(task.priority)}</span><span class="w-m-group"><i class="cate-sq" style="--c:${g.color}"></i>${esc(g.name)}</span></div><div class="w-m-taskname" title="${esc(task.name)}">${esc(task.name)}</div><div class="w-m-owner">${esc(ownerOf(task).map((o) => o.short).join(" / "))}</div></th>${cells}</tr>`;
    }).join("");
    const tray = trayTask ? matrixTray(trayTask) : "";
    return `${viewheadHTML("周棋盘", "按周横向对比，点格在下方托盘展开计划与执行", `${statusMetrics(tasks)}<span class="wf-kv">共 <b>${tasks.length}</b> 项</span>${keywordTag()}`)}
      ${pageTasks.length ? `<div class="w-matrix-panel"><div class="w-matrix-scroll"><table class="w-matrix-table"><colgroup><col style="width:25%">${data.weeks.map(() => '<col style="width:10.714%">').join("")}</colgroup>
        <thead><tr class="w-m-monthrow"><th rowspan="2" class="w-m-taskhead">任务 / 责任人</th><th colspan="5">2026 年 11 月</th><th colspan="2">12 月</th></tr><tr class="w-m-weekrow">${head2}</tr></thead><tbody>${rows}</tbody></table></div></div>${tray}` : emptyHTML()}
      ${pagerHTML(tasks.length, ui.pages.matrix, size)}`;
  }
  function matrixTray(task) {
    const e = entryOf(task);
    const next = nextWeekOf(ui.week);
    const g = groupOf(task);
    const field = (field, value) => ui.editing
      ? `<textarea class="wf-inline-area" data-w-field="${field}" data-w-task="${task.id}" data-w-week="${ui.week}">${esc(value || "")}</textarea>`
      : `<p class="md-readtext">${esc(value || "—")}</p>`;
    return `<div class="w-matrix-tray">
      <div class="w-matrix-tray-head"><span class="w-m-code">${esc(task.code)}</span><span class="cate-sq" style="--c:${g.color}"></span><strong>${esc(task.name)}</strong><span class="muted">${GW.getWeek(data, ui.week).label} · ${GW.getWeek(data, ui.week).range}</span>${ui.editing ? `<label class="wf-select sm"><select data-w-status data-w-task="${task.id}" data-w-week="${ui.week}" aria-label="周状态">${["normal", "watch", "lag"].map((s) => `<option value="${s}" ${s === e.status ? "selected" : ""}>${GW.weeklyStatus[s].label}</option>`).join("")}</select>${ico("chevron-down", 12)}</label>` : GW.statusChip("week", e.status, "label")}<span class="wf-spacer"></span><button type="button" class="md-btn sm" data-open-task="${task.id}">${ico("panel", 13)}任务详情</button></div>
      <div class="w-matrix-tray-grid"><div><span class="w-matrix-tray-label">本周计划</span>${field("plan", e.plan)}</div><div><span class="w-matrix-tray-label">执行情况</span>${field("exec", e.exec)}</div><div><span class="w-matrix-tray-label">${next ? `下周承接 · 第${next.isoWeek}周` : "后续周次"}</span>${next ? field("next", nextPlanOf(task, ui.week)) : `<p class="md-readtext muted">样例最后一周。</p>`}</div></div>
    </div>`;
  }

  // -------------------------------------------------------------------------
  // W06 任务册
  // -------------------------------------------------------------------------
  function taskbookView() {
    const tasks = filterTasks();
    const idxSize = PAGE_SIZE.taskbook;
    let info = pagerInfo(tasks.length, ui.pages.taskbook, idxSize);
    ui.pages.taskbook = info.page;
    const pageTasks = tasks.slice((info.page - 1) * idxSize, info.page * idxSize);
    if (!ui.bookTask || !pageTasks.some((t) => t.id === ui.bookTask)) ui.bookTask = pageTasks[0] ? pageTasks[0].id : (tasks[0] ? tasks[0].id : null);
    const selected = ui.bookTask ? GW.findTask(data, ui.bookTask) : null;
    const e = selected ? entryOf(selected) : null;
    const g = selected ? groupOf(selected) : null;
    const list = pageTasks.map((task) => {
      const st = entryOf(task).status;
      const tg = groupOf(task);
      return `<button type="button" class="w-book-item ${ui.bookTask === task.id ? "is-active" : ""}" data-book-task="${task.id}" title="${esc(task.name)}"><span class="w-book-code">${esc(task.code)}</span><span class="w-book-dot st-${st}"></span><span class="w-book-name">${esc(task.name)}</span><span class="w-book-groupdot" style="--c:${tg.color}" title="${esc(tg.name)}"></span></button>`;
    }).join("");
    const weekField = (w, field, label, value) => {
      if (!ui.editing) return `<p class="md-readtext">${esc(value || "—")}</p>`;
      return `<textarea class="w-book-ledger-area" data-w-field="${field}" data-w-task="${selected.id}" data-w-week="${w.start}" aria-label="第${w.isoWeek}周 ${label}">${esc(value || "")}</textarea>`;
    };
    const ledgerRows = selected ? data.weeks.map((w) => {
      const ew = entryOf(selected, w.start);
      const current = w.start === ui.week;
      const stateControl = ui.editing
        ? `<label class="wf-select sm"><select data-w-status data-w-task="${selected.id}" data-w-week="${w.start}" aria-label="第${w.isoWeek}周 周状态">${["normal", "watch", "lag"].map((s) => `<option value="${s}" ${s === ew.status ? "selected" : ""}>${GW.weeklyStatus[s].label}</option>`).join("")}</select>${ico("chevron-down", 12)}</label>`
        : GW.statusChip("week", ew.status, "label");
      return `<tr class="w-book-weekrow ${current ? "is-current" : ""}" data-week-row="${w.start}">
        <th scope="row" class="w-book-weekcell">
          <div class="w-book-weekno"><b>第${w.isoWeek}周</b>${current ? "<em>当前</em>" : ""}</div>
          <span class="w-book-weekrange">${w.range}</span>
          <div class="w-book-weekstate">${stateControl}</div>
        </th>
        <td class="w-book-cell">${weekField(w, "plan", "本周计划", ew.plan)}</td>
        <td class="w-book-cell">${weekField(w, "exec", "执行情况", ew.exec)}</td>
      </tr>`;
    }).join("") : "";
    const reader = selected ? `<section class="w-book-reader wf-panel">
      <div class="w-book-reader-scroll">
        <div class="w-book-head">
          <div class="w-book-kicker">${esc(selected.code)} · ${esc(g.name)} · ${esc(selected.source)}</div>
          ${ui.editing ? `<input class="wf-inline-input w-book-titleinput" data-w-field="name" data-w-task="${selected.id}" data-w-week="${ui.week}" value="${esc(selected.name)}" aria-label="任务名称">` : `<h2 class="w-book-title">${esc(selected.name)}</h2>`}
          <div class="w-book-meta">${ownerOf(selected).map((o) => `<span class="wf-owner"><i>${esc(o.short.slice(-1))}</i>${esc(o.short)}</span>`).join("")}<span class="sep"></span><span>${esc(selected.source)}</span><span class="md-tag ${selected.priority === "重点" ? "accent" : ""}">${esc(selected.priority)}</span>${GW.statusChip("week", e.status)}</div>
          ${selected.issue ? `<div class="w-book-note">${ico("alert", 14)}<span>${esc(selected.issue)}</span></div>` : ""}
        </div>
        <div class="w-book-ledger-head">
          <div><b>七周记录</b><span>七周一次展开，无需切换周次</span></div>
          <span>${ui.editing ? "各行可直接修改，改动自动保存" : "当前选择第" + GW.getWeek(data, ui.week).isoWeek + "周，绿色标记"}</span>
        </div>
        <div class="w-book-ledger-wrap">
          <table class="w-book-ledger" aria-label="任务七周记录">
            <thead><tr><th scope="col">周次 / 状态</th><th scope="col">本周计划</th><th scope="col">执行情况</th></tr></thead>
            <tbody>${ledgerRows}</tbody>
          </table>
        </div>
      </div>
    </section>` : "";
    const indexPager = `<div class="w-book-index-foot"><span>${info.text}</span><span class="w-book-pager"><button type="button" class="wf-pagebtn" data-page-prev ${info.page <= 1 ? "disabled" : ""}>${ico("chevron-left", 13)}</button><span class="mono">${info.page}/${info.pages}</span><button type="button" class="wf-pagebtn" data-page-next ${info.page >= info.pages ? "disabled" : ""}>${ico("chevron-right", 13)}</button></span></div>`;
    return `${viewheadHTML("任务册", "左侧索引全部任务，右侧一次展开七周记录，不必逐周切换", `<span class="wf-kv">任务 <b>${tasks.length}</b> 项</span><span class="wf-kv">本页 <b>${pageTasks.length}</b> 项</span><span class="wf-kv">七周 <b>${data.weeks.length}</b> 行</span>${keywordTag()}`)}
      ${tasks.length ? `<div class="w-book-layout"><aside class="w-book-index wf-panel"><div class="w-book-index-head"><span>任务索引</span><span>${esc(ui.group === "all" ? "全部组别" : groupOf({ groupId: ui.group }).name)}</span></div><div class="w-book-list">${list}</div>${indexPager}</aside>${reader}</div>` : `<div class="wf-empty">${ico("book", 28)}<b>任务册里没有匹配项</b><p>换一个关键词、组别或责任人再试。</p><button type="button" class="md-btn" data-clear-filters>清除筛选</button></div>`}
      <div class="w-book-bottomspace"></div>`;
  }

  // -------------------------------------------------------------------------
  // W09 责任人
  // -------------------------------------------------------------------------
  function ownerView() {
    const baseNoOwner = filterTasks({ ignoreOwner: true });
    const counts = ownerCounts(baseNoOwner);
    const o = ui.owner === "all" ? null : ownerMap[ui.owner];
    const tasks = o ? filterTasks() : baseNoOwner;
    const scoped = o ? tasks : baseNoOwner;
    const strip = `<div class="w-owner-tabs" role="tablist" aria-label="选择责任人"><button type="button" class="w-owner-tab ${ui.owner === "all" ? "is-active" : ""}" data-owner-pick="all">全部责任人 <em>${baseNoOwner.length}</em></button>${counts.map((oc) => `<button type="button" class="w-owner-tab ${ui.owner === oc.short ? "is-active" : ""}" data-owner-pick="${esc(oc.short)}">${esc(oc.short)} <em>${oc.count}</em></button>`).join("")}</div>`;
    const head = `<div class="w-owner-scope"><span class="wf-kv">${o ? `责任人 <b>${esc(o.short)}</b> · ${esc(o.role)}` : `按责任人查看任务分布 · <b>${data.owners.length}</b> 人`}</span><span class="wf-kv">当前范围 <b>${scoped.length}</b> 项</span>${statusMetrics(scoped)}${keywordTag()}<span class="wf-spacer"></span></div>`;
    let body = "";
    if (!o) {
      const columns = data.owners.map((ow) => {
        const all = sortBySeverity(baseNoOwner.filter((t) => t.owners.some((f) => GW.shortOwner(f) === ow.short)));
        const preview = all.slice(0, 5);
        const c = statusCounts(all);
        const cards = preview.map((task) => compactOwnerCard(task, "all")).join("");
        const alertText = [c.lag ? `滞后 ${c.lag}` : "", c.watch ? `关注 ${c.watch}` : ""].filter(Boolean).join(" · ") || "无异常";
        return `<section class="w-owner-col wf-panel"><div class="w-owner-col-head"><div class="w-owner-col-id"><span class="w-owner-mono">${esc(ow.short.slice(-1))}</span><div><b>${esc(ow.short)}</b><small>${esc(ow.role)}</small></div></div><div class="w-owner-col-count"><span>${all.length} 项</span><span class="w-owner-mini ${c.lag ? "has-danger" : c.watch ? "has-warn" : ""}">${alertText}</span></div></div><div class="w-owner-col-cards">${cards || `<div class="w-owner-col-empty">当前筛选下暂无任务</div>`}</div>${all.length > 5 ? `<button type="button" class="w-owner-more" data-owner-pick="${esc(ow.short)}">查看全部 ${all.length} 项${ico("arrow-right", 14)}</button>` : all.length ? `<button type="button" class="w-owner-more" data-owner-pick="${esc(ow.short)}">进入个人视图${ico("arrow-right", 14)}</button>` : ""}</section>`;
      }).join("");
      body = columns ? `<div class="w-owner-columns">${columns}</div>` : emptyHTML();
    } else {
      const list = sortBySeverity(tasks);
      const size = PAGE_SIZE.owner;
      const info = pagerInfo(list.length, ui.pages.owner, size);
      ui.pages.owner = info.page;
      const pageTasks = list.slice((info.page - 1) * size, info.page * size);
      const c = statusCounts(list);
      const cards = pageTasks.map((task) => largeOwnerCard(task)).join("");
      body = `<div class="w-owner-focus"><span class="w-owner-mono">${esc(o.short.slice(-1))}</span><div><b>${esc(o.short)}</b><small>${esc(o.role)}</small></div><span class="wf-spacer"></span><span class="wf-kv">负责任务 <b>${list.length}</b> 项</span><span class="wf-kv key">正常 <b>${c.normal}</b></span><span class="wf-kv">关注 <b>${c.watch}</b></span><span class="wf-kv">滞后 <b>${c.lag}</b></span></div>${pageTasks.length ? `<div class="w-owner-grid">${cards}</div>` : emptyHTML()}${pagerHTML(list.length, info.page, size)}`;
    }
    return `${viewheadHTML("责任人", "先看每个人的任务负荷与异常，再进入具体任务", `<span class="wf-kv">当前 <b>${o ? o.short : "全部责任人"}</b></span>`)}${strip}${head}${body}`;
  }
  function compactOwnerCard(task, mode) {
    const e = entryOf(task);
    const g = groupOf(task);
    return `<article class="w-owner-card is-compact" data-open-task="${task.id}" tabindex="0" role="button" aria-label="打开任务：${esc(task.name)}">
      <div class="w-owner-card-top"><span class="w-m-code">${esc(task.code)}</span><span class="cate-sq" style="--c:${g.color}"></span><span class="w-owner-card-group">${esc(g.name)}</span>${GW.statusChip("week", e.status)}</div>
      <h3>${esc(task.name)}</h3>
      <p class="w-owner-card-next"><span>下周</span>${esc(nextPlanOf(task, ui.week) || "样例最后一周")}</p>
    </article>`;
  }
  function largeOwnerCard(task) {
    const e = entryOf(task);
    const g = groupOf(task);
    const next = nextWeekOf(ui.week);
    return `<article class="w-owner-card" data-open-task="${task.id}" tabindex="0" role="button" aria-label="打开任务：${esc(task.name)}">
      <div class="w-owner-card-top"><span class="w-m-code">${esc(task.code)}</span><span class="cate-sq" style="--c:${g.color}"></span><span class="w-owner-card-group">${esc(g.name)}</span>${GW.statusChip("week", e.status)}</div>
      <h3>${esc(task.name)}</h3>
      <div class="w-owner-card-meta"><span>${esc(task.source)}</span><span class="md-tag ${task.priority === "重点" ? "accent" : ""}">${esc(task.priority)}</span><span>${esc(ownerOf(task).map((o) => o.short).join("、"))}</span></div>
      <p class="w-owner-card-exec">${esc(e.exec)}</p>
      ${next ? `<p class="w-owner-card-next"><span>下周</span>${esc(nextPlanOf(task, ui.week))}</p>` : ""}
    </article>`;
  }

  // -------------------------------------------------------------------------
  // Shell + render
  // -------------------------------------------------------------------------
  function viewHTML() {
    if (ui.view === "chain") return chainView();
    if (ui.view === "matrix") return matrixView();
    if (ui.view === "taskbook") return taskbookView();
    return ownerView();
  }
  function shellHTML() {
    const left = ui.editing
      ? `<i></i>编辑中 · 修改自动写入本机草稿${ui.lastSaved ? `（${esc(ui.lastSaved)}）` : ""}`
      : (ui.lastSaved ? `<i></i>草稿已从本机读取 · ${esc(ui.lastSaved)}` : `<i></i>就绪 · 当前为规模演示数据，草稿仅存在本机浏览器`);
    return `<div class="wf-topline"><div class="wf-brand"><span class="wf-mark">文</span><span class="wf-brand-name">公文助手</span></div><div class="wf-crumb"><span>工作计划</span><i>/</i><b>周工作报表</b></div><div class="wf-top-right"><span class="wf-theme-tag"><i></i>MDEX 纸墨</span><a class="wf-top-link" href="index.html">${ico("arrow-left", 13)} 终稿索引</a></div></div>
      ${doclineHTML()}${tabsHTML()}${filterbarHTML()}
      <main class="wf-view ${ui.editing ? "wf-editing" : ""}" id="wfView">${viewHTML()}</main>
      <div class="wf-statusbar"><span class="wf-status-left ${ui.editing ? "is-editing" : ""}">${left}</span><span class="wf-status-right"><span>${esc(data.meta.scaleLabel)}</span><span><b>${data.groups.length}</b> 个组 / <b>${data.tasks.length}</b> 项任务 / <b>${data.weeks.length}</b> 周</span></span></div>`;
  }
  function render() {
    app.innerHTML = shellHTML();
    overlay.innerHTML = taskModalHTML();
    const modal = overlay.querySelector(".wf-modal");
    if (modal) app.setAttribute("inert", ""); else app.removeAttribute("inert");
    document.body.classList.toggle("has-modal", !!modal);
    const modalKey = ui.modalTask ? `${ui.modalTask}:${ui.editing ? "edit" : "view"}` : "";
    if (modal && modalKey !== modalFocusKey) GW.focusModal(modal);
    modalFocusKey = modal ? modalKey : "";
    paintSaveState();
  }
  function paintSaveState() {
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
    paintSaveState();
  }
  function saveSoon() {
    if (saveTimer) window.clearTimeout(saveTimer);
    saveTimer = window.setTimeout(() => { saveTimer = null; saveNow(); }, 220);
  }
  function closeModal() {
    if (!ui.modalTask) return;
    ui.modalTask = null;
    render();
  }
  function setView(view) {
    if (!VIEWS.some((v) => v.id === view) || view === ui.view) return;
    ui.view = view;
    ui.modalTask = null;
    history.replaceState(null, "", `${window.location.pathname}${window.location.search}#${view}`);
    render();
  }
  function changeFilter(patch) {
    Object.assign(ui, patch);
    ui.pages = { chain: 1, matrix: 1, taskbook: 1, owner: 1 };
    ui.modalTask = null;
    ui.expandedColumns = {};
    render();
  }
  function applySearch() {
    const input = app.querySelector("[data-search-input]");
    if (!input) return;
    changeFilter({ keyword: input.value.trim() });
  }
  function exportCurrent() {
    const tasks = filterTasks();
    if (!tasks.length) { GW.toast("当前筛选下没有可导出的任务"); return; }
    const week = GW.getWeek(data, ui.week);
    const next = nextWeekOf(ui.week);
    const rows = [["组别", "任务编号", "任务名称", "责任人", "来源", "优先级", "周次", "日期范围", "周状态", "本周计划", "执行情况", "下周承接", "关注提示"]];
    for (const task of tasks) {
      const e = entryOf(task);
      rows.push([groupOf(task).name, task.code, task.name, task.owners.join(" / "), task.source, task.priority, `第${week.isoWeek}周`, week.range, GW.weeklyStatus[e.status] ? GW.weeklyStatus[e.status].label : e.status, e.plan, e.exec, next ? entryOf(task, next.start).plan : "", task.issue || ""]);
    }
    GW.downloadCSV(`周工作计划_第${week.isoWeek}周_${tasks.length}项.csv`, rows);
    GW.toast(`已导出第${week.isoWeek}周的 ${tasks.length} 项任务（CSV）`);
  }
  function updateTaskField(taskId, field, value, week) {
    const task = GW.findTask(data, taskId);
    if (!task) return;
    if (field === "name") { task.name = value; return; }
    if (field === "next") {
      const n = nextWeekOf(week);
      if (n && task.entries[n.start]) task.entries[n.start].plan = value;
      return;
    }
    const e = task.entries[week];
    if (e && (field === "plan" || field === "exec")) e[field] = value;
  }
  function handleClick(event) {
    const target = event.target;
    if (target.classList && target.classList.contains("wf-modal-layer")) { closeModal(); return; }
    const close = target.closest("[data-close-modal]");
    if (close) { closeModal(); return; }
    if (target.closest("[data-edit-toggle]")) {
      const next = !ui.editing;
      ui.editing = next;
      if (!next) ui.modalTask = null;
      render();
      return;
    }
    if (target.closest("[data-edit-this]")) {
      ui.editing = true;
      render();
      return;
    }
    if (target.closest("[data-open-taskbook]")) {
      const taskId = target.closest("[data-open-taskbook]").dataset.openTaskbook;
      const task = GW.findTask(data, taskId);
      if (task) {
        ui.view = "taskbook";
        ui.group = task.groupId;
        ui.owner = "all";
        ui.status = "all";
        ui.keyword = "";
        ui.editing = false;
        ui.modalTask = null;
        const list = filterTasks();
        const idx = Math.max(0, list.findIndex((t) => t.id === task.id));
        ui.pages.taskbook = Math.floor(idx / PAGE_SIZE.taskbook) + 1;
        ui.bookTask = task.id;
        ui.pages.chain = 1; ui.pages.matrix = 1; ui.pages.owner = 1;
        history.replaceState(null, "", `${window.location.pathname}${window.location.search}#taskbook`);
        render();
      }
      return;
    }
    if (target.closest("[data-export]")) { exportCurrent(); return; }
    const viewBtn = target.closest("[data-view]");
    if (viewBtn) { setView(viewBtn.dataset.view); return; }
    const groupBtn = target.closest("[data-group-value]");
    if (groupBtn) { changeFilter({ group: groupBtn.dataset.groupValue }); return; }
    if (target.closest("[data-search-go]")) { applySearch(); return; }
    if (target.closest("[data-search-clear]")) { changeFilter({ keyword: "" }); return; }
    if (target.closest("[data-clear-filters]")) {
      changeFilter({ group: "all", status: "all", owner: "all", keyword: "" });
      return;
    }
    if (target.closest("[data-page-prev]") || target.closest("[data-page-next]")) {
      const dir = target.closest("[data-page-next]") ? 1 : -1;
      const tasks = ui.view === "owner" && ui.owner !== "all"
        ? filterTasks()
        : (ui.view === "owner" ? [] : filterTasks());
      const size = PAGE_SIZE[ui.view] || 6;
      const max = Math.max(1, Math.ceil(tasks.length / size));
      ui.pages[ui.view] = Math.min(max, Math.max(1, (ui.pages[ui.view] || 1) + dir));
      if (ui.view === "taskbook") {
        const p = ui.pages.taskbook; ui.bookTask = null;
      }
      if (ui.view === "matrix") ui.matrixTask = null;
      render();
      return;
    }
    const weekPick = target.closest("[data-week-pick]");
    if (weekPick) {
      ui.week = weekPick.dataset.weekPick;
      if (ui.view === "matrix") {
        ui.matrixTask = ui.matrixTask || null;
      }
      render();
      return;
    }
    const ownerPick = target.closest("[data-owner-pick]");
    if (ownerPick) { ui.owner = ownerPick.dataset.ownerPick; ui.pages.owner = 1; ui.modalTask = null; render(); return; }
    const bookPick = target.closest("[data-book-task]");
    if (bookPick) { ui.bookTask = bookPick.dataset.bookTask; render(); return; }
    const cellPick = target.closest("[data-cell-task]");
    if (cellPick) {
      ui.matrixTask = cellPick.dataset.cellTask;
      ui.week = cellPick.dataset.cellWeek;
      ui.pages.matrix = ui.pages.matrix || 1;
      render();
      return;
    }
    if (target.closest("input, textarea, select, label, a")) return;
    const open = target.closest("[data-open-task]");
    if (open) { ui.modalTask = open.dataset.openTask; render(); return; }
  }
  function handleChange(event) {
    const t = event.target;
    if (t.matches("[data-filter-week]")) { changeFilter({ week: t.value }); return; }
    if (t.matches("[data-filter-status]")) { changeFilter({ status: t.value }); return; }
    if (t.matches("[data-filter-owner]")) { changeFilter({ owner: t.value }); return; }
    if (t.matches("[data-w-status]")) {
      const task = GW.findTask(data, t.dataset.wTask);
      const e = task && task.entries[t.dataset.wWeek];
      if (e) { e.status = t.value; saveSoon(); saveNow(); render(); }
    }
  }
  function handleInput(event) {
    const t = event.target;
    if (!t.matches) return;
    if (t.matches("[data-w-field]")) {
      updateTaskField(t.dataset.wTask, t.dataset.wField, t.value, t.dataset.wWeek || ui.week);
      saveSoon();
    }
  }
  function handleKeydown(event) {
    const modal = overlay.querySelector(".wf-modal");
    if (GW.trapFocus(event, modal)) return;
    if (event.key === "Escape") { closeModal(); return; }
    if (event.key === "Enter" && event.target.matches && event.target.matches("[data-search-input]")) {
      event.preventDefault(); applySearch(); return;
    }
    if (event.key === "Enter" && event.target.matches && event.target.closest("[data-open-task]") && event.target === event.target.closest("[data-open-task]")) {
      event.preventDefault(); event.target.click();
    }
  }
  function bind() {
    app.onclick = overlay.onclick = handleClick;
    app.onchange = overlay.onchange = handleChange;
    app.oninput = overlay.oninput = handleInput;
    app.onkeydown = overlay.onkeydown = handleKeydown;
  }

  // Boot
  if (ui.bookTask === null && data.tasks.length) ui.bookTask = data.tasks[0].id;
  if (ui.matrixTask === null && data.tasks.length) ui.matrixTask = data.tasks[0].id;
  document.addEventListener("keydown", (event) => {
    const modal = overlay.querySelector(".wf-modal");
    if (GW.trapFocus(event, modal)) return;
    if (event.key === "Escape") closeModal();
  });
  bind();
  render();
})();
