/* Ten roadmap interface concepts, rendered from the sample workbook data. */
(function () {
  "use strict";
  const GW = window.GW;
  const DATA = window.GW_DATA.roadmap;
  const esc = GW.esc;
  const ico = GW.icon;
  const MONTHS = ["2026-03", "2026-04", "2026-05", "2026-06", "2026-07", "2026-08", "2026-09", "2026-10", "2026-11", "2026-12", "2027-01", "2027-02", "2027-03", "2027-04", "2027-05", "2027-06"];
  const YEAR_GROUPS = [
    { year: "2026", months: MONTHS.filter((m) => m.startsWith("2026")) },
    { year: "2027", months: MONTHS.filter((m) => m.startsWith("2027")) }
  ];
  const CAT_ORDER = ["course", "team", "digital"];

  function catById(data, id) {
    return data.categories.find((item) => item.id === id) || data.categories[0];
  }
  function taskById(data, id) {
    return data.tasks.find((item) => item.id === id) || data.tasks[0];
  }
  function nodeById(data, id) {
    for (const task of data.tasks) {
      const node = task.nodes.find((item) => item.id === id);
      if (node) return { node, task, category: catById(data, task.categoryId) };
    }
    return null;
  }
  function allNodes(data) {
    const out = [];
    for (const cat of data.categories) {
      for (const task of data.tasks.filter((t) => t.categoryId === cat.id)) {
        for (const node of task.nodes) out.push({ node, task, category: cat });
      }
    }
    return out;
  }
  function nodesOfTask(task) {
    return task.nodes;
  }
  function taskProgress(task) {
    let done = 0;
    let total = 0;
    for (const node of task.nodes) {
      const p = GW.progressOf(node.acceptance);
      done += p.done;
      total += p.total;
    }
    return { done, total, pct: total ? Math.round((done / total) * 100) : 0 };
  }
  function taskStatus(task) {
    if (task.nodes.some((node) => node.status === "delayed")) return "delayed";
    if (task.nodes.every((node) => node.status === "done")) return "done";
    if (task.nodes.every((node) => node.status === "todo")) return "todo";
    return "doing";
  }
  function overall(data) {
    const refs = allNodes(data);
    let done = 0;
    let total = 0;
    const counts = { done: 0, doing: 0, todo: 0, delayed: 0 };
    for (const { node } of refs) {
      const p = GW.progressOf(node.acceptance);
      done += p.done;
      total += p.total;
      counts[node.status] += 1;
    }
    return { done, total, pct: total ? Math.round((done / total) * 100) : 0, counts, nodes: refs.length, tasks: data.tasks.length };
  }
  function catCounts(data, catId) {
    const tasks = data.tasks.filter((t) => t.categoryId === catId);
    return { tasks: tasks.length, nodes: tasks.reduce((n, t) => n + t.nodes.length, 0) };
  }
  function monthIndex(ym) {
    return MONTHS.indexOf(ym);
  }
  function monthPercent(node) {
    const i = Math.max(0, monthIndex(node.due));
    return ((i + 0.5) / MONTHS.length) * 100;
  }
  function statusChip(status, text = "short", cls = "") {
    return `<span class="r-status r-status-${status} ${cls}"><i class="dot"></i><span>${esc(GW.roadStatus[status].label || text)}</span></span>`;
  }
  function statusDot(status) {
    return `<i class="r-dot r-dot-${status}" title="${esc(GW.roadStatus[status].label)}"></i>`;
  }
  function progressBar(pct, cls = "") {
    return `<span class="r-progress ${cls}" role="img" aria-label="验收达成 ${pct}%"><i style="width:${pct}%"></i></span>`;
  }
  function pctText(p) {
    return `${p.done}/${p.total}`;
  }
  function rEd(ctx, text, attrs, cls = "", single = false) {
    const content = esc(text || "");
    if (!ctx.edit) return `<span class="r-read ${cls}">${content}</span>`;
    return `<span class="r-editable ${cls}" contenteditable="true" spellcheck="false" data-redit="1" data-roriginal="${esc(text || "")}" ${single ? 'data-rsingle="1"' : ""} ${attrs}>${content}</span>`;
  }
  function rDocTitle(ctx, cls = "") {
    return ctx.edit
      ? `<h1 class="${cls}"><span class="r-editable" contenteditable="true" spellcheck="false" data-redit="1" data-rdoc="title" data-rsingle="1" data-roriginal="${esc(ctx.data.title)}">${esc(ctx.data.title)}</span></h1>`
      : `<h1 class="${cls}">${esc(ctx.data.title)}</h1>`;
  }
  function catTabs(ctx, options = {}) {
    const data = ctx.data;
    const cls = options.cls || "";
    const all = options.all !== false;
    const items = [];
    if (all) items.push(`<button type="button" data-rcat="all" class="${(ctx.ui.cat || "all") === "all" ? "is-active" : ""}">全部 <em>${data.tasks.length}</em></button>`);
    for (const cat of data.categories) {
      items.push(`<button type="button" data-rcat="${cat.id}" class="${(ctx.ui.cat || "all") === cat.id ? "is-active" : ""}"><span class="cat-dot cat-${cat.id}"></span>${esc(cat.name)} <em>${catCounts(data, cat.id).tasks}</em></button>`);
    }
    return `<div class="r-cat-tabs ${cls}" role="tablist" aria-label="按类别筛选">${items.join("")}</div>`;
  }
  function ownerList(data) {
    const seen = new Map();
    for (const { node } of allNodes(data)) {
      for (const full of node.owners) {
        const short = GW.shortOwner(full);
        if (!seen.has(short)) seen.set(short, full);
        else if (!/[（(]/.test(seen.get(short)) && /[（(]/.test(full)) seen.set(short, full);
      }
    }
    return Array.from(seen, ([short, full]) => {
      const match = full.match(/[（(](.*?)[)）]/);
      return { short, full, role: match ? match[1] : "中心办公室" };
    });
  }
  function ownersMini(owners, max = 4) {
    const list = owners.slice(0, max).map((full) => `<span class="avatar sm" style="background:${GW.ownerColor(full)}" title="${esc(full)}">${esc(GW.ownerInitial(full))}</span>`).join("");
    return `<span class="avatars" title="${esc(owners.join("、"))}">${list}</span>`;
  }
  function acceptanceList(node, ctx, prefix = "") {
    const edit = ctx.edit;
    return node.acceptance.map((item, i) => {
      const checked = item.done ? "checked" : "";
      const disabled = edit ? "" : "disabled";
      const text = edit
        ? `<span class="r-editable ${prefix}-acc-text" contenteditable="true" spellcheck="false" data-redit="1" data-rnode="${node.id}" data-rfield="accept" data-ri="${i}" data-roriginal="${esc(item.text)}">${esc(item.text)}</span>`
        : `<span class="${prefix}-acc-text">${esc(item.text)}</span>`;
      return `<label class="r-checkrow ${prefix}-checkrow"><input type="checkbox" data-rcheck="${node.id}" data-ri="${i}" ${checked} ${disabled}><span class="r-checkbox" aria-hidden="true">${ico("check", 12)}</span>${text}</label>`;
    }).join("");
  }
  function recalcNode(node, data) {
    const p = GW.progressOf(node.acceptance);
    node.done = p.done;
    if (p.total > 0 && p.done === p.total) node.status = "done";
    else if (node.due < data.referenceMonth) node.status = "delayed";
    else if (p.done > 0) node.status = "doing";
    else node.status = "todo";
  }
  function stateWord(status) {
    return GW.roadStatus[status].label;
  }
  function refsForYear(data, year) {
    return allNodes(data).filter(({ node }) => node.due.startsWith(year));
  }
  function addItemNode(node) {
    node.acceptance.push({ text: "新增验收标准", done: false });
  }

  function monthHeader(yearGroups = YEAR_GROUPS) {
    const top = yearGroups.map((g) => `<span style="flex:${g.months.length}">${g.year} 年</span>`).join("");
    const bottom = yearGroups.map((g) => g.months.map((m) => `<span>${Number(m.split("-")[1])} 月</span>`).join("")).join("");
    return `<div class="r-month-years">${top}</div><div class="r-month-labels">${bottom}</div>`;
  }

  // Global node drawer shared by R01, R02, R05, R07, R09, R10 (R03/R04/R06/R08 edit inline).
  function nodeDrawer(data, ctx) {
    const ref = ctx.ui.drawer ? nodeById(data, ctx.ui.drawer) : null;
    if (!ref) return "";
    const { node, task, category } = ref;
    const p = GW.progressOf(node.acceptance);
    const list = node.acceptance.map((item, i) => {
      const text = ctx.edit
        ? `<span class="r-editable r-drawer-acc-text" contenteditable="true" spellcheck="false" data-redit="1" data-rnode="${node.id}" data-rfield="accept" data-ri="${i}" data-roriginal="${esc(item.text)}">${esc(item.text)}</span>`
        : `<span class="r-drawer-acc-text">${esc(item.text)}</span>`;
      return `<label class="r-checkrow r-drawer-check"><input type="checkbox" data-rcheck="${node.id}" data-ri="${i}" ${item.done ? "checked" : ""} ${ctx.edit ? "" : "disabled"}><span class="r-checkbox" aria-hidden="true">${ico("check", 12)}</span>${text}</label>`;
    }).join("");
    return `<div class="gw-overlay" data-rbackdrop>
      <aside class="gw-drawer r-node-drawer" aria-label="节点详情">
        <div class="overlay-head">
          <div><div class="overlay-kicker"><span class="cat-dot cat-${category.id}"></span>${esc(category.name)} · ${esc(task.code)} ${esc(task.name)}</div>
            ${ctx.edit ? `<h2 class="r-drawer-title r-drawer-name">${rEd(ctx, node.name, `data-rnode="${node.id}" data-rfield="name"`, "", true)}</h2>` : `<h2 class="r-drawer-title">${esc(node.name)}</h2>`}
          </div>
          <button type="button" class="icon-btn" data-rclose aria-label="关闭">${ico("x", 18)}</button>
        </div>
        <div class="r-drawer-statusrow">${statusChip(node.status)}<span class="r-drawer-due">${GW.monthLabel(node.due, "cn")}</span>${ctx.edit ? `<input class="r-month-input" type="month" data-rduedate="${node.id}" value="${node.due}" aria-label="到期月份">` : `<span class="r-drawer-step">节点 ${node.index} / ${task.nodes.length}</span>`}</div>
        <div class="r-drawer-progress">${progressBar(p.pct, "r-drawer-progressbar")}<span><b>${p.done}</b> / ${p.total} 条验收达成</span></div>
        <div class="r-drawer-section"><span class="r-drawer-label">成果形式</span>${rEd(ctx, node.deliverable, `data-rnode="${node.id}" data-rfield="deliverable"`, "r-drawer-bodytext")}</div>
        <div class="r-drawer-section"><div class="r-drawer-sechead"><span class="r-drawer-label">验收标准</span><em>${p.total} 条</em></div><div class="r-drawer-checks">${list}</div>${ctx.edit ? `<button type="button" class="r-add-btn" data-radd="${node.id}">${ico("plus", 14)}添加验收标准</button>` : ""}</div>
        <div class="r-drawer-section"><div class="r-drawer-people"><div><span class="r-drawer-label">责任单位</span>${node.units.map((unit) => `<span class="r-chip">${esc(unit)}</span>`).join("")}</div><div><span class="r-drawer-label">责任人</span>${ownersMini(node.owners)}<span class="r-drawer-owner-names">${esc(node.owners.map(GW.shortOwner).join("、"))}</span></div></div></div>
        <div class="r-drawer-foot">${ctx.edit ? `<span class="edit-note">${ico("edit", 13)}编辑中 · 勾选后状态自动重算</span><button type="button" class="btn r-btn-dark btn-sm" data-rclose>完成</button>` : `<span class="muted">完成度由验收条目自动推导</span><button type="button" class="btn r-btn-dark btn-sm" data-enter-edit>${ico("edit", 14)}编辑节点</button>`}</div>
      </aside>
    </div>`;
  }

  function rTopbar(ctx, data, cls, center = "", showEdit = true) {
    return `<header class="${cls}">
      <div class="${cls}-brand"><span class="brand-mark">文</span><b>公文助手</b><span>工作计划 <i>/</i> 路线图</span></div>
      ${center}
      <div class="${cls}-actions">${showEdit && ctx.edit ? `<span class="edit-note">${ico("edit", 13)}编辑中 · 自动保存</span>` : ""}<button type="button" class="btn btn-quiet btn-sm" data-rprint>${ico("download", 14)}打印</button></div>
    </header>`;
  }

  // ---------------------------------------------------------------------------
  // R01 战略全景
  // ---------------------------------------------------------------------------
  function renderR01(data, ctx) {
    const ui = ctx.ui;
    const sum = overall(data);
    const visibleCats = ui.cat === "all" ? CAT_ORDER.map((id) => catById(data, id)) : [catById(data, ui.cat)];
    const rows = visibleCats.map((cat) => {
      const tasks = data.tasks.filter((t) => t.categoryId === cat.id);
      const cc = catCounts(data, cat.id);
      const taskRows = tasks.map((task) => {
        const p = taskProgress(task);
        const first = Math.min(...task.nodes.map((n) => monthIndex(n.due)));
        const last = Math.max(...task.nodes.map((n) => monthIndex(n.due)));
        const barLeft = ((first + 0.5) / MONTHS.length) * 100;
        const barWidth = ((last - first) / MONTHS.length) * 100;
        const markers = task.nodes.map((node) => `<button type="button" class="r01-marker status-${node.status} ${ui.drawer === node.id ? "is-selected" : ""}" style="left:${monthPercent(node)}%" data-open-node="${node.id}" title="${esc(task.code)}.${node.index} ${esc(node.name)}&#10;${GW.monthLabel(node.due, "cn")} · ${stateWord(node.status)}"><span>${node.index}</span></button>`).join("");
        return `<div class="r01-row">
          <div class="r01-task"><div class="r01-task-top"><span class="r01-code">${esc(task.code)}</span><span class="r01-task-cat">${esc(task.subcategory)}</span></div><b>${esc(task.name)}</b><small>验收 ${pctText(p)} · ${stateWord(taskStatus(task))}</small></div>
          <div class="r01-track"><div class="r01-bar" style="left:${barLeft}%;width:${barWidth}%"></div>${markers}</div>
        </div>`;
      }).join("");
      return `<div class="r01-catband"><span class="r01-cat-name"><i class="cat-dot cat-${cat.id}"></i>${esc(cat.ordinal)}、${esc(cat.name)}</span><em>${cc.tasks} 项任务 · ${cc.nodes} 个节点</em></div>${taskRows}`;
    }).join("");
    return `<div class="r-root r01 ${ctx.edit ? "gw-editing" : ""}">
      <header class="r01-head">
        <div class="r01-top"><div class="r01-brand"><span class="brand-mark gold">文</span><b>公文助手</b><span>工作计划 <i>/</i> 战略全景</span></div><div class="r01-top-actions">${ctx.edit ? `<span class="edit-note">${ico("edit", 13)}编辑节点</span>` : ""}<button type="button" class="btn btn-gold-line btn-sm" data-rprint>${ico("download", 14)}打印</button></div></div>
        <div class="r01-title-row"><div class="r01-title-copy">${rDocTitle(ctx, "r01-title")}<p>${esc(data.period)} <span>·</span> ${sum.tasks} 项重点任务 <span>·</span> ${sum.nodes} 个节点</p></div><div class="r01-portfolio"><div class="r01-pct"><span>验收条目达成</span><b>${sum.pct}<small>%</small></b><em>${sum.done} / ${sum.total} 条</em></div><div class="r01-pctbar"><i style="width:${sum.pct}%"></i></div><div class="r01-counts"><span><i class="r-dot r-dot-done"></i>${sum.counts.done} 已完成</span><span><i class="r-dot r-dot-doing"></i>${sum.counts.doing} 进行中</span><span><i class="r-dot r-dot-todo"></i>${sum.counts.todo} 未开始</span><span><i class="r-dot r-dot-delayed"></i>${sum.counts.delayed} 延期</span></div></div></div>
      </header>
      <main class="r01-main">
        <section class="r01-board">
          <div class="r01-board-head">${catTabs(ctx, { all: true, cls: "r01-tabs" })}<span class="r01-board-legend"><i class="r-dot r-dot-done"></i>完成<i class="r-dot r-dot-doing"></i>推进<i class="r-dot r-dot-todo"></i>待启<i class="r-dot r-dot-delayed"></i>延期</span></div>
          <div class="r01-timeline-scroll">
            <div class="r01-timeline">
              <div class="r01-header-row"><div class="r01-header-label">重点任务 / 子类别</div><div class="r01-month-head">${monthHeader()}</div></div>
              ${rows}
            </div>
          </div>
          <footer class="r01-foot"><span>${ico("target", 14)}节点以到期月份落位，点击任意刻度查看成果与验收</span><span>${data.referenceMonth.replace("-", ".")} 演示基准</span></footer>
        </section>
      </main>
      ${nodeDrawer(data, ctx)}
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // R02 里程碑年历
  // ---------------------------------------------------------------------------
  function renderR02(data, ctx) {
    const ui = ctx.ui;
    const year = ui.year || "2026";
    const months = Array.from({ length: 12 }, (_, i) => `${year}-${String(i + 1).padStart(2, "0")}`);
    const refs = refsForYear(data, year);
    const selectedMonth = ui.month && ui.month.startsWith(year) ? ui.month : (refs[0] ? refs[0].node.due : `${year}-01`);
    const monthRefs = refs.filter(({ node }) => node.due === selectedMonth);
    const sum = overall(data);
    const monthCards = months.map((month) => {
      const items = refs.filter(({ node }) => node.due === month);
      const tickets = items.map(({ node, task, category }) => `<button type="button" class="r02-ticket cat-${category.id} ${ui.drawer === node.id ? "is-selected" : ""}" data-open-node="${node.id}" data-rmonth="${month}" title="${esc(node.name)}"><span class="r02-ticket-top"><i class="cat-dot cat-${category.id}"></i><span>${esc(task.code)} · ${esc(task.subcategory)}</span>${statusDot(node.status)}</span><b>${esc(node.name)}</b></button>`).join("");
      return `<section class="r02-month ${month === selectedMonth ? "is-selected" : ""} ${items.length ? "" : "is-empty"}">
        <button type="button" class="r02-month-head" data-rmonth="${month}"><span class="r02-month-no">${String(Number(month.split("-")[1])).padStart(2, "0")}</span><span class="r02-month-name">${Number(month.split("-")[1])} 月</span><em>${items.length ? `${items.length} 个节点` : "留白"}</em></button>
        <div class="r02-tickets">${tickets || `<span class="r02-rest">${month === "2026-07" || month === "2026-08" ? "暑期 · 推进与复盘" : "本月无节点到期"}</span>`}</div>
      </section>`;
    }).join("");
    const sideItems = monthRefs.length
      ? monthRefs.map(({ node, task, category }) => {
          const p = GW.progressOf(node.acceptance);
          return `<button type="button" class="r02-side-item" data-open-node="${node.id}"><span class="r02-side-top"><i class="cat-dot cat-${category.id}"></i><span>${esc(task.code)} · ${esc(task.name)}</span>${statusDot(node.status)}</span><b>${esc(node.name)}</b><span class="r02-side-meta">${esc(category.name)} · 节点 ${node.index} · 验收 ${pctText(p)}</span></button>`;
        }).join("")
      : `<div class="r02-side-empty"><span>${ico("calendar", 24)}</span><b>第 ${Number(selectedMonth.split("-")[1])} 月没有到期节点</b><p>这个月留给推进、沉淀和准备下一程。</p></div>`;
    const yearCounts = YEAR_GROUPS.map((g) => { const list = refsForYear(data, g.year); const done = list.filter(({ node }) => node.status === "done").length; return { year: g.year, count: list.length, done }; });
    return `<div class="r-root r02 ${ctx.edit ? "gw-editing" : ""}">
      <header class="r02-head">
        <div class="r02-top"><div class="r02-brand"><span class="brand-mark wine">文</span><b>公文助手</b><span>工作计划 <i>/</i> 里程碑年历</span></div><div class="r02-top-actions">${ctx.edit ? `<span class="edit-note">${ico("edit", 13)}点选节点打开编辑</span>` : ""}<button type="button" class="btn btn-quiet btn-sm" data-rprint>${ico("download", 14)}打印</button></div></div>
        <div class="r02-title-row"><div>${rDocTitle(ctx, "r02-title")}<p>${esc(data.period)} · 以月为格，把督办节奏摊在墙上</p></div><div class="r02-year-switch" role="tablist" aria-label="年份">${YEAR_GROUPS.map((g) => `<button type="button" data-ryear="${g.year}" class="${g.year === year ? "is-active" : ""}"><b>${g.year}</b><span>${g.year === "2026" ? "建设推进" : "验收收口"}</span></button>`).join("")}</div></div>
      </header>
      <main class="r02-main">
        <div class="r02-strip"><span><i class="dot d-done"></i>已完成 ${sum.counts.done}</span><span><i class="dot d-doing"></i>进行中 ${sum.counts.doing}</span><span><i class="dot d-todo"></i>未开始 ${sum.counts.todo}</span><span><i class="dot d-delayed"></i>延期 ${sum.counts.delayed}</span><em>${year} 年 ${refs.length} 个节点 · 全年 ${sum.nodes} 个节点</em></div>
        <div class="r02-layout">
          <div class="r02-calendar">${monthCards}</div>
          <aside class="r02-side">
            <div class="r02-side-head"><div><span>${year} 年 ${Number(selectedMonth.split("-")[1])} 月</span><h2>当月日程</h2></div><em>${monthRefs.length} 个节点</em></div>
            <div class="r02-side-list">${sideItems}</div>
            <div class="r02-side-year"><h3>年度节奏</h3>${yearCounts.map((y) => `<div class="${y.year === year ? "is-current" : ""}"><span>${y.year}</span><b>${y.count}</b><em>个节点 · ${y.done} 个已完成</em></div>`).join("")}</div>
            <p class="r02-side-note">时间节点只到年月，不强行拆到日。点击事件票可看成果形式与验收标准。</p>
          </aside>
        </div>
      </main>
      ${nodeDrawer(data, ctx)}
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // R03 路线书
  // ---------------------------------------------------------------------------
  function renderR03(data, ctx) {
    const ui = ctx.ui;
    let cat = catById(data, ui.cat && ui.cat !== "all" ? ui.cat : "course");
    const tasks = data.tasks.filter((t) => t.categoryId === cat.id);
    let task = tasks.find((t) => t.id === ui.task) || tasks[0];
    const catP = (() => { let d = 0, t = 0; for (const taskItem of tasks) for (const n of taskItem.nodes) { const p = GW.progressOf(n.acceptance); d += p.done; t += p.total; } return { done: d, total: t, pct: t ? Math.round(d / t * 100) : 0 }; })();
    const tp = taskProgress(task);
    const nodesHTML = task.nodes.map((node) => {
      const p = GW.progressOf(node.acceptance);
      return `<section class="r03-node">
        <div class="r03-node-head"><span class="r03-node-no">${String(node.index).padStart(2, "0")}</span><div><div class="r03-node-meta"><span>${GW.monthLabel(node.due, "cn")}</span>${statusChip(node.status)}<span>验收 ${pctText(p)}</span></div><h3>${rEd(ctx, node.name, `data-rnode="${node.id}" data-rfield="name"`, "r03-node-name", true)}</h3></div></div>
        <div class="r03-deliverable"><span>成果形式</span><p>${rEd(ctx, node.deliverable, `data-rnode="${node.id}" data-rfield="deliverable"`, "r03-deliverable-text")}</p></div>
        <div class="r03-checks"><div class="r03-checks-head"><span>检验标准</span><em>${p.done}/${p.total} 已达成</em></div>${acceptanceList(node, ctx, "r03")}${ctx.edit ? `<button type="button" class="r-add-btn dark" data-radd="${node.id}">${ico("plus", 14)}添加标准</button>` : ""}</div>
        <div class="r03-resp"><span>责任单位</span>${node.units.map((u) => `<em>${esc(u)}</em>`).join("")}<span>责任人</span>${ownersMini(node.owners)}<b>${esc(node.owners.map(GW.shortOwner).join("、"))}</b></div>
      </section>`;
    }).join("");
    const taskButtons = tasks.map((item) => {
      const p = taskProgress(item);
      return `<button type="button" class="r03-task ${item.id === task.id ? "is-active" : ""}" data-rpick-task="${item.id}"><span class="r03-task-top"><span>${esc(item.code)}</span><em>${esc(item.subcategory)}</em><b>${p.pct}%</b></span><strong>${esc(item.name)}</strong><small>${item.nodes.length} 个节点 · 验收 ${pctText(p)}</small></button>`;
    }).join("");
    return `<div class="r-root r03 ${ctx.edit ? "gw-editing" : ""}">
      <header class="r03-bar"><div class="r03-brand"><span class="brand-mark cream">文</span><b>公文助手</b><span>工作计划 <i>/</i> 路线书</span></div>${catTabs(ctx, { all: false, cls: "r03-tabs" })}<div class="r03-bar-actions">${ctx.edit ? `<span class="edit-note dark-note">${ico("edit", 13)}书页内编辑</span>` : ""}<button type="button" class="btn btn-cream-line btn-sm" data-rprint>${ico("download", 14)}打印</button></div></header>
      <main class="r03-desk">
        <div class="r03-book">
          <section class="r03-page r03-left">
            <div class="r03-chapter-top"><span>${esc(cat.ordinal)}</span><em>CHAPTER</em><i></i><small>2026—2027</small></div>
            <h1>${esc(cat.name)}</h1>
            <p class="r03-intro">本章收录 ${tasks.length} 项重点任务、${tasks.reduce((n, t) => n + t.nodes.length, 0)} 个验收节点，覆盖 ${task.subcategory} 等方向。每个节点都对应一项成果形式与可以逐条确认的检验标准。</p>
            <div class="r03-takeaways"><div><span>验收条目</span><b>${pctText(catP)}</b><small>${catP.pct}% 已达成</small></div><div><span>任务数</span><b>${tasks.length}</b><small>项重点任务</small></div><div><span>时间跨度</span><b>${tasks.flatMap((t) => t.nodes.map((n) => n.due)).sort()[0].slice(2).replace("-", ".")}—${tasks.flatMap((t) => t.nodes.map((n) => n.due)).sort().slice(-1)[0].slice(2).replace("-", ".")}</b><small>按到期月落位</small></div></div>
            <div class="r03-left-label">本章任务</div>
            <div class="r03-tasklist">${taskButtons}</div>
            <div class="r03-left-foot"><span>路线书 · ${esc(data.title)}</span><b>${String(data.categories.indexOf(cat) + 1).padStart(2, "0")}</b></div>
          </section>
          <section class="r03-page r03-right">
            <div class="r03-right-head"><div><span class="r03-right-kicker">${esc(task.code)} / ${esc(cat.name)} / ${esc(task.subcategory)}</span><h2>${esc(task.name)}</h2></div><div class="r03-right-progress"><b>${tp.pct}<small>%</small></b><span>验收 ${pctText(tp)}</span></div></div>
            <div class="r03-right-deliver"><div class="r03-responsible"><span>责任单位</span>${GW.unique(task.nodes.flatMap((n) => n.units)).map((u) => `<em>${esc(u)}</em>`).join("")}</div><div class="r03-responsible"><span>责任人</span>${GW.unique(task.nodes.flatMap((n) => n.owners)).map((o) => `<em>${esc(GW.shortOwner(o))}</em>`).join("")}</div></div>
            <div class="r03-nodes">${nodesHTML}</div>
            <div class="r03-right-foot"><span>${task.nodes.some((n) => n.status === "delayed") ? "有节点延期，需先看验收缺口" : "按节点逐条确认，状态由验收结果推导"}</span><span>${data.referenceMonth.replace("-", ".")} 基准</span></div>
          </section>
        </div>
      </main>
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // R04 验收台
  // ---------------------------------------------------------------------------
  function renderR04(data, ctx) {
    const ui = ctx.ui;
    let task = taskById(data, ui.task || "rt1");
    let node = task.nodes.find((n) => n.id === ui.node) || task.nodes[0];
    const sum = overall(data);
    const tp = taskProgress(task);
    const np = GW.progressOf(node.acceptance);
    const indexHTML = data.categories.map((cat) => {
      const tasks = data.tasks.filter((t) => t.categoryId === cat.id);
      return `<div class="r04-index-group"><div class="r04-index-cat"><span class="cat-dot cat-${cat.id}"></span>${esc(cat.name)}<em>${tasks.length}</em></div>${tasks.map((t) => {
        const p = taskProgress(t);
        return `<button type="button" class="r04-index-task ${t.id === task.id ? "is-active" : ""}" data-rpick-task="${t.id}"><span><b>${esc(t.code)}</b>${esc(t.name)}</span><em>${pctText(p)}</em><i>${progressBar(p.pct)}</i></button>`;
      }).join("")}</div>`;
    }).join("");
    const nodeList = task.nodes.map((n) => {
      const p = GW.progressOf(n.acceptance);
      return `<button type="button" class="r04-node-item ${n.id === node.id ? "is-active" : ""}" data-rpick-node="${n.id}"><span class="r04-node-index">${task.code}.${n.index}</span><span class="r04-node-copy"><b>${esc(n.name)}</b><small>${GW.monthLabel(n.due)} · 验收 ${pctText(p)}</small></span>${statusChip(n.status)}${ico("chevron-right", 15)}</button>`;
    }).join("");
    const checks = node.acceptance.map((item, i) => {
      const text = ctx.edit
        ? rEd(ctx, item.text, `data-rnode="${node.id}" data-rfield="accept" data-ri="${i}"`, "r04-acc-text")
        : `<span class="r04-acc-text">${esc(item.text)}</span>`;
      return `<label class="r04-check ${item.done ? "is-done" : ""}"><input type="checkbox" data-rcheck="${node.id}" data-ri="${i}" ${item.done ? "checked" : ""} ${ctx.edit ? "" : "disabled"}><span class="r04-checkbox">${ico("check", 15)}</span>${text}</label>`;
    }).join("");
    return `<div class="r-root r04 ${ctx.edit ? "gw-editing" : ""}">
      <header class="r04-head">
        <div class="r04-top"><div class="r04-brand"><span class="brand-mark lime">文</span><b>公文助手</b><span>工作计划 <i>/</i> 验收台</span></div><div class="r04-top-actions">${ctx.edit ? `<span class="edit-note dark-note-lime">${ico("edit", 13)}右侧直接勾选编辑</span>` : ""}<button type="button" class="btn btn-lime-line btn-sm" data-rprint>${ico("download", 14)}打印</button></div></div>
        <div class="r04-title-row"><div>${rDocTitle(ctx, "r04-title")}<p>${esc(data.period)} <span>·</span> 验收标准是节点完成的唯一依据</p></div><div class="r04-summary"><span>全部验收条目</span><b>${sum.done}<small> / ${sum.total}</small></b>${progressBar(sum.pct, "r04-summary-bar")}<em>${sum.nodes} 个节点 · ${sum.tasks} 项任务</em></div></div>
      </header>
      <main class="r04-main">
        <aside class="r04-index"><div class="r04-panel-label"><span>任务索引</span><em>${sum.tasks} 项</em></div>${indexHTML}<div class="r04-index-note">${ico("clipboard", 15)}<p>节点状态不手填。<br>勾选几条验收，就推进到哪一步。</p></div></aside>
        <section class="r04-nodes"><div class="r04-panel-label"><span>节点列表</span><em>${task.subcategory}</em></div><h2>${esc(task.name)}</h2><p class="r04-task-meta"><span class="cat-dot cat-${task.categoryId}"></span>${esc(catById(data, task.categoryId).name)} · 验收 ${tp.done}/${tp.total}</p><div class="r04-taskbar">${progressBar(tp.pct, "r04-progress")}</div><div class="r04-node-list">${nodeList}</div><div class="r04-nodes-foot"><span>节点任务</span><p>${esc(task.nodes[task.nodes.length - 1].deliverable)}</p></div></section>
        <section class="r04-work">
          <div class="r04-work-top"><div><span class="r04-work-kicker">节点 ${task.code}.${node.index} <i>·</i> ${esc(task.nodes.length > 1 ? `${task.nodes.length} 个节点中的第 ${node.index} 个` : "单节点任务")}</span><h2 class="r04-node-title">${rEd(ctx, node.name, `data-rnode="${node.id}" data-rfield="name"`, "r04-node-name", true)}</h2></div><div class="r04-work-status">${statusChip(node.status)}<span>${GW.monthLabel(node.due, "cn")}</span>${ctx.edit ? `<input type="month" class="r-month-input" data-rduedate="${node.id}" value="${node.due}" aria-label="到期月份">` : ""}</div></div>
          <div class="r04-progress-card"><div class="r04-progress-head"><span>验收达成</span><b>${np.pct}<small>%</small></b><em>${np.done} / ${np.total} 条</em></div>${progressBar(np.pct, "r04-bigbar")}<div class="r04-progress-nodes"><span class="${np.done > 0 ? "is-on" : ""}">条目 ${np.total ? 1 : 0}</span><span class="${np.done > 1 ? "is-on" : ""}">条目 ${np.total > 1 ? 2 : 0}</span><em>${node.status === "done" ? "全部达成，可验收" : node.status === "delayed" ? "已过节点月，仍有缺口" : np.done > 0 ? "推进中" : "尚未开始"}</em></div></div>
          <div class="r04-work-section"><span class="r04-work-label">成果形式</span><p class="r04-deliverable">${rEd(ctx, node.deliverable, `data-rnode="${node.id}" data-rfield="deliverable"`, "r04-deliverable-text")}</p></div>
          <div class="r04-work-section r04-accept-section"><div class="r04-accept-head"><div><span class="r04-work-label">验收清单</span><h3>逐条确认，才算过关</h3></div><em>${ctx.edit ? "勾选即保存" : "只读模式"}</em></div><div class="r04-checklist">${checks}</div>${ctx.edit ? `<button type="button" class="r-add-btn dark" data-radd="${node.id}">${ico("plus", 15)}添加一条验收标准</button>` : `<p class="r04-readhint">${ico("edit", 14)}点击下方“编辑”，即可逐条勾选或修改标准。</p>`}</div>
          <div class="r04-work-foot"><div class="r04-people"><span>责任单位</span>${node.units.map((u) => `<em>${esc(u)}</em>`).join("")}</div><div class="r04-people"><span>责任人</span>${ownersMini(node.owners)}<b>${esc(node.owners.map(GW.shortOwner).join("、"))}</b></div></div>
        </section>
      </main>
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // R05 责任矩阵
  // ---------------------------------------------------------------------------
  function renderR05(data, ctx) {
    const ui = ctx.ui;
    const owners = ownerList(data);
    const refs = allNodes(data);
    const assignmentCount = refs.reduce((n, { node }) => n + node.owners.length, 0);
    const rows = owners.map((owner) => {
      const entries = [];
      for (const ref of refs) {
        const idx = ref.node.owners.findIndex((full) => GW.shortOwner(full) === owner.short);
        if (idx >= 0) entries.push({ ref, primary: idx === 0 });
      }
      entries.sort((a, b) => a.ref.node.due.localeCompare(b.ref.node.due));
      const primary = entries.filter((e) => e.primary).length;
      const coop = entries.length - primary;
      return `<div class="r05-row">
        <div class="r05-person"><span class="avatar lg" style="background:${GW.ownerColor(owner.full)}">${esc(owner.short.slice(-1))}</span><div><h2>${esc(owner.short)}</h2><p>${esc(owner.role)}</p><small>主责 ${primary} <i>·</i> 协作 ${coop}</small></div></div>
        <div class="r05-track">${entries.map(({ ref, primary: isPrimary }) => `<button type="button" class="r05-node cat-${ref.category.id} ${isPrimary ? "is-primary" : "is-coop"} ${ui.drawer === ref.node.id ? "is-selected" : ""} status-${ref.node.status}" style="left:${monthPercent(ref.node)}%" data-open-node="${ref.node.id}" title="${esc(ref.task.code)}.${ref.node.index} ${esc(ref.node.name)}&#10;${GW.monthLabel(ref.node.due, "cn")} · ${stateWord(ref.node.status)} · ${isPrimary ? "主责" : "协作"}"><b>${esc(ref.task.code)}.${ref.node.index}</b><i class="r-dot r-dot-${ref.node.status}"></i></button>`).join("")}</div>
      </div>`;
    }).join("");
    return `<div class="r-root r05 ${ctx.edit ? "gw-editing" : ""}">
      <header class="r05-head">
        <div class="r05-top"><div class="r05-brand"><span class="brand-mark coral">文</span><b>公文助手</b><span>工作计划 <i>/</i> 责任矩阵</span></div><div class="r05-top-actions">${ctx.edit ? `<span class="edit-note coral-note">${ico("edit", 13)}点击节点编辑</span>` : ""}<button type="button" class="btn btn-quiet btn-sm" data-rprint>${ico("download", 14)}打印</button></div></div>
        <div class="r05-title-row"><div>${rDocTitle(ctx, "r05-title")}<p>${esc(data.period)} <span>·</span> 谁在哪个月，接过哪一件重点任务</p></div><div class="r05-summary"><div><b>${assignmentCount}</b><span>人次分工</span></div><i></i><div><b>${refs.length}</b><span>个节点</span></div><i></i><div><b>${owners.length}</b><span>位责任人</span></div></div></div>
        <div class="r05-legend"><span><i class="r05-key is-primary"></i>主责节点</span><span><i class="r05-key is-coop"></i>协作节点</span><em>同一节点有多位责任人时，在所有相关人栏内出现</em></div>
      </header>
      <main class="r05-main">
        <section class="r05-board">
          <div class="r05-matrix">
            <div class="r05-month-head"><div class="r05-person-label">责任人 / 角色</div><div>${monthHeader()}</div></div>
            ${rows}
            <div class="r05-cats"><span class="r05-person-label">类别</span><div>${data.categories.map((cat) => `<span><i class="cat-dot cat-${cat.id}"></i>${esc(cat.name)}</span>`).join("")}</div></div>
          </div>
          <footer class="r05-foot"><span>${ico("users", 14)}实心为主责、描边为协作；颜色表示状态：绿=完成、蓝=推进、灰=待启、红=延期。</span><span>演示基准：${data.referenceMonth.replace("-", ".")}</span></footer>
        </section>
      </main>
      ${nodeDrawer(data, ctx)}
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // R06 任务树
  // ---------------------------------------------------------------------------
  function renderR06(data, ctx) {
    const ui = ctx.ui;
    const sum = overall(data);
    const openTasks = ui.openTasks || [];
    const openNodes = ui.openNodes || [];
    const visibleCats = ui.cat === "all" ? data.categories : [catById(data, ui.cat)];
    const chapters = visibleCats.map((cat) => {
      const chapterNo = String(data.categories.indexOf(cat) + 1).padStart(2, "0");
      const tasks = data.tasks.filter((t) => t.categoryId === cat.id);
      const catDone = tasks.reduce((n, t) => n + taskProgress(t).done, 0);
      const catTotal = tasks.reduce((n, t) => n + taskProgress(t).total, 0);
      const catNodes = tasks.reduce((n, t) => n + t.nodes.length, 0);
      const taskHTML = tasks.map((task) => {
        const p = taskProgress(task);
        const nodeHTML = task.nodes.map((node) => {
          const np = GW.progressOf(node.acceptance);
          const open = openNodes.includes(node.id);
          return `<details class="r06-node" data-r06-node="${node.id}" ${open ? "open" : ""}>
            <summary data-rtoggle-node="${node.id}"><span class="r06-node-code">${esc(task.code)}.${node.index}</span><span class="r06-node-name">${esc(node.name)}</span><span class="r06-node-due">${GW.monthLabel(node.due, "dot")}</span>${statusChip(node.status)}<span class="r06-node-count">验收 ${pctText(np)}</span>${ico("chevron-down", 15, 1.6)}</summary>
            <div class="r06-node-body">
              ${ctx.edit ? `<div class="r06-editfield"><span>节点任务</span>${rEd(ctx, node.name, `data-rnode="${node.id}" data-rfield="name"`, "r06-edit-name", true)}</div>` : ""}
              <div class="r06-node-grid">
                <div class="r06-fact"><span>时间节点</span>${ctx.edit ? `<input type="month" class="r-month-input" data-rduedate="${node.id}" value="${node.due}" aria-label="到期月份">` : `<b>${GW.monthLabel(node.due, "cn")}</b>`}</div>
                <div class="r06-fact r06-fact-wide"><span>成果形式</span><p>${rEd(ctx, node.deliverable, `data-rnode="${node.id}" data-rfield="deliverable"`, "r06-fact-text")}</p></div>
                <div class="r06-fact r06-fact-accept"><span>验收标准</span><div class="r06-checks">${acceptanceList(node, ctx, "r06")}</div>${ctx.edit ? `<button type="button" class="r-add-btn dark" data-radd="${node.id}">${ico("plus", 14)}添加验收标准</button>` : ""}</div>
              </div>
              <div class="r06-node-foot"><div><span>责任单位</span>${node.units.map((u) => `<em>${esc(u)}</em>`).join("")}</div><div><span>责任人</span>${ownersMini(node.owners)}<b>${esc(node.owners.map(GW.shortOwner).join("、"))}</b></div></div>
            </div>
          </details>`;
        }).join("");
        return `<details class="r06-task" data-r06-task="${task.id}" ${openTasks.includes(task.id) ? "open" : ""}>
          <summary data-rtoggle-task="${task.id}"><span class="r06-task-code">${esc(task.code)}</span><div class="r06-task-copy"><h3>${esc(task.name)}</h3><p>${esc(task.subcategory)} <i>·</i> ${task.nodes.length} 个节点</p></div><div class="r06-task-progress">${progressBar(p.pct)}<span>${pctText(p)}</span></div><span class="r06-task-count">${p.pct}%</span>${ico("chevron-down", 17, 1.6)}</summary>
          <div class="r06-task-body"><div class="r06-task-thread"></div>${nodeHTML}</div>
        </details>`;
      }).join("");
      return `<section class="r06-chapter">
        <header class="r06-chapter-head"><span class="r06-chapter-ordinal">${chapterNo}</span><div><h2>${esc(cat.name)}</h2><p>${tasks.length} 项重点任务 <i>·</i> ${catNodes} 个节点</p></div><div class="r06-chapter-stat"><span>验收 ${catDone}/${catTotal}</span>${progressBar(catTotal ? Math.round(catDone / catTotal * 100) : 0, "r06-chapter-bar")}</div></header>
        <div class="r06-tasks">${taskHTML}</div>
      </section>`;
    }).join("");
    return `<div class="r-root r06 ${ctx.edit ? "gw-editing" : ""}">
      <header class="r06-head">
        <div class="r06-top"><div class="r06-brand"><span class="brand-mark amber">文</span><b>公文助手</b><span>工作计划 <i>/</i> 任务树</span></div><div class="r06-top-actions">${ctx.edit ? `<span class="edit-note warm-note">${ico("edit", 13)}展开节点后直接编辑</span>` : ""}<button type="button" class="btn btn-quiet btn-sm" data-rexpand="all">${ico("chevron-down", 14)}全部展开</button><button type="button" class="btn btn-quiet btn-sm" data-rexpand="none">${ico("chevron-up", 14)}全部收起</button><button type="button" class="btn btn-quiet btn-sm" data-rprint>${ico("download", 14)}打印</button></div></div>
        <div class="r06-title-row"><div>${rDocTitle(ctx, "r06-title")}<p>${esc(data.period)} <span>·</span> 类别、任务、节点，一层层展开</p></div>${catTabs(ctx, { all: true, cls: "r06-tabs" })}</div>
      </header>
      <main class="r06-main">
        <div class="r06-outline">${chapters}</div>
        <footer class="r06-foot"><span>${ico("book", 15)}共 ${sum.nodes} 个节点、${sum.total} 条验收标准，当前达成 ${sum.done} 条</span><span>展开到节点，逐条确认；收起后只看结构。</span></footer>
      </main>
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // R07 推进看板
  // ---------------------------------------------------------------------------
  function renderR07(data, ctx) {
    const ui = ctx.ui;
    const sum = overall(data);
    const refs = allNodes(data).filter(({ category }) => ui.cat === "all" || category.id === ui.cat);
    const columns = [
      { id: "todo", hint: "尚未启动的节点", icon: "circle" },
      { id: "doing", hint: "验收正在推进", icon: "clock" },
      { id: "done", hint: "验收条目全部达成", icon: "circle-check" },
      { id: "delayed", hint: "过了节点月仍未闭环", icon: "alert" }
    ];
    const colsHTML = columns.map((col) => {
      const items = refs.filter(({ node }) => node.status === col.id).sort((a, b) => a.node.due.localeCompare(b.node.due));
      const cards = items.map(({ node, task, category }) => {
        const p = GW.progressOf(node.acceptance);
        return `<article class="r07-card r07-${col.id}" data-open-node="${node.id}" tabindex="0">
          <div class="r07-card-top"><span class="r07-cat cat-${category.id}"><i class="cat-dot cat-${category.id}"></i>${esc(category.short)}</span><span class="r07-card-code">${esc(task.code)}.${node.index}</span><span class="r07-card-due">${GW.monthLabel(node.due, "dot")}</span></div>
          <h3>${esc(node.name)}</h3>
          <p class="r07-card-task">${esc(task.name)}</p>
          <div class="r07-card-progress">${progressBar(p.pct)}<span>验收 ${pctText(p)}</span></div>
          <div class="r07-card-foot">${ownersMini(node.owners, 3)}<span>${esc(node.units[0])}${node.units.length > 1 ? ` +${node.units.length - 1}` : ""}</span>${col.id === "delayed" ? `<em>${ico("alert", 12)}卡在验收</em>` : ""}</div>
        </article>`;
      }).join("");
      return `<section class="r07-column r07-column-${col.id}">
        <header class="r07-col-head"><div><span class="r07-col-dot"></span><h2>${GW.roadStatus[col.id].label}</h2><b>${items.length}</b></div><p>${col.hint}</p></header>
        <div class="r07-cards">${cards || `<div class="r07-empty"><span>${ico(col.icon, 22)}</span><p>这一列暂时为空</p></div>`}</div>
      </section>`;
    }).join("");
    return `<div class="r-root r07 ${ctx.edit ? "gw-editing" : ""}">
      <header class="r07-head">
        <div class="r07-top"><div class="r07-brand"><span class="brand-mark teal">文</span><b>公文助手</b><span>工作计划 <i>/</i> 推进看板</span></div><div class="r07-top-actions">${ctx.edit ? `<span class="edit-note teal-note">${ico("edit", 13)}点卡片编辑 · 勾选后自动移位</span>` : ""}<button type="button" class="btn btn-quiet btn-sm" data-rprint>${ico("download", 14)}打印</button></div></div>
        <div class="r07-title-row"><div>${rDocTitle(ctx, "r07-title")}<p>${esc(data.period)} <span>·</span> 12 个节点按验收状态分列，延期项单独露出</p></div><div class="r07-summary"><div class="r07-summary-pct"><span>整体验收</span><b>${sum.pct}<small>%</small></b></div>${progressBar(sum.pct, "r07-summary-bar")}<span class="r07-summary-note">${sum.done} / ${sum.total} 条达成</span></div></div>
        <div class="r07-filter-row">${catTabs(ctx, { all: true, cls: "r07-tabs" })}<span class="r07-filter-note">共 ${refs.length} 个节点 · ${data.referenceMonth.replace("-", ".")} 基准</span></div>
      </header>
      <main class="r07-board">${colsHTML}</main>
      ${nodeDrawer(data, ctx)}
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // R08 时间河
  // ---------------------------------------------------------------------------
  function renderR08(data, ctx) {
    const ui = ctx.ui;
    const refs = allNodes(data).sort((a, b) => {
      const d = a.node.due.localeCompare(b.node.due);
      return d || a.task.code.localeCompare(b.task.code) || a.node.index - b.node.index;
    });
    const selected = refs.find(({ node }) => node.id === ui.node) || refs[0];
    const groups = [];
    refs.forEach((ref, index) => {
      const [year, month] = ref.node.due.split("-");
      const qKey = `${year}-Q${GW.quarterOf(ref.node.due)}`;
      let group = groups.find((g) => g.key === qKey);
      if (!group) {
        group = { key: qKey, year, quarter: GW.quarterOf(ref.node.due), items: [] };
        groups.push(group);
      }
      group.items.push({ ref, index });
    });
    const qNames = ["第一季度", "第二季度", "第三季度", "第四季度"];
    const timeline = groups.map((group) => `<div class="r08-quarter"><div class="r08-qhead"><span>${group.year}</span><b>${qNames[group.quarter - 1]}</b><em>${group.items.length} 个节点</em></div>${group.items.map(({ ref, index }) => {
      const { node, task, category } = ref;
      const side = index % 2 === 0 ? "left" : "right";
      const ticket = `<button type="button" class="r08-ticket cat-${category.id} ${selected.node.id === node.id ? "is-selected" : ""}" data-rpick-node="${node.id}" title="${esc(node.name)}"><span class="r08-ticket-top"><i class="cat-dot cat-${category.id}"></i><span>${esc(task.code)}.${node.index}</span><em>${esc(category.name)}</em>${statusDot(node.status)}</span><b>${esc(node.name)}</b><small>${esc(task.name)}</small></button>`;
      return `<div class="r08-row ${side}"><div class="r08-half r08-half-left">${side === "left" ? ticket : ""}</div><div class="r08-axis"><span class="r08-month">${String(Number(node.due.split("-")[1])).padStart(2, "0")}</span><i class="r08-pin r08-pin-${node.status}"></i><em>${node.due.slice(2).replace("-", ".")}</em></div><div class="r08-half r08-half-right">${side === "right" ? ticket : ""}</div></div>`;
    }).join("")}</div>`).join("");
    const node = selected.node;
    const task = selected.task;
    const category = selected.category;
    const p = GW.progressOf(node.acceptance);
    const sum = overall(data);
    const inspectorChecks = node.acceptance.map((item, i) => {
      const text = ctx.edit
        ? rEd(ctx, item.text, `data-rnode="${node.id}" data-rfield="accept" data-ri="${i}"`, "r08-acc-text")
        : `<span class="r08-acc-text">${esc(item.text)}</span>`;
      return `<label class="r08-check ${item.done ? "is-done" : ""}"><input type="checkbox" data-rcheck="${node.id}" data-ri="${i}" ${item.done ? "checked" : ""} ${ctx.edit ? "" : "disabled"}><span class="r08-checkbox">${ico("check", 13)}</span>${text}</label>`;
    }).join("");
    return `<div class="r-root r08 ${ctx.edit ? "gw-editing" : ""}">
      <header class="r08-head">
        <div class="r08-top"><div class="r08-brand"><span class="brand-mark rust">文</span><b>公文助手</b><span>工作计划 <i>/</i> 时间河</span></div><div class="r08-top-actions">${ctx.edit ? `<span class="edit-note rust-note">${ico("edit", 13)}右侧手记可编辑</span>` : ""}<button type="button" class="btn btn-quiet btn-sm" data-rprint>${ico("download", 14)}打印</button></div></div>
        <div class="r08-title-row"><div>${rDocTitle(ctx, "r08-title")}<p>${esc(data.period)} <span>·</span> 顺着一条河，看遍十六个月的督办节奏</p></div><div class="r08-stats"><span><b>${sum.nodes}</b> 个节点</span><i></i><span><b>${sum.pct}%</b> 验收达成</span><i></i><span><b>${sum.counts.delayed}</b> 个延期</span></div></div>
      </header>
      <main class="r08-main">
        <section class="r08-timeline" aria-label="年度时间河">${timeline}</section>
        <aside class="r08-inspector">
          <div class="r08-insp-head"><span class="r08-insp-kicker"><i class="cat-dot cat-${category.id}"></i>${esc(category.name)} · 节点 ${task.code}.${node.index}</span><span class="r08-insp-close">${ico("book", 16)}节点手记</span></div>
          <h2>${rEd(ctx, node.name, `data-rnode="${node.id}" data-rfield="name"`, "r08-insp-title", true)}</h2>
          <div class="r08-insp-sub">${esc(task.name)}</div>
          <div class="r08-insp-statusline">${statusChip(node.status)}<span>${GW.monthLabel(node.due, "cn")}</span>${ctx.edit ? `<input type="month" class="r-month-input dark-input" data-rduedate="${node.id}" value="${node.due}" aria-label="到期月份">` : ""}</div>
          <div class="r08-insp-progress"><div><span>验收达成</span><b>${p.done}<small> / ${p.total}</small></b><em>${p.pct}%</em></div>${progressBar(p.pct, "r08-insp-bar")}</div>
          <div class="r08-insp-section"><span>成果形式</span><p>${rEd(ctx, node.deliverable, `data-rnode="${node.id}" data-rfield="deliverable"`, "r08-insp-text")}</p></div>
          <div class="r08-insp-section"><div class="r08-insp-sechead"><span>验收标准</span><em>${p.total} 条</em></div><div class="r08-insp-checks">${inspectorChecks}</div>${ctx.edit ? `<button type="button" class="r-add-btn inspector" data-radd="${node.id}">${ico("plus", 14)}添加验收标准</button>` : ""}</div>
          <div class="r08-insp-people"><div><span>责任单位</span><p>${node.units.map((u) => `<em>${esc(u)}</em>`).join("")}</p></div><div><span>责任人</span><p>${ownersMini(node.owners)}<b>${esc(node.owners.map(GW.shortOwner).join("、"))}</b></p></div></div>
          <div class="r08-insp-foot"><span>${ctx.edit ? "编辑中 · 勾选后节点状态自动重算" : "节点状态由验收条目自动推导"}</span></div>
        </aside>
      </main>
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // R09 质量门
  // ---------------------------------------------------------------------------
  function renderR09(data, ctx) {
    const ui = ctx.ui;
    const sum = overall(data);
    const chains = data.tasks.map((task) => {
      const p = taskProgress(task);
      const nodes = task.nodes.map((node, i) => {
        const np = GW.progressOf(node.acceptance);
        const segs = node.acceptance.map((item) => `<i class="${item.done ? "is-on" : ""}"></i>`).join("");
        const gate = `<button type="button" class="r09-gate gate-${node.status} ${ui.drawer === node.id ? "is-selected" : ""}" data-open-node="${node.id}" title="${esc(node.name)}">
          <span class="r09-gate-top"><b>${esc(task.code)}.${node.index}</b><span>${GW.monthLabel(node.due, "dot")}</span><i class="r-dot r-dot-${node.status}"></i></span>
          <strong>${esc(node.name)}</strong>
          <span class="r09-gate-bottom"><span class="r09-segs">${segs}</span><em>${pctText(np)}</em></span>
        </button>`;
        return i < task.nodes.length - 1 ? gate + `<span class="r09-connector" aria-hidden="true"><i></i>${ico("chevron-right", 15)}</span>` : gate;
      }).join("");
      const category = catById(data, task.categoryId);
      return `<article class="r09-chain">
        <header class="r09-chain-head"><span class="r09-chain-code">${esc(task.code)}</span><div><h2>${esc(task.name)}</h2><p><i class="cat-dot cat-${task.categoryId}"></i>${esc(category.name)} <span>·</span> ${esc(task.subcategory)} <span>·</span> ${task.nodes.length} 道关</p></div><div class="r09-chain-progress"><b>${p.done}<small>/${p.total}</small></b><span>验收</span></div></header>
        <div class="r09-gates">${nodes}</div>
        <footer class="r09-chain-foot"><span>成果</span><p>${esc(task.nodes[task.nodes.length - 1].deliverable)}</p></footer>
      </article>`;
    }).join("");
    return `<div class="r-root r09 ${ctx.edit ? "gw-editing" : ""}">
      <header class="r09-head"><div class="r09-top"><div class="r09-brand"><span class="brand-mark blue">文</span><b>公文助手</b><span>工作计划 <i>/</i> 质量门</span></div><div class="r09-top-actions">${ctx.edit ? `<span class="edit-note blue-note">${ico("edit", 13)}点击关卡打开编辑</span>` : ""}<button type="button" class="btn btn-quiet btn-sm" data-rprint>${ico("download", 14)}打印</button></div></div><div class="r09-title-row"><div>${rDocTitle(ctx, "r09-title")}<p>${esc(data.period)} <span>·</span> 每项任务是一条过关链，差几条验收一目了然</p></div><div class="r09-legend"><span><i class="r-dot r-dot-done"></i>已过关</span><span><i class="r-dot r-dot-doing"></i>过关中</span><span><i class="r-dot r-dot-todo"></i>未开启</span><span><i class="r-dot r-dot-delayed"></i>卡在门口</span><em>整体 ${sum.done}/${sum.total} 条</em></div></div></header>
      <main class="r09-main">
        <div class="r09-grid">${chains}</div>
        <footer class="r09-foot"><span>${ico("flag", 14)}验收条目全部勾选，关卡才会闭合。</span><span>状态自动推导 · ${sum.counts.delayed} 个节点延期</span></footer>
      </main>
      ${nodeDrawer(data, ctx)}
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // R10 可编辑网格
  // ---------------------------------------------------------------------------
  function renderR10(data, ctx) {
    const ui = ctx.ui;
    const density = ui.density || "compact";
    const sum = overall(data);
    const visibleCats = ui.cat === "all" ? data.categories : [catById(data, ui.cat)];
    const body = visibleCats.map((cat) => {
      const tasks = data.tasks.filter((t) => t.categoryId === cat.id);
      const catP = tasks.reduce((acc, t) => { const p = taskProgress(t); acc.done += p.done; acc.total += p.total; return acc; }, { done: 0, total: 0 });
      const catRows = tasks.map((task) => {
        const tp = taskProgress(task);
        return task.nodes.map((node, ni) => {
          const p = GW.progressOf(node.acceptance);
          const checks = node.acceptance.map((item, i) => `<label class="r10-check ${item.done ? "is-done" : ""}"><input type="checkbox" data-rcheck="${node.id}" data-ri="${i}" ${item.done ? "checked" : ""} ${ctx.edit ? "" : "disabled"}><span>${ctx.edit ? rEd(ctx, item.text, `data-rnode="${node.id}" data-rfield="accept" data-ri="${i}"`, "r10-acc-edit") : esc(item.text)}</span></label>`).join("");
          const taskCell = `<th rowspan="${task.nodes.length}" class="r10-task-cell"><div class="r10-task-top"><span class="r10-task-code">${esc(task.code)}</span>${progressBar(tp.pct, "r10-taskbar")}</div><b>${esc(task.name)}</b><span class="r10-task-sub">${esc(task.subcategory)} · 验收 ${pctText(tp)}</span></th>`;
          return `<tr class="r10-row" data-open-node="${node.id}">${ni === 0 ? taskCell : ""}
            <td class="r10-node-cell"><div class="r10-node-top"><span>${esc(task.code)}.${node.index}</span><em>${GW.monthLabel(node.due, "dot")}</em></div><div class="r10-node-name">${ctx.edit ? rEd(ctx, node.name, `data-rnode="${node.id}" data-rfield="name"`, "r10-node-edit", true) : esc(node.name)}</div></td>
            <td class="r10-deliver"><span class="r10-deliver-text">${ctx.edit ? rEd(ctx, node.deliverable, `data-rnode="${node.id}" data-rfield="deliverable"`, "r10-deliver-edit") : esc(node.deliverable)}</span></td>
            <td class="r10-accept"><div class="r10-checks">${checks}</div></td>
            <td class="r10-owner"><div class="r10-units">${node.units.map((u) => `<span>${esc(u)}</span>`).join("")}</div><div class="r10-owners">${ownersMini(node.owners, 4)}<em>${esc(node.owners.map(GW.shortOwner).join("、"))}</em></div></td>
            <td class="r10-progress-cell"><b>${pctText(p)}</b>${progressBar(p.pct)}</td>
          </tr>`;
        }).join("");
      }).join("");
      return `<tr class="r10-cat-row"><td colspan="6"><span><i class="cat-dot cat-${cat.id}"></i>${esc(cat.name)}</span><em>${tasks.length} 项任务</em><i></i><small>验收 ${catP.done}/${catP.total}</small></td></tr>${catRows}`;
    }).join("");
    return `<div class="r-root r10 density-${density} ${ctx.edit ? "gw-editing" : ""}">
      <header class="r10-head">
        <div class="r10-top"><div class="r10-brand"><span class="brand-mark green">文</span><b>公文助手</b><span>工作计划 <i>/</i> 可编辑网格</span></div><div class="r10-top-actions">${ctx.edit ? `<span class="edit-note green-note">${ico("edit", 13)}点击单元格编辑，右侧展开详情</span>` : ""}<div class="r10-density" role="group" aria-label="表格密度"><button type="button" data-rdensity="compact" class="${density === "compact" ? "is-active" : ""}">紧凑</button><button type="button" data-rdensity="comfortable" class="${density === "comfortable" ? "is-active" : ""}">舒展</button></div><button type="button" class="btn btn-quiet btn-sm" data-rprint>${ico("download", 14)}打印</button></div></div>
        <div class="r10-title-row"><div>${rDocTitle(ctx, "r10-title")}<p>${esc(data.period)} <span>·</span> ${sum.tasks} 项任务 · ${sum.nodes} 个节点 · 验收 ${sum.done}/${sum.total}</p></div>${catTabs(ctx, { all: true, cls: "r10-tabs" })}</div>
      </header>
      <main class="r10-main">
        <div class="r10-card">
          <div class="r10-scroll">
            <table class="r10-table">
              <colgroup><col style="width:18%"><col style="width:21%"><col style="width:19%"><col style="width:22%"><col style="width:15%"><col style="width:5%"></colgroup>
              <thead><tr><th>重点任务</th><th>节点任务 / 时间</th><th>成果形式</th><th>检验标准</th><th>责任单位 · 责任人</th><th>验收</th></tr></thead>
              <tbody>${body}</tbody>
            </table>
          </div>
          <footer class="r10-foot"><span>${ico("edit", 14)}${ctx.edit ? "带细线处可直接修改，表格内可上下滚动；验收状态自动重算。" : "点任一行查看详情；表格内可上下滚动查看全部 12 个节点。"}</span><span>${density === "compact" ? "紧凑视图" : "舒展视图"} · 验收条目 ${sum.total} 条</span></footer>
        </div>
      </main>
      ${nodeDrawer(data, ctx)}
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // Shared interaction binder
  // ---------------------------------------------------------------------------
  function bindRoadmap(root, ctx, api, id) {
    const data = ctx.data;
    const ui = ctx.ui;

    function selectedTaskForCat(catId) {
      const tasks = data.tasks.filter((t) => !catId || catId === "all" || t.categoryId === catId);
      return tasks[0] || data.tasks[0];
    }

    root.onclick = (event) => {
      const target = event.target;
      if (target.classList && target.classList.contains("gw-overlay")) {
        ui.drawer = null;
        api.refresh();
        return;
      }
      const close = target.closest("[data-rclose]");
      if (close) {
        ui.drawer = null;
        api.refresh();
        return;
      }
      if (target.closest("[data-enter-edit]")) {
        const editBtn = document.querySelector('.gw-dock [data-dock-mode="edit"]');
        if (editBtn) editBtn.click();
        return;
      }
      if (target.closest("[data-rprint]")) {
        window.print();
        return;
      }
      const add = target.closest("[data-radd]");
      if (add) {
        const ref = nodeById(data, add.dataset.radd);
        if (ref) {
          nodeById(data, add.dataset.radd).node.acceptance.push({ text: "新增验收标准", done: false });
          recalcNode(ref.node, data);
          api.save();
          api.refresh();
        }
        return;
      }

      if (id === "r06" && target.closest("summary[data-rtoggle-task], summary[data-rtoggle-node]")) {
        window.setTimeout(() => {
          ui.openTasks = Array.from(root.querySelectorAll("details.r06-task[open]")).map((el) => el.dataset.r06Task);
          ui.openNodes = Array.from(root.querySelectorAll("details.r06-node[open]")).map((el) => el.dataset.r06Node);
        }, 0);
        return;
      }
      const expand = target.closest("[data-rexpand]");
      if (expand) {
        const mode = expand.dataset.rexpand;
        ui.openTasks = mode === "all" ? data.tasks.map((t) => t.id) : [];
        ui.openNodes = mode === "all" ? allNodes(data).map(({ node }) => node.id) : [];
        api.refresh();
        return;
      }

      const open = target.closest("[data-open-node]");
      if (open) {
        if (target.closest("input, label, [contenteditable='true'], a")) return;
        const innerButton = target.closest("button");
        if (innerButton && innerButton !== open) return;
        if (open.dataset.rmonth) ui.month = open.dataset.rmonth;
        ui.drawer = open.dataset.openNode;
        api.refresh();
        return;
      }

      const catBtn = target.closest("[data-rcat]");
      if (catBtn) {
        ui.cat = catBtn.dataset.rcat;
        if (id === "r03") {
          ui.cat = catBtn.dataset.rcat === "all" ? "course" : catBtn.dataset.rcat;
          const first = data.tasks.find((t) => t.categoryId === ui.cat);
          if (first) ui.task = first.id;
        }
        if (id === "r04") {
          const first = selectedTaskForCat(ui.cat);
          ui.task = first.id;
          const preferred = first.nodes.find((n) => n.status === "delayed" || n.status === "doing") || first.nodes[0];
          ui.node = preferred.id;
        }
        if (id === "r06") {
          const first = selectedTaskForCat(ui.cat);
          ui.openTasks = [first.id];
          ui.openNodes = [first.nodes[0].id];
        }
        ui.drawer = null;
        api.refresh();
        return;
      }

      if (id === "r02") {
        const yearBtn = target.closest("[data-ryear]");
        if (yearBtn) {
          ui.year = yearBtn.dataset.ryear;
          const list = refsForYear(data, ui.year);
          ui.month = list[0] ? list[0].node.due : `${ui.year}-01`;
          ui.drawer = null;
          api.refresh();
          return;
        }
        const monthBtn = target.closest("[data-rmonth]");
        if (monthBtn) {
          ui.month = monthBtn.dataset.rmonth;
          api.refresh();
          return;
        }
      }

      const pickTask = target.closest("[data-rpick-task]");
      if (pickTask) {
        if (id === "r03") {
          ui.task = pickTask.dataset.rpickTask;
          api.refresh();
          return;
        }
        if (id === "r04") {
          const task = taskById(data, pickTask.dataset.rpickTask);
          ui.task = task.id;
          const preferred = task.nodes.find((n) => n.status === "delayed" || n.status === "doing") || task.nodes[0];
          ui.node = preferred.id;
          api.refresh();
          return;
        }
      }

      const pickNode = target.closest("[data-rpick-node]");
      if (pickNode) {
        ui.node = pickNode.dataset.rpickNode;
        api.refresh();
        return;
      }

      if (id === "r10") {
        const density = target.closest("[data-rdensity]");
        if (density) {
          ui.density = density.dataset.rdensity;
          api.refresh();
          return;
        }
      }
    };

    root.onchange = (event) => {
      const check = event.target.closest("[data-rcheck]");
      if (check) {
        const ref = nodeById(data, check.dataset.rcheck);
        if (ref) {
          const item = ref.node.acceptance[Number(check.dataset.ri)];
          if (item) {
            item.done = check.checked;
            recalcNode(ref.node, data);
            api.save();
            api.refresh();
          }
        }
        return;
      }
      const due = event.target.closest("[data-rduedate]");
      if (due) {
        const ref = nodeById(data, due.dataset.rduedate);
        if (ref && /^\d{4}-\d{2}$/.test(due.value)) {
          ref.node.due = due.value;
          recalcNode(ref.node, data);
          api.save();
          api.refresh();
        }
      }
    };

    root.oninput = (event) => {
      const editable = event.target.closest && event.target.closest("[data-redit]");
      if (!editable) return;
      let text = GW.plainText(editable);
      if (editable.dataset.rsingle) text = text.replace(/\s*\n\s*/g, " ");
      if (editable.dataset.rdoc) {
        data.title = text;
      } else {
        const ref = nodeById(data, editable.dataset.rnode);
        if (!ref) return;
        const field = editable.dataset.rfield;
        if (field === "name") ref.node.name = text;
        if (field === "deliverable") ref.node.deliverable = text;
        if (field === "accept") {
          const item = ref.node.acceptance[Number(editable.dataset.ri)];
          if (item) item.text = text;
        }
      }
      api.save();
    };

    root.onfocusout = (event) => {
      const editable = event.target.closest && event.target.closest("[data-redit]");
      if (!editable) return;
      const required = editable.dataset.rdoc || editable.dataset.rfield === "name";
      if (required && !GW.plainText(editable)) {
        const original = editable.dataset.roriginal || "";
        editable.textContent = original;
        if (editable.dataset.rdoc) data.title = original;
        else {
          const ref = nodeById(data, editable.dataset.rnode);
          if (ref && editable.dataset.rfield === "name") ref.node.name = original;
        }
        api.save();
        GW.toast("名称不能为空，已恢复原文", "light");
      }
    };

    root.onkeydown = (event) => {
      if (event.key === "Enter" && !event.shiftKey) {
        const single = event.target.closest && event.target.closest("[data-redit][data-rsingle]");
        if (single) {
          event.preventDefault();
          single.blur();
        }
      }
    };
  }

  const CONCEPTS = {
    r01: { render: renderR01, ui: () => ({ cat: "all", drawer: null }), editUi: (ui) => { if (!ui.drawer) ui.drawer = "n1-2"; } },
    r02: { render: renderR02, ui: () => ({ year: "2026", month: DATA.referenceMonth, drawer: null }), editUi: (ui, data) => { if (!ui.drawer) { const refs = allNodes(data).filter(({ node }) => node.due === ui.month); ui.drawer = refs[0] ? refs[0].node.id : "n3-2"; } } },
    r03: { render: renderR03, ui: () => ({ cat: "course", task: "rt1" }) },
    r04: { render: renderR04, ui: () => ({ cat: "all", task: "rt1", node: "n1-2" }) },
    r05: { render: renderR05, ui: () => ({ drawer: null }), editUi: (ui) => { if (!ui.drawer) ui.drawer = "n1-2"; } },
    r06: { render: renderR06, ui: () => ({ cat: "all", openTasks: ["rt1"], openNodes: ["n1-1"] }) },
    r07: { render: renderR07, ui: () => ({ cat: "all", drawer: null }), editUi: (ui) => { if (!ui.drawer) ui.drawer = "n1-2"; } },
    r08: { render: renderR08, ui: () => ({ node: "n1-1" }) },
    r09: { render: renderR09, ui: () => ({ drawer: null }), editUi: (ui) => { if (!ui.drawer) ui.drawer = "n1-2"; } },
    r10: { render: renderR10, ui: () => ({ cat: "all", density: "compact", drawer: null }), editUi: (ui) => { if (!ui.drawer) ui.drawer = "n1-1"; } }
  };

  window.GWRoadmap = {
    mount(id) {
      const config = CONCEPTS[id];
      if (!config) throw new Error(`Unknown roadmap concept ${id}`);
      return GW.mountConcept({
        id,
        kind: "roadmap",
        initial: DATA,
        createUi: config.ui,
        onEnterEdit: config.editUi,
        render: config.render,
        bind(root, ctx, api) { bindRoadmap(root, ctx, api, id); }
      });
    }
  };
})();
