/* Ten weekly-report interface concepts, rendered from the sample workbook data. */
(function () {
  "use strict";
  const GW = window.GW;
  const DATA = window.GW_DATA.weekly;
  const WEEKS = DATA.weeks;
  const esc = GW.esc;
  const ico = GW.icon;

  // Hand-composed summaries grounded in the sample text. These are added report
  // metadata that the editor can rewrite; they are not columns in the workbook.
  const REPORT_COPY = {
    "2026-11-16": {
      lead: "本周共推进 11 项任务，9 项正常推进、2 项需要关注。教学运行首周总体平稳，学生发展与后勤保障各有一项等待收口，安全保卫两项任务均按计划推进。",
      briefs: {
        g1: "首周课表执行总体正常，已完成 18 个教学班和 6 个实验课堂抽查；期中教学检查通报初稿已形成，待领导审阅。",
        g2: "读书月开幕式流程与嘉宾已确定，心理健康讲座完成、参加学生 180 人；社团招新名单仍在公示，尚有 2 个社团材料不全。",
        g3: "食堂食品安全培训全员完成，供暖巡检与维修闭环；绿化补植完成 10 处，余下 4 处下周继续。",
        g4: "消防疏散演练完成，撤离用时达标；门禁系统升级完成验收与资料移交。"
      }
    },
    "2026-11-09": {
      lead: "本周共推进 11 项任务，6 项正常推进、3 项需关注、2 项节点滞后。教学运行完成跨学院合班复核和数据校验，实训室维修、供暖巡检、苗木采购三处节点需要继续盯办。",
      briefs: {
        g1: "跨学院合班方案完成复核，调课与补课指引已发布，修正 5 条排课冲突；期中听课完成一半并发现两处问题；实训室两台设备报修已联系维修。",
        g2: "读书月通知发布、12 个班级报名；社团招新集中展示两天，参与约 600 人；心理健康讲座场地落实，宣传材料待审。",
        g3: "食堂整改完成、台账补齐；供暖巡检发现一处阀门渗漏已报修；绿化苗木采购因比价流程延后。",
        g4: "消防演练完成两个楼层预演；门禁系统问题已修复并复测通过。"
      }
    },
    "2026-11-02": {
      lead: "本周共推进 11 项任务，9 项正常推进、2 项需关注。三校区课表初排和期中检查方案已落地，食堂检查与门禁联调各发现一处问题，均已进入整改。",
      briefs: {
        g1: "三校区课表初排完成，126 个教学班已核对，9 处冲突中 6 处现场调整、3 处跨学院合班已形成协调清单；期中检查方案已下发。",
        g2: "读书月方案已报审；社团招新完成 18 个社团意向统计；心理健康讲座主题与主讲人已确定。",
        g3: "食堂检查发现两处记录不规范，已要求整改；供暖巡检计划覆盖三栋楼；绿化缺损点位统计完成，共 14 处。",
        g4: "消防演练方案已报批；门禁系统升级联调发现两处数据不同步，已联系厂商。"
      }
    }
  };

  function ensureReportDrafts(data, week) {
    if (!data.reportDrafts) data.reportDrafts = {};
    if (!data.reportDrafts[week]) {
      if (REPORT_COPY[week]) {
        data.reportDrafts[week] = GW.deepClone(REPORT_COPY[week]);
      } else {
        const counts = statusCounts(data.tasks, week);
        const briefs = {};
        for (const group of data.groups) {
          const items = data.tasks.filter((task) => task.groupId === group.id);
          briefs[group.id] = `${items.length} 项任务按计划推进，执行记录详见各项任务。`;
        }
        data.reportDrafts[week] = {
          lead: `本周共推进 ${data.tasks.length} 项任务，${counts.normal} 项正常推进、${counts.watch} 项需关注${counts.lag ? `、${counts.lag} 项节点滞后` : ""}。`,
          briefs
        };
      }
    }
    return data.reportDrafts[week];
  }

  function weekByStart(data, start) {
    return data.weeks.find((item) => item.start === start) || data.weeks[0];
  }
  function taskById(data, id) {
    return data.tasks.find((item) => item.id === id) || data.tasks[0];
  }
  function groupById(data, id) {
    return data.groups.find((item) => item.id === id) || data.groups[0];
  }
  function entryOf(task, week) {
    return task.entries[week] || { plan: "", exec: "", status: "none" };
  }
  function weekIndex(data, week) {
    return data.weeks.findIndex((item) => item.start === week);
  }
  function nextWeekOf(data, week) {
    const i = weekIndex(data, week);
    return i >= 0 && i < data.weeks.length - 1 ? data.weeks[i + 1] : null;
  }
  function nextPlanOf(data, task, week) {
    const next = nextWeekOf(data, week);
    return next ? entryOf(task, next.start).plan : "";
  }
  function weekRange(data, week) {
    return weekByStart(data, week).range;
  }
  function statusCounts(tasks, week) {
    const counts = { normal: 0, watch: 0, lag: 0, none: 0 };
    for (const task of tasks) counts[entryOf(task, week).status] += 1;
    return counts;
  }
  function groupTasks(data, groupId) {
    return groupId === "all" ? data.tasks : data.tasks.filter((task) => task.groupId === groupId);
  }
  function ownerCatalog(data) {
    const seen = new Map();
    for (const task of data.tasks) {
      for (const full of task.owners) {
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
  function tasksOfOwner(data, short) {
    return data.tasks.filter((task) => task.owners.some((name) => GW.shortOwner(name) === short));
  }
  function wordCount(data, week, draft) {
    let text = draft.lead;
    for (const group of data.groups) text += draft.briefs[group.id] || "";
    for (const task of data.tasks) {
      const entry = entryOf(task, week);
      text += task.name + entry.plan + entry.exec + nextPlanOf(data, task, week);
    }
    return text.replace(/\s+/g, "").length;
  }

  function weekSwitcher(ctx, extra = "") {
    const data = ctx.data;
    const week = ctx.ui.week || data.referenceWeek;
    const idx = Math.max(0, weekIndex(data, week));
    return `<div class="week-switcher ${extra}">
      <button type="button" data-wprev aria-label="上一周" ${idx <= 0 ? "disabled" : ""}>${ico("chevron-left", 17)}</button>
      <label class="week-pick"><span class="sr-only">选择周次</span>
        <select data-wselect>
          ${data.weeks.map((w) => `<option value="${w.start}" ${w.start === week ? "selected" : ""}>第${w.isoWeek}周 · ${w.range}</option>`).join("")}
        </select>
      </label>
      <button type="button" data-wnext aria-label="下一周" ${idx >= data.weeks.length - 1 ? "disabled" : ""}>${ico("chevron-right", 17)}</button>
    </div>`;
  }

  function statusPill(status, text = "short", extra = "") {
    const info = GW.weeklyStatus[status] || GW.weeklyStatus.none;
    return `<span class="w-status w-status-${status} ${extra}"><i class="dot"></i><span>${esc(info[text] || info.short)}</span></span>`;
  }

  function statusSelect(taskId, week, status, extra = "") {
    return `<label class="w-status-select ${extra}"><span class="sr-only">状态</span>
      <select data-wstatus-task="${taskId}" data-ww="${week}">
        ${["normal", "watch", "lag", "none"].map((key) => `<option value="${key}" ${key === status ? "selected" : ""}>${GW.weeklyStatus[key].label}</option>`).join("")}
      </select>
    </label>`;
  }

  function ownersHTML(owners, max = 4, cls = "") {
    const list = owners.slice(0, max).map((full) => `<span class="avatar ${cls}" style="background:${GW.ownerColor(full)}" title="${esc(full)}">${esc(GW.ownerInitial(full))}</span>`).join("");
    const more = owners.length > max ? `<span class="avatar-more">+${owners.length - max}</span>` : "";
    return `<span class="avatars" title="${esc(owners.join("、"))}">${list}${more}</span>`;
  }

  function groupTabs(ctx, options = {}) {
    const data = ctx.data;
    const ui = ctx.ui;
    const all = options.all !== false;
    const cls = options.cls || "";
    const tabs = [];
    if (all) tabs.push(`<button type="button" data-wgroup="all" class="${ui.group === "all" ? "is-active" : ""}">全部 <em>${data.tasks.length}</em></button>`);
    for (const group of data.groups) {
      const count = data.tasks.filter((task) => task.groupId === group.id).length;
      tabs.push(`<button type="button" data-wgroup="${group.id}" class="${ui.group === group.id ? "is-active" : ""}">${esc(group.name)} <em>${count}</em></button>`);
    }
    return `<div class="w-group-tabs ${cls}" role="tablist" aria-label="按组别筛选">${tabs.join("")}</div>`;
  }

  function topWeekLabel(data, week) {
    const w = weekByStart(data, week);
    return `第 ${w.isoWeek} 周 <span>·</span> ${w.range}`;
  }

  function wEd(ctx, text, attrs, cls = "", single = false) {
    const content = esc(text || "");
    if (!ctx.edit) return `<span class="w-read ${cls}">${content}</span>`;
    return `<span class="w-editable ${cls}" contenteditable="true" spellcheck="false" data-wedit="1" data-woriginal="${esc(text || "")}" ${single ? 'data-wsingle="1"' : ""} ${attrs}>${content}</span>`;
  }

  function wDocTitle(ctx, cls = "") {
    return ctx.edit
      ? `<h1 class="${cls}"><span class="w-editable" contenteditable="true" spellcheck="false" data-wedit="1" data-wdoc="title" data-wsingle="1" data-woriginal="${esc(ctx.data.title)}">${esc(ctx.data.title)}</span></h1>`
      : `<h1 class="${cls}">${esc(ctx.data.title)}</h1>`;
  }

  function taskAllText(task, week) {
    const e = entryOf(task, week);
    return `${task.code} ${task.name} ${task.source} ${task.owners.join(" ")} ${task.priority} ${e.plan} ${e.exec} ${e.status}`.toLowerCase();
  }

  function wordByWeek(data, week) {
    let count = 0;
    for (const task of data.tasks) {
      const e = entryOf(task, week);
      count += (e.plan + e.exec + nextPlanOf(data, task, week)).replace(/\s+/g, "").length;
    }
    return count;
  }

  // ---------------------------------------------------------------------------
  // W01 周指挥台
  // ---------------------------------------------------------------------------
  function renderW01(data, ctx) {
    const ui = ctx.ui;
    const week = ui.week;
    const tasks = groupTasks(data, ui.group);
    const counts = statusCounts(tasks, week);
    const weekObj = weekByStart(data, week);
    const allCounts = statusCounts(data.tasks, week);
    const followUps = (data.followUps[week] || []).filter((item) => tasks.some((task) => task.code === item.code));
    const highlights = (data.highlights[week] || []).filter((item) => tasks.some((task) => task.code === item.code));
    const drawer = ui.drawer ? taskById(data, ui.drawer) : null;
    const groupsToShow = ui.group === "all" ? data.groups : [groupById(data, ui.group)];

    const groupButton = (id, label, count) => {
      const st = id === "all" ? allCounts : statusCounts(groupTasks(data, id), week);
      return `<button type="button" data-wgroup="${id}" class="w01-group ${ui.group === id ? "is-active" : ""}">
        <span class="w01-group-name">${esc(label)}</span>
        <span class="w01-group-meta"><b>${count}</b> 项 <i class="dot d-normal"></i>${st.normal} <i class="dot d-watch"></i>${st.watch}${st.lag ? ` <i class="dot d-lag"></i>${st.lag}` : ""}</span>
      </button>`;
    };

    const rows = groupsToShow.map((group) => {
      const items = data.tasks.filter((task) => task.groupId === group.id);
      if (!items.length) return "";
      const gCount = statusCounts(items, week);
      return `<div class="w01-group-band">
          <span class="w01-band-name">${esc(group.name)}</span>
          <span class="w01-band-count">${items.length} 项</span>
          <span class="w01-band-rule"></span>
          <span class="w01-band-state">${gCount.watch ? `${gCount.watch} 项需关注` : gCount.lag ? `${gCount.lag} 项滞后` : "全部正常推进"}</span>
        </div>` + items.map((task) => {
          const e = entryOf(task, week);
          return `<article class="w01-row ${ui.drawer === task.id ? "is-open" : ""}" data-open-task="${task.id}" tabindex="0">
            <div class="w01-code">${esc(task.code)}</div>
            <div class="w01-task">
              <div class="w01-task-name">${wEd(ctx, task.name, `data-wtask="${task.id}" data-wfield="name" data-ww="${week}"`, "", true)}</div>
              <div class="w01-task-meta">${ownersHTML(task.owners, 3, "sm")}<span>${esc(task.source)}</span></div>
            </div>
            <div class="w01-outcome">${ctx.edit ? wEd(ctx, e.exec, `data-wtask="${task.id}" data-wfield="exec" data-ww="${week}"`, "w01-outcome-edit") : esc(e.exec)}</div>
            <div class="w01-status">${ctx.edit ? statusSelect(task.id, week, e.status) : statusPill(e.status)}<span class="w01-row-arrow">${ico("arrow-up-right", 15)}</span></div>
          </article>`;
        }).join("");
    }).join("");

    const drawerHTML = drawer ? renderTaskDrawer(data, ctx, drawer) : "";
    return `<div class="w-root w01 ${ctx.edit ? "gw-editing" : ""}">
      <div class="w01-shell">
        <aside class="w01-side">
          <div class="w01-brand"><span class="brand-mark">文</span><span><b>公文助手</b><small>工作计划</small></span></div>
          <div class="w01-side-title"><div class="w01-overline">中心办公室 · 2026</div><h2>周工作<br>指挥台</h2><p>把一周的推进，<br>收进一页里。</p></div>
          <nav class="w01-group-nav" aria-label="组别">
            ${groupButton("all", "全部任务", data.tasks.length)}
            ${data.groups.map((group) => groupButton(group.id, group.name, data.tasks.filter((task) => task.groupId === group.id).length)).join("")}
          </nav>
          <div class="w01-side-foot">
            <div class="w01-side-rule"></div>
            <div class="w01-side-week"><span>演示基准周</span><b>第 ${weekObj.isoWeek} 周</b><small>${weekObj.range} · 2026</small></div>
            <div class="w01-side-caption">非本周重点不放大，<br>需要行动的事优先。</div>
          </div>
        </aside>
        <main class="w01-main">
          <header class="w01-top">
            <div class="w01-title">
              ${wDocTitle(ctx, "w01-doc-title")}
              <p>${esc(data.period)}<span class="w01-dot">·</span>${week === data.referenceWeek ? "本周" : "历史周"}</p>
            </div>
            <div class="w01-top-actions">
              ${ctx.edit ? `<span class="edit-note">${ico("edit", 13)}编辑中 · 自动保存</span>` : ""}
              ${weekSwitcher(ctx)}
              <button type="button" class="btn btn-dark btn-sm" data-wprint>${ico("download", 14)}打印</button>
            </div>
          </header>
          <section class="w01-overview">
            <div class="w01-overview-copy">
              <h3>${ui.group === "all" ? "本周推进名单" : esc(groupById(data, ui.group).name) + " · 推进名单"}</h3>
              <p>${esc(weekObj.label)} · ${tasks.length} 项任务。${counts.watch + counts.lag ? `先看右侧要情与标记项，再看全量进展。` : "全部按计划推进，可直接阅读全量记录。"}</p>
            </div>
            <div class="w01-meter" aria-label="状态统计">
              <div class="w01-meter-bar"><span class="m-normal" style="width:${(counts.normal / tasks.length) * 100}%"></span><span class="m-watch" style="width:${(counts.watch / tasks.length) * 100}%"></span><span class="m-lag" style="width:${(counts.lag / tasks.length) * 100}%"></span></div>
              <div class="w01-meter-labels">
                <span><i class="dot d-normal"></i><b>${counts.normal}</b> 正常</span>
                <span><i class="dot d-watch"></i><b>${counts.watch}</b> 需关注</span>
                <span><i class="dot d-lag"></i><b>${counts.lag}</b> 滞后</span>
              </div>
            </div>
          </section>
          <div class="w01-canvas">
            <section class="w01-list" aria-label="任务列表">${rows || `<div class="w01-empty">这个组本周还没有任务。</div>`}</section>
            <aside class="w01-rail">
              <section class="w01-rail-block w01-highlights">
                <div class="w01-rail-head"><h3>本周要情</h3><span>${highlights.length} 条</span></div>
                ${highlights.length ? highlights.map((item, i) => {
                  const task = data.tasks.find((t) => t.code === item.code);
                  return `<button type="button" class="w01-highlight" data-open-task="${task ? task.id : ""}">
                    <span class="w01-highlight-index">${String(i + 1).padStart(2, "0")}</span>
                    <span class="w01-highlight-body"><b>${esc(item.metric)}</b><small>${esc(task ? task.name : "")}</small><em>${esc(item.text)}</em></span>
                  </button>`;
                }).join("") : `<p class="w01-rail-empty">本周暂无特别要情，进展保持按计划。</p>`}
              </section>
              <section class="w01-rail-block w01-followups">
                <div class="w01-rail-head"><h3>要盯的事</h3><span>${followUps.length} 项</span></div>
                ${followUps.length ? followUps.map((item) => {
                  const task = data.tasks.find((t) => t.code === item.code);
                  return `<button type="button" class="w01-follow" data-open-task="${task.id}">
                    <i class="dot ${item.kind === "risk" ? "d-lag" : item.kind === "issue" ? "d-watch" : "d-soft"}"></i>
                    <span><b>${esc(item.text)}</b><small>${esc(task.code)} · ${esc(GW.shortOwner(task.owners[0]))} · ${esc(item.due)}</small></span>
                  </button>`;
                }).join("") : `<p class="w01-rail-empty">没有挂起事项。保持节奏，继续推进。</p>`}
              </section>
            </aside>
          </div>
        </main>
      </div>
      ${drawerHTML}
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // W02 推进链
  // ---------------------------------------------------------------------------
  function renderW02(data, ctx) {
    const ui = ctx.ui;
    const week = ui.week;
    const weekObj = weekByStart(data, week);
    const tasks = groupTasks(data, ui.group);
    const counts = statusCounts(tasks, week);
    const group = ui.group === "all" ? null : groupById(data, ui.group);
    return `<div class="w-root w02 ${ctx.edit ? "gw-editing" : ""}">
      <header class="w02-header">
        <div class="w02-brand-row">
          <div class="w02-brand"><span class="brand-mark">文</span><b>公文助手</b><span class="w02-crumb">工作计划 <i>/</i> 周工作任务统筹推进表</span></div>
          <div class="w02-header-actions">
            ${ctx.edit ? `<span class="edit-note">${ico("edit", 13)}行内编辑</span>` : ""}
            ${weekSwitcher(ctx)}
            <button type="button" class="btn btn-quiet btn-sm" data-wprint>${ico("download", 14)}导出</button>
          </div>
        </div>
        <div class="w02-title-row">
          <div>
            ${wDocTitle(ctx, "w02-title")}
            <p class="w02-period">${esc(data.period)} <span>·</span> 第 ${weekObj.isoWeek} 周 <span>·</span> ${weekObj.range}</p>
          </div>
          <div class="w02-counts">
            <span><i class="dot d-normal"></i><b>${counts.normal}</b> 正常推进</span>
            <span><i class="dot d-watch"></i><b>${counts.watch}</b> 需关注</span>
            <span><i class="dot d-lag"></i><b>${counts.lag}</b> 滞后</span>
          </div>
        </div>
        <div class="w02-filter-row">
          ${groupTabs(ctx, { all: true, cls: "w02-tabs" })}
          <span class="w02-filter-note">${group ? `${group.name} · ${tasks.length} 项任务` : `全量 ${tasks.length} 项任务`} <i>·</i> 一项任务，三步看清</span>
        </div>
      </header>
      <main class="w02-main">
        <div class="w02-chain-head" aria-hidden="true">
          <span>任务 / 责任人</span><span>本周计划</span><span></span><span>本周情况</span><span></span><span>下周计划</span>
        </div>
        ${(ui.group === "all" ? data.groups : [group]).map((g) => {
          const items = tasks.filter((task) => task.groupId === g.id);
          if (!items.length) return "";
          return `<section class="w02-group">
            <div class="w02-group-band"><span class="w02-group-index">${String(data.groups.indexOf(g) + 1).padStart(2, "0")}</span><h2>${esc(g.name)}</h2><span class="w02-group-rule"></span><span>${items.length} 项任务</span></div>
            ${items.map((task) => {
              const e = entryOf(task, week);
              const next = nextPlanOf(data, task, week);
              const nextWeek = nextWeekOf(data, week);
              return `<article class="w02-row">
                <div class="w02-task">
                  <div class="w02-task-top"><span class="w02-code">${esc(task.code)}</span>${statusPill(e.status)}</div>
                  <h3>${wEd(ctx, task.name, `data-wtask="${task.id}" data-wfield="name" data-ww="${week}"`, "w02-task-name", true)}</h3>
                  <div class="w02-task-meta">${ownersHTML(task.owners, 3, "sm")}<span>${esc(task.source)}</span></div>
                  ${ctx.edit ? statusSelect(task.id, week, e.status, "w02-status-edit") : ""}
                </div>
                <div class="w02-stage w02-stage-plan" data-stage="计划">
                  <div class="w02-stage-label"><span>01</span>计划</div>
                  ${wEd(ctx, e.plan, `data-wtask="${task.id}" data-wfield="plan" data-ww="${week}"`, "w02-stage-text")}
                </div>
                <div class="w02-step w02-step-1" aria-hidden="true"><span></span>${ico("chevron-right", 14)}</div>
                <div class="w02-stage w02-stage-exec" data-stage="情况">
                  <div class="w02-stage-label"><span>02</span>情况</div>
                  ${wEd(ctx, e.exec, `data-wtask="${task.id}" data-wfield="exec" data-ww="${week}"`, "w02-stage-text")}
                </div>
                <div class="w02-step w02-step-2" aria-hidden="true"><span></span>${ico("chevron-right", 14)}</div>
                <div class="w02-stage w02-stage-next" data-stage="下一步">
                  <div class="w02-stage-label"><span>03</span>下周${nextWeek ? ` · 第${nextWeek.isoWeek}周` : ""}</div>
                  ${nextWeek ? wEd(ctx, next, `data-wtask="${task.id}" data-wfield="next" data-ww="${week}"`, "w02-stage-text") : `<span class="w02-empty-next">已到当前可查看的最后一周。</span>`}
                </div>
              </article>`;
            }).join("")}
          </section>`;
        }).join("")}
      </main>
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // W03 周轨迹
  // ---------------------------------------------------------------------------
  function renderW03(data, ctx) {
    const ui = ctx.ui;
    const week = ui.week;
    const weekObj = weekByStart(data, week);
    const tasks = groupTasks(data, ui.group);
    let focus = data.tasks.find((task) => task.id === ui.focusTask);
    if (!focus || !tasks.includes(focus)) focus = tasks[0] || data.tasks[0];
    const focusEntry = entryOf(focus, week);
    const next = nextPlanOf(data, focus, week);
    const nextWeek = nextWeekOf(data, week);
    const groupsToShow = ui.group === "all" ? data.groups : [groupById(data, ui.group)];
    const follow = (data.followUps[week] || []).find((item) => item.code === focus.code);
    return `<div class="w-root w03 ${ctx.edit ? "gw-editing" : ""}">
      <header class="w03-head">
        <div class="w03-brand"><span class="brand-mark ghost">文</span><b>公文助手</b><span>周工作计划</span></div>
        <div class="w03-head-center">${wDocTitle(ctx, "w03-title")}<p>${esc(data.period)} · 任务七周轨迹</p></div>
        <div class="w03-head-actions">${ctx.edit ? `<span class="edit-note">${ico("edit", 13)}轨迹模式下编辑</span>` : ""}<button type="button" class="btn btn-ghost-light btn-sm" data-wprint>${ico("download", 14)}导出</button></div>
      </header>
      <main class="w03-main">
        <div class="w03-toolbar">
          ${groupTabs(ctx, { all: true, cls: "w03-tabs" })}
          <div class="w03-week-focus"><span>聚焦周</span><b>第 ${weekObj.isoWeek} 周</b><em>${weekObj.range}</em>${weekSwitcher(ctx, "w03-week-switch")}</div>
        </div>
        <section class="w03-board" aria-label="七周任务轨迹">
          <div class="w03-axis">
            <span class="w03-axis-label">任务 / 责任人</span>
            ${data.weeks.map((w) => `<button type="button" class="w03-week-head ${w.start === week ? "is-selected" : ""}" data-trace-week="${w.start}"><b>W${w.isoWeek}</b><small>${w.range.replace("–", "—")}</small></button>`).join("")}
          </div>
          ${groupsToShow.map((group) => {
            const items = data.tasks.filter((task) => task.groupId === group.id);
            if (!items.length) return "";
            return `<div class="w03-group-band"><span>${esc(group.name)}</span><em>${items.length} 项</em></div>
            ${items.map((task) => `<div class="w03-lane ${task.id === focus.id ? "is-focus-task" : ""}">
              <button type="button" class="w03-task ${task.id === focus.id ? "is-selected" : ""}" data-trace-task="${task.id}" data-trace-week="${week}">
                <span class="w03-task-code">${esc(task.code)}</span><span class="w03-task-name">${esc(task.name)}</span><span class="w03-task-owner">${esc(GW.shortOwner(task.owners[0]))}${task.owners.length > 1 ? ` +${task.owners.length - 1}` : ""}</span>
              </button>
              ${data.weeks.map((w) => {
                const e = entryOf(task, w.start);
                const isSelected = task.id === focus.id && w.start === week;
                const symbol = e.status === "normal" ? ico("check", 15) : e.status === "watch" ? "!" : e.status === "lag" ? ico("x", 14) : "·";
                return `<button type="button" class="w03-cell c-${e.status} ${w.start === week ? "is-this-week" : ""} ${isSelected ? "is-selected" : ""}" data-trace-task="${task.id}" data-trace-week="${w.start}" title="${esc(weekByStart(data, w.start).label)}：${esc(e.exec || e.plan)}" aria-label="${esc(task.code)} 第${w.isoWeek}周 ${GW.weeklyStatus[e.status].label}"><span class="w03-mark">${symbol}</span></button>`;
              }).join("")}
            </div>`).join("")}`;
          }).join("")}
        </section>
        <section class="w03-focus">
          <div class="w03-focus-head">
            <div><span class="w03-focus-kicker">${esc(focus.code)} · ${esc(groupById(data, focus.groupId).name)}</span><h2>${wEd(ctx, focus.name, `data-wtask="${focus.id}" data-wfield="name" data-ww="${week}"`, "w03-focus-name", true)}</h2></div>
            <div class="w03-focus-meta">${ownersHTML(focus.owners, 3, "sm")}${ctx.edit ? statusSelect(focus.id, week, focusEntry.status, "w03-status-edit") : statusPill(focusEntry.status, "long")}<span class="w03-focus-week">第 ${weekObj.isoWeek} 周 · ${weekObj.range}</span></div>
          </div>
          <div class="w03-focus-grid">
            <div class="w03-paper w03-plan"><div class="w03-paper-label"><span>计划</span>本周要求</div>${wEd(ctx, focusEntry.plan, `data-wtask="${focus.id}" data-wfield="plan" data-ww="${week}"`, "w03-paper-text")}</div>
            <div class="w03-paper w03-exec"><div class="w03-paper-label"><span>执行</span>本周情况</div>${wEd(ctx, focusEntry.exec, `data-wtask="${focus.id}" data-wfield="exec" data-ww="${week}"`, "w03-paper-text")}${follow ? `<div class="w03-follow">${ico("alert", 14)}<span>${esc(follow.text)}</span><em>${esc(follow.due)}</em></div>` : ""}</div>
            <div class="w03-paper w03-next"><div class="w03-paper-label"><span>下一步</span>${nextWeek ? `第 ${nextWeek.isoWeek} 周计划` : "后续安排"}</div>${nextWeek ? wEd(ctx, next, `data-wtask="${focus.id}" data-wfield="next" data-ww="${week}"`, "w03-paper-text") : `<p class="w03-paper-text muted">已到样例最后一周。</p>`}</div>
          </div>
        </section>
      </main>
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // W04 公文簿
  // ---------------------------------------------------------------------------
  function renderW04(data, ctx) {
    const ui = ctx.ui;
    const week = ui.week;
    const weekObj = weekByStart(data, week);
    const group = ui.group === "all" ? data.groups[0] : groupById(data, ui.group);
    const tasks = data.tasks.filter((task) => task.groupId === group.id);
    const pageIndex = data.groups.indexOf(group) + 1;
    const counts = statusCounts(tasks, week);
    return `<div class="w-root w04 ${ctx.edit ? "gw-editing" : ""}">
      <div class="w04-book">
        <header class="w04-topbar">
          <div class="w04-brand"><span class="brand-mark dark">文</span><b>公文助手</b><span>工作计划 · 周报台账</span></div>
          <div class="w04-top-actions">${ctx.edit ? `<span class="edit-note">${ico("edit", 13)}纸面着录</span>` : ""}${weekSwitcher(ctx)}</div>
        </header>
        <div class="w04-desk">
          <nav class="w04-margin-tabs" aria-label="台账分组">
            ${data.groups.map((g, i) => `<button type="button" data-wgroup="${g.id}" class="${g.id === group.id ? "is-active" : ""}"><span>${["一", "二", "三", "四"][i] || i + 1}</span><b>${esc(g.name)}</b><em>${data.tasks.filter((t) => t.groupId === g.id).length}</em></button>`).join("")}
          </nav>
          <article class="w04-sheet">
            <div class="w04-mast"><span>中心办公室工作台账</span><span>内部资料 · 编号 ZXB-2026-W${weekObj.isoWeek}</span></div>
            <div class="w04-rule"></div>
            <div class="w04-title">
              ${wDocTitle(ctx, "w04-doc-title")}
              <p>${esc(data.period)} · 第 ${weekObj.isoWeek} 周（${weekObj.range.replace("–", " 至 ")}）</p>
            </div>
            <div class="w04-chapter">
              <div class="w04-chapter-title"><span>第${["一", "二", "三", "四"][pageIndex - 1] || pageIndex}编</span><h2>${esc(group.name)}</h2><small>本章 ${tasks.length} 项任务</small></div>
              <div class="w04-chapter-counts"><span>正常 <b>${counts.normal}</b></span><span>关注 <b>${counts.watch}</b></span><span>滞后 <b>${counts.lag}</b></span></div>
            </div>
            <div class="w04-ledger">
              ${tasks.map((task) => {
                const e = entryOf(task, week);
                const next = nextPlanOf(data, task, week);
                return `<section class="w04-entry">
                  <div class="w04-entry-head">
                    <span class="w04-entry-code">${esc(task.code)}</span>
                    <h3>${wEd(ctx, task.name, `data-wtask="${task.id}" data-wfield="name" data-ww="${week}"`, "", true)}</h3>
                    <span class="w04-entry-owners">${esc(task.owners.map(GW.shortOwner).join("、"))}</span>
                    ${ctx.edit ? statusSelect(task.id, week, e.status, "w04-status-select") : statusPill(e.status)}
                  </div>
                  <div class="w04-entry-meta"><span>来源：${esc(task.source)}</span><span>责任人：${esc(task.owners.join("；"))}</span></div>
                  <div class="w04-entry-body">
                    <div class="w04-col"><div class="w04-col-label">本周计划</div>${wEd(ctx, e.plan, `data-wtask="${task.id}" data-wfield="plan" data-ww="${week}"`, "w04-entry-text")}</div>
                    <div class="w04-col"><div class="w04-col-label">执行情况</div>${wEd(ctx, e.exec, `data-wtask="${task.id}" data-wfield="exec" data-ww="${week}"`, "w04-entry-text")}</div>
                  </div>
                  <div class="w04-entry-next"><span>下周安排</span>${next ? wEd(ctx, next, `data-wtask="${task.id}" data-wfield="next" data-ww="${week}"`, "w04-next-text") : `<em>样例未再列后续周次</em>`}</div>
                </section>`;
              }).join("")}
            </div>
            <footer class="w04-foot"><span>${esc(data.title)}</span><span>第 ${pageIndex} 页 / 共 ${data.groups.length} 页</span></footer>
          </article>
          <aside class="w04-margin-note">
            <div class="w04-note-label">本周批示</div>
            <p>${counts.watch + counts.lag ? `${counts.watch + counts.lag} 项需要跟进。` : "全章按计划推进。"}<br>请重点关注有下周承接的事项。</p>
            <div class="w04-note-rule"></div>
            <div class="w04-stamp">阅</div>
            <div class="w04-note-date">${esc(weekObj.range)}</div>
          </aside>
        </div>
      </div>
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // W05 周棋盘
  // ---------------------------------------------------------------------------
  function renderW05(data, ctx) {
    const ui = ctx.ui;
    const group = ui.group === "all" ? null : groupById(data, ui.group);
    const tasks = groupTasks(data, ui.group);
    let cellTask = taskById(data, ui.cellTask);
    if (!tasks.includes(cellTask)) cellTask = tasks[0] || data.tasks[0];
    let cellWeek = ui.week;
    const cellsForGroup = ui.group === "all" ? data.tasks : tasks;
    let cell = taskById(data, ui.cellTask);
    if (!cellsForGroup.includes(cell)) cell = cellTask;
    const selectedEntry = entryOf(cell, cellWeek);
    const next = nextPlanOf(data, cell, cellWeek);
    const nextWeek = nextWeekOf(data, cellWeek);
    const counts = statusCounts(tasks, data.referenceWeek);
    return `<div class="w-root w05 ${ctx.edit ? "gw-editing" : ""}">
      <header class="w05-head">
        <div class="w05-brand-row">
          <div class="w05-brand"><span class="brand-mark">文</span><b>公文助手</b><span class="w05-crumb">工作计划 <i>/</i> 周报棋盘</span></div>
          <div class="w05-head-actions">${ctx.edit ? `<span class="edit-note">${ico("edit", 13)}底托编辑</span>` : ""}${weekSwitcher(ctx)}<button type="button" class="btn btn-quiet btn-sm" data-wprint>${ico("download", 14)}导出</button></div>
        </div>
        <div class="w05-title-row">
          <div>${wDocTitle(ctx, "w05-title")}<p>${esc(data.period)} · 覆盖 ${data.weeks[0].label} 至 ${data.weeks[data.weeks.length - 1].label}</p></div>
          <div class="w05-legend"><span><i class="dot d-normal"></i>正常推进</span><span><i class="dot d-watch"></i>需关注</span><span><i class="dot d-lag"></i>滞后</span><em>三色取自样表图例</em></div>
        </div>
        <div class="w05-filter-row">${groupTabs(ctx, { all: true, cls: "w05-tabs" })}<span class="w05-hint">${ico("panel-right", 14)}点任一格，在下方托盘展开该周双行内容</span></div>
      </header>
      <main class="w05-main">
        <div class="w05-grid-wrap">
          <table class="w05-grid">
            <colgroup><col style="width:25.5%">${data.weeks.map(() => '<col style="width:10.642%">').join("")}</colgroup>
            <thead>
              <tr class="w05-month-row"><th rowspan="2" class="w05-col-task">任务 / 责任人</th><th colspan="5">2026 年 11 月</th><th colspan="2">12 月</th></tr>
              <tr class="w05-week-row">${data.weeks.map((w) => `<th class="${w.start === cellWeek ? "is-selected" : ""}"><button type="button" data-cell-week="${w.start}" data-cell-task="${cell.id}"><b>第${w.isoWeek}周</b><small>${w.range.replace("–", "—")}</small></button></th>`).join("")}</tr>
            </thead>
            <tbody>
              ${(group ? [group] : data.groups).map((g) => {
                const items = tasks.filter((task) => task.groupId === g.id);
                if (!items.length) return "";
                const gCount = statusCounts(items, data.referenceWeek);
                return `<tr class="w05-group-row"><td colspan="9"><span class="w05-group-name">${esc(g.name)}</span><span>${items.length} 项</span><span class="w05-group-rule"></span><span class="w05-group-stats"><i class="dot d-normal"></i>${gCount.normal}<i class="dot d-watch"></i>${gCount.watch}${gCount.lag ? `<i class="dot d-lag"></i>${gCount.lag}` : ""}</span></td></tr>
                  ${items.map((task) => {
                    const eRef = entryOf(task, data.referenceWeek);
                    return `<tr class="w05-task-row">
                      <th class="w05-task-cell"><div><span class="w05-code">${esc(task.code)}</span>${statusPill(eRef.status, "short", "w05-inline-status")}</div><b>${wEd(ctx, task.name, `data-wtask="${task.id}" data-wfield="name" data-ww="${cellWeek}"`, "w05-task-name", true)}</b><span class="w05-task-owner">${esc(task.owners.map(GW.shortOwner).join(" / "))}</span></th>
                      ${data.weeks.map((w) => {
                        const e = entryOf(task, w.start);
                        const selected = task.id === cell.id && w.start === cellWeek;
                        const source = e.exec || e.plan;
                        return `<td class="w05-cell-wrap"><button type="button" class="w05-cell s-${e.status} ${selected ? "is-selected" : ""} ${w.start === data.referenceWeek ? "is-current" : ""}" data-cell-task="${task.id}" data-cell-week="${w.start}" title="${esc(task.name)} · 第${w.isoWeek}周&#10;执行：${esc(e.exec)}&#10;计划：${esc(e.plan)}"><span class="w05-cell-top"><i class="dot"></i><em>${GW.weeklyStatus[e.status].short}</em></span><span class="w05-cell-text">${esc(source)}</span></button></td>`;
                      }).join("")}
                    </tr>`;
                  }).join("")}`;
              }).join("")}
            </tbody>
          </table>
        </div>
        <section class="w05-tray" aria-label="当前周格详情">
          <div class="w05-tray-head">
            <div class="w05-tray-task"><span class="w05-code">${esc(cell.code)}</span><b>${esc(cell.name)}</b><em>${esc(groupById(data, cell.groupId).name)} · ${esc(cell.owners.map(GW.shortOwner).join("、"))}</em></div>
            <div class="w05-tray-meta"><span>第 ${weekByStart(data, cellWeek).isoWeek} 周 · ${weekByStart(data, cellWeek).range}</span>${ctx.edit ? statusSelect(cell.id, cellWeek, selectedEntry.status) : statusPill(selectedEntry.status, "long")}</div>
          </div>
          <div class="w05-tray-grid">
            <div class="w05-tray-col"><span class="w05-tray-label">计划</span>${wEd(ctx, selectedEntry.plan, `data-wtask="${cell.id}" data-wfield="plan" data-ww="${cellWeek}"`, "w05-tray-text")}</div>
            <div class="w05-tray-col w05-tray-exec"><span class="w05-tray-label">执行</span>${wEd(ctx, selectedEntry.exec, `data-wtask="${cell.id}" data-wfield="exec" data-ww="${cellWeek}"`, "w05-tray-text")}</div>
            <div class="w05-tray-col w05-tray-next"><span class="w05-tray-label">${nextWeek ? `下周 · 第${nextWeek.isoWeek}周` : "后续"}</span>${nextWeek ? wEd(ctx, next, `data-wtask="${cell.id}" data-wfield="next" data-ww="${cellWeek}"`, "w05-tray-text") : `<p class="muted">样例未列更后一周。</p>`}</div>
          </div>
        </section>
      </main>
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // W06 任务册
  // ---------------------------------------------------------------------------
  function renderW06(data, ctx) {
    const ui = ctx.ui;
    const week = ui.week;
    const weekObj = weekByStart(data, week);
    const task = taskById(data, ui.taskId || data.tasks[0].id);
    const e = entryOf(task, week);
    const next = nextPlanOf(data, task, week);
    const nextWeek = nextWeekOf(data, week);
    const group = groupById(data, task.groupId);
    return `<div class="w-root w06 ${ctx.edit ? "gw-editing" : ""}">
      <div class="w06-shell">
        <aside class="w06-index">
          <div class="w06-brand"><span class="brand-mark ivory">文</span><b>公文助手</b><span>工作计划</span></div>
          <div class="w06-index-title"><span>2026 / 11—12</span><h2>任务册</h2><p>${data.tasks.length} 项任务，<br>每项七周记录。</p></div>
          <div class="w06-search"><span>${ico("search", 15)}</span><input type="search" data-w06-search placeholder="搜索任务、编号或责任人" value="${esc(ui.query || "")}" aria-label="搜索任务"></div>
          <nav class="w06-task-list" aria-label="任务列表">
            ${data.groups.map((g) => {
              const items = data.tasks.filter((t) => t.groupId === g.id);
              return `<div class="w06-index-group"><div class="w06-index-group-name"><span>${esc(g.name)}</span><em>${items.length}</em></div>
                ${items.map((t) => {
                  const s = entryOf(t, week).status;
                  return `<button type="button" class="w06-task-item ${t.id === task.id ? "is-selected" : ""}" data-pick-task="${t.id}" data-search="${esc(taskAllText(t, week))}"><span class="w06-item-code">${esc(t.code)}</span><span class="w06-item-title">${esc(t.name)}</span><i class="dot d-${s}"></i></button>`;
                }).join("")}
              </div>`;
            }).join("")}
            <p class="w06-empty hidden">没有匹配的任务，换个关键词试试。</p>
          </nav>
          <div class="w06-index-foot"><span>${ico("book", 15)}</span><p>读一项任务，<br>不打断其他 ${data.tasks.length - 1} 项。</p></div>
        </aside>
        <main class="w06-main">
          <header class="w06-top">
            <div class="w06-crumb"><span>周工作计划</span>${ico("chevron-right", 13)}<span>${esc(group.name)}</span>${ico("chevron-right", 13)}<b>${esc(task.code)}</b></div>
            <div class="w06-top-actions">${ctx.edit ? `<span class="edit-note">${ico("edit", 13)}阅读即编辑</span>` : ""}<button type="button" class="btn btn-quiet btn-sm" data-wprint>${ico("download", 14)}导出本项</button></div>
          </header>
          <section class="w06-hero">
            <div class="w06-hero-code">${esc(task.code)}</div>
            <div class="w06-hero-copy">
              <div class="w06-hero-label">${esc(group.name)} <span>·</span> ${esc(task.subtitle || task.source)}</div>
              <h1>${wEd(ctx, task.name, `data-wtask="${task.id}" data-wfield="name" data-ww="${week}"`, "w06-title", true)}</h1>
              <div class="w06-hero-meta">${ownersHTML(task.owners, 4)}<span>${esc(task.owners.join("、"))}</span><em>${esc(task.source)}</em><i class="tag">${esc(task.priority || "常规")}</i></div>
            </div>
            <div class="w06-hero-stats"><span>本周状态</span>${ctx.edit ? statusSelect(task.id, week, e.status) : statusPill(e.status, "long")}<small>${weekObj.label} · ${weekObj.range}</small></div>
          </section>
          <section class="w06-weekstrip" aria-label="选择周次">
            ${data.weeks.map((w) => {
              const s = entryOf(task, w.start).status;
              return `<button type="button" class="w06-week ${w.start === week ? "is-selected" : ""}" data-wtrace-week="${w.start}"><span class="w06-week-num">W${w.isoWeek}</span><span class="w06-week-date">${w.range}</span><span class="w06-week-dot d-${s}"></span></button>`;
            }).join("")}
          </section>
          <section class="w06-record">
            <div class="w06-record-aside"><span class="w06-record-week">第 ${weekObj.isoWeek} 周</span><b>${weekObj.range}</b><em>${weekObj.start.slice(0, 7)} / 2026</em><div class="w06-record-rule"></div><p>${ctx.edit ? "字段已展开，可直接修改。" : "选择上方任一周次，回看该周原文。"}</p></div>
            <div class="w06-record-main">
              <div class="w06-block"><div class="w06-block-head"><span>01</span><h2>本周计划</h2></div>${wEd(ctx, e.plan, `data-wtask="${task.id}" data-wfield="plan" data-ww="${week}"`, "w06-text")}</div>
              <div class="w06-block w06-block-exec"><div class="w06-block-head"><span>02</span><h2>执行情况</h2></div>${wEd(ctx, e.exec, `data-wtask="${task.id}" data-wfield="exec" data-ww="${week}"`, "w06-text")}</div>
              <div class="w06-block w06-block-next"><div class="w06-block-head"><span>03</span><h2>${nextWeek ? `下周 · 第${nextWeek.isoWeek}周` : "后续"}</h2></div>${nextWeek ? wEd(ctx, next, `data-wtask="${task.id}" data-wfield="next" data-ww="${week}"`, "w06-text") : `<p class="muted">样例未列更后一周。</p>`}</div>
            </div>
          </section>
        </main>
      </div>
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // W07 周报稿
  // ---------------------------------------------------------------------------
  function renderW07(data, ctx) {
    const ui = ctx.ui;
    const week = ui.week;
    const weekObj = weekByStart(data, week);
    const draft = ensureReportDrafts(data, week);
    const counts = statusCounts(data.tasks, week);
    const wc = wordCount(data, week, draft);
    return `<div class="w-root w07 ${ctx.edit ? "gw-editing" : ""}">
      <header class="w07-bar">
        <div class="w07-bar-brand"><span class="brand-mark">文</span><b>公文助手</b><span>工作计划 <i>/</i> 周报编成</span></div>
        <div class="w07-bar-center">${ctx.edit ? `<span class="edit-note">${ico("edit", 13)}编辑稿 · 直接修改正文</span>` : `<span class="w07-bar-state"><i class="dot"></i>排版稿</span>`}</div>
        <div class="w07-bar-actions">${weekSwitcher(ctx)}<button type="button" class="btn btn-dark btn-sm" data-wprint>${ico("download", 14)}打印 / PDF</button></div>
      </header>
      <div class="w07-workspace">
        <aside class="w07-toc">
          <div class="w07-toc-label">本期目录</div>
          <nav aria-label="周报目录">
            <button type="button" data-jump="w07-summary"><span>01</span>本周综述</button>
            ${data.groups.map((g, i) => `<button type="button" data-jump="w07-group-${g.id}"><span>${String(i + 2).padStart(2, "0")}</span>${esc(g.name)}<em>${data.tasks.filter((t) => t.groupId === g.id).length}</em></button>`).join("")}
            <button type="button" data-jump="w07-lookahead"><span>06</span>下周安排</button>
          </nav>
          <div class="w07-toc-rule"></div>
          <dl class="w07-meta">
            <div><dt>期号</dt><dd>2026 年第 ${weekObj.isoWeek} 期</dd></div>
            <div><dt>周期</dt><dd>${weekObj.range}</dd></div>
            <div><dt>任务</dt><dd>${data.tasks.length} 项 / ${counts.normal + counts.watch + counts.lag} 项已评</dd></div>
            <div><dt>正文字数</dt><dd data-wccount>约 ${wc} 字</dd></div>
          </dl>
          <div class="w07-toc-rule"></div>
          <div class="w07-speed">
            <div class="w07-toc-label">本期速览</div>
            <div class="w07-speed-row"><span><i class="dot d-normal"></i>正常推进</span><b>${counts.normal}</b></div>
            <div class="w07-speed-row"><span><i class="dot d-watch"></i>需关注</span><b>${counts.watch}</b></div>
            <div class="w07-speed-row"><span><i class="dot d-lag"></i>节点滞后</span><b>${counts.lag}</b></div>
          </div>
          <p class="w07-toc-tip">${ctx.edit ? "红色下划线处均可直接落笔。改完自动保存在本机原型草稿。" : "点击“编辑”进入纸面编辑；本稿只用于展示排版。"}</p>
        </aside>
        <main class="w07-paper-wrap">
          <article class="w07-page" id="w07-page">
            <header class="w07-page-head"><span>中心办公室</span><span>工作周报</span><span>2026 / 第 ${weekObj.isoWeek} 期</span></header>
            <div class="w07-page-title">
              <div class="w07-issue">WEEKLY BRIEF · ${weekObj.range}</div>
              <h1>工作周报</h1>
              <p>${esc(data.title)} <span>·</span> ${esc(data.period)}</p>
            </div>
            <section class="w07-summary" id="w07-summary">
              <div class="w07-section-head"><span>本周综述</span><b>${counts.watch + counts.lag ? "有需跟进事项" : "整体平稳"}</b></div>
              ${ctx.edit
                ? `<div class="w07-lead w-editable" contenteditable="true" spellcheck="false" data-wedit="1" data-wreport="lead" data-ww="${week}" data-woriginal="${esc(draft.lead)}">${esc(draft.lead)}</div>`
                : `<p class="w07-lead">${esc(draft.lead)}</p>`}
            </section>
            ${data.groups.map((group) => {
              const items = data.tasks.filter((task) => task.groupId === group.id);
              return `<section class="w07-group" id="w07-group-${group.id}">
                <div class="w07-section-head"><span>${esc(group.name)}</span><b>${items.length} 项</b></div>
                ${items.map((task) => {
                  const e = entryOf(task, week);
                  const next = nextPlanOf(data, task, week);
                  return `<div class="w07-item">
                    <div class="w07-item-head"><span class="w07-item-code">${esc(task.code)}</span><h3>${wEd(ctx, task.name, `data-wtask="${task.id}" data-wfield="name" data-ww="${week}"`, "w07-item-name", true)}</h3>${statusPill(e.status)}<span class="w07-item-owner">${esc(task.owners.map(GW.shortOwner).join("、"))}</span></div>
                    <p class="w07-item-text">${wEd(ctx, e.exec, `data-wtask="${task.id}" data-wfield="exec" data-ww="${week}"`, "w07-inline")}</p>
                    ${next ? `<p class="w07-item-next"><span>下周</span>${wEd(ctx, next, `data-wtask="${task.id}" data-wfield="next" data-ww="${week}"`, "w07-inline")}</p>` : ""}
                  </div>`;
                }).join("")}
              </section>`;
            }).join("")}
            <section class="w07-lookahead" id="w07-lookahead">
              <div class="w07-section-head"><span>下周安排</span><b>${nextWeekOf(data, week) ? `承接第 ${nextWeekOf(data, week).isoWeek} 周` : "样例最后一周"}</b></div>
              <ol>
                ${data.tasks.map((task) => { const n = nextPlanOf(data, task, week); return n ? `<li><span>${esc(task.code)}</span>${esc(n)}</li>` : ""; }).join("")}
              </ol>
            </section>
            <footer class="w07-page-foot"><span>${esc(data.title)}</span><span>第 ${weekObj.isoWeek} 周 · ${weekObj.range}</span><span>中心办公室</span></footer>
          </article>
        </main>
      </div>
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // W08 例外简报
  // ---------------------------------------------------------------------------
  function renderW08(data, ctx) {
    const ui = ctx.ui;
    const week = ui.week;
    const weekObj = weekByStart(data, week);
    const draft = ensureReportDrafts(data, week);
    const counts = statusCounts(data.tasks, week);
    const followUps = (data.followUps[week] || []).slice();
    const flaggedCodes = new Set(followUps.map((item) => item.code));
    const normalTasks = data.tasks.filter((task) => !flaggedCodes.has(task.code));
    const group = ui.group || "all";
    const groups = group === "all" ? data.groups : [groupById(data, group)];
    return `<div class="w-root w08 ${ctx.edit ? "gw-editing" : ""}">
      <header class="w08-masthead">
        <div class="w08-mast-top"><div class="w08-brand"><span class="brand-mark">文</span><b>公文助手</b><span>工作计划 / 管理简报</span></div><div class="w08-mast-actions">${ctx.edit ? `<span class="edit-note">${ico("edit", 13)}要情可编辑</span>` : ""}${weekSwitcher(ctx)}</div></div>
        <div class="w08-nameplate">
          <div><div class="w08-issue">WEEKLY EXCEPTION BRIEF · ${weekObj.range}</div><h1>一周要情</h1></div>
          <div class="w08-nameplate-right"><p>给需要拍板、协调与追问的人看</p><span>第 ${weekObj.isoWeek} 周 · ${esc(data.period)}</span></div>
        </div>
      </header>
      <main class="w08-main">
        <div class="w08-leadline">
          <span>本周结论</span>
          <p>${counts.watch + counts.lag ? `${counts.watch + counts.lag} 项需要跟进，${counts.normal} 项按计划推进。` : "本周全部按计划推进。"}</p>
          <div class="w08-lead-counts"><b>${counts.normal}</b><span>正常</span><b>${counts.watch}</b><span>关注</span>${counts.lag ? `<b>${counts.lag}</b><span>滞后</span>` : ""}</div>
        </div>
        ${ctx.edit ? `<div class="w08-lead-edit">${wEd(ctx, draft.lead, `data-wreport="lead" data-ww="${week}"`, "w08-lead-input")}</div>` : ""}
        <div class="w08-front">
          <aside class="w08-follow">
            <div class="w08-side-head"><span>要盯的事</span><em>${followUps.length} 项</em></div>
            ${followUps.length ? followUps.map((item, i) => {
              const task = data.tasks.find((t) => t.code === item.code);
              const e = entryOf(task, week);
              return `<article class="w08-follow-item">
                <div class="w08-follow-top"><span class="w08-follow-no">${String(i + 1).padStart(2, "0")}</span><span class="w08-follow-code">${esc(task.code)} · ${esc(task.name)}</span>${ctx.edit ? statusSelect(task.id, week, e.status) : `<i class="dot d-${e.status}"></i>`}</div>
                <div class="w08-follow-text">${wEd(ctx, item.text, `data-wfollow="${i}" data-ww="${week}"`, "w08-follow-input")}</div>
                <div class="w08-follow-meta"><span>${esc(GW.shortOwner(task.owners[0]))}${task.owners.length > 1 ? " 等" : ""}</span><span>${esc(item.due)}</span><span class="w08-kind">${item.kind === "risk" ? "风险" : item.kind === "issue" ? "卡点" : item.kind === "review" ? "待审" : "协调"}</span></div>
              </article>`;
            }).join("") : `<div class="w08-empty"><span>${ico("check", 22)}</span><b>本周无挂起事项</b><p>所有任务都在按计划推进，把注意力留给正常节奏。</p></div>`}
          </aside>
          <section class="w08-briefs">
            ${groups.map((g) => `<article class="w08-brief">
              <div class="w08-brief-head"><h2>${esc(g.name)}</h2><span>${data.tasks.filter((t) => t.groupId === g.id).length} 项</span></div>
              ${ctx.edit
                ? wEd(ctx, draft.briefs[g.id], `data-wreport="brief" data-wgroup="${g.id}" data-ww="${week}"`, "w08-brief-text")
                : `<p class="w08-brief-text">${esc(draft.briefs[g.id])}</p>`}
            </article>`).join("")}
          </section>
        </div>
        <section class="w08-normal-section">
          <div class="w08-normal-head"><h2>平稳推进</h2><span>${normalTasks.length} 项无需特别跟进的进展</span><span class="w08-rule"></span><em>点击条目可展开原文${ctx.edit ? "并编辑" : ""}</em></div>
          <div class="w08-normal-grid">
            ${normalTasks.map((task) => {
              const e = entryOf(task, week);
              const next = nextPlanOf(data, task, week);
              const nextWeek = nextWeekOf(data, week);
              return `<details class="w08-normal">
                <summary><span class="w08-normal-code">${esc(task.code)}</span><span class="w08-normal-name">${esc(task.name)}</span><span class="w08-normal-result">${esc(e.exec.split("；")[0])}</span><i class="dot d-${e.status}"></i></summary>
                <div class="w08-normal-body">
                  <div><span>本周计划</span>${wEd(ctx, e.plan, `data-wtask="${task.id}" data-wfield="plan" data-ww="${week}"`, "w08-normal-text")}</div>
                  <div><span>执行情况</span>${wEd(ctx, e.exec, `data-wtask="${task.id}" data-wfield="exec" data-ww="${week}"`, "w08-normal-text")}</div>
                  ${nextWeek ? `<div><span>下周计划</span>${wEd(ctx, next, `data-wtask="${task.id}" data-wfield="next" data-ww="${week}"`, "w08-normal-text")}</div>` : ""}
                </div>
              </details>`;
            }).join("")}
          </div>
        </section>
      </main>
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // W09 责任人
  // ---------------------------------------------------------------------------
  function renderW09(data, ctx) {
    const ui = ctx.ui;
    const week = ui.week;
    const weekObj = weekByStart(data, week);
    const owners = ownerCatalog(data);
    const owner = ui.owner || "all";
    const shownOwners = owner === "all" ? owners : owners.filter((o) => o.short === owner);
    const drawer = ui.drawer ? taskById(data, ui.drawer) : null;
    return `<div class="w-root w09 ${ctx.edit ? "gw-editing" : ""}">
      <header class="w09-head">
        <div class="w09-top"><div class="w09-brand"><span class="brand-mark">文</span><b>公文助手</b><span>工作计划 <i>/</i> 责任人视图</span></div><div class="w09-top-actions">${ctx.edit ? `<span class="edit-note">${ico("edit", 13)}卡片内编辑</span>` : ""}${weekSwitcher(ctx)}<button type="button" class="btn btn-quiet btn-sm" data-wprint>${ico("download", 14)}导出</button></div></div>
        <div class="w09-hero"><div><h1>每个人，<br>正在推进什么。</h1><p>${esc(data.title)} <span>·</span> ${weekObj.label}（${weekObj.range}）</p></div><div class="w09-hero-side"><b>${data.tasks.length}</b><span>项任务</span><i></i><b>${owners.length}</b><span>位责任人</span><p>同一项协作任务会出现在每位责任人的栏内。</p></div></div>
        <div class="w09-owner-tabs" role="tablist" aria-label="按责任人筛选">
          <button type="button" data-owner-tab="all" class="${owner === "all" ? "is-active" : ""}"><span class="w09-all-dot">${ico("users", 15)}</span>全部 <em>${owners.length} 人</em></button>
          ${owners.map((o) => `<button type="button" data-owner-tab="${esc(o.short)}" class="${owner === o.short ? "is-active" : ""}"><span class="avatar sm" style="background:${GW.ownerColor(o.full)}">${esc(o.short.slice(-1))}</span>${esc(o.short)} <em>${tasksOfOwner(data, o.short).length}</em></button>`).join("")}
        </div>
      </header>
      <main class="w09-board ${owner !== "all" ? "is-single" : ""}" style="--owner-cols:${shownOwners.length}">
        ${shownOwners.map((o) => {
          const items = tasksOfOwner(data, o.short);
          const sc = statusCounts(items, week);
          return `<section class="w09-column">
            <header class="w09-owner-head">
              <div class="w09-owner-id"><span class="avatar lg" style="background:${GW.ownerColor(o.full)}">${esc(o.short.slice(-1))}</span><div><h2>${esc(o.short)}</h2><p>${esc(o.role)}</p></div></div>
              <div class="w09-owner-meta"><span>${items.length} 项</span>${sc.watch ? `<b class="w09-watch-count">${sc.watch} 项关注</b>` : `<b class="w09-ok-count">正常</b>`}</div>
            </header>
            <div class="w09-cards">
              ${items.map((task) => {
                const e = entryOf(task, week);
                const g = groupById(data, task.groupId);
                const next = nextPlanOf(data, task, week);
                return `<article class="w09-card ${ui.drawer === task.id ? "is-open" : ""}">
                  <div class="w09-card-top"><span class="w09-code">${esc(task.code)}</span><span class="w09-card-group">${esc(g.name)}</span>${ctx.edit ? statusSelect(task.id, week, e.status) : statusPill(e.status)}<button type="button" class="icon-btn w09-expand" data-open-task="${task.id}" aria-label="查看 ${esc(task.name)}">${ico("arrow-up-right", 14)}</button></div>
                  <h3>${wEd(ctx, task.name, `data-wtask="${task.id}" data-wfield="name" data-ww="${week}"`, "w09-task-name", true)}</h3>
                  <p class="w09-exec">${wEd(ctx, e.exec, `data-wtask="${task.id}" data-wfield="exec" data-ww="${week}"`, "w09-card-text")}</p>
                  ${next ? `<div class="w09-next"><span>下周</span>${wEd(ctx, next, `data-wtask="${task.id}" data-wfield="next" data-ww="${week}"`, "w09-next-text")}</div>` : ""}
                  <div class="w09-card-foot"><span>${task.owners.length > 1 ? "协作：" + esc(task.owners.map(GW.shortOwner).filter((n) => n !== o.short).join("、")) : "独立负责"}</span><span>${esc(task.source)}</span></div>
                </article>`;
              }).join("")}
            </div>
          </section>`;
        }).join("")}
      </main>
      ${drawer ? renderTaskDrawer(data, ctx, drawer) : ""}
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // W10 交接台
  // ---------------------------------------------------------------------------
  function renderW10(data, ctx) {
    const ui = ctx.ui;
    const week = ui.week;
    const weekObj = weekByStart(data, week);
    const nextWeek = nextWeekOf(data, week);
    const group = ui.group === "all" ? null : groupById(data, ui.group);
    const groups = group ? [group] : data.groups;
    const tasks = groupTasks(data, ui.group);
    const counts = statusCounts(tasks, week);
    return `<div class="w-root w10 ${ctx.edit ? "gw-editing" : ""}">
      <header class="w10-head">
        <div class="w10-top"><div class="w10-brand"><span class="brand-mark">文</span><b>公文助手</b><span>工作计划 <i>/</i> 周际交接</span></div><div class="w10-top-actions">${ctx.edit ? `<span class="edit-note">${ico("edit", 13)}双栏就地编辑</span>` : ""}${weekSwitcher(ctx)}</div></div>
        <div class="w10-hero"><div><div class="w10-issue">第 ${weekObj.isoWeek} 周 → ${nextWeek ? `第 ${nextWeek.isoWeek} 周` : "后续"}</div><h1>把没走完的事，<br>稳稳交到下周。</h1></div><div class="w10-hero-side"><p>交接什么，不只是一句“继续推进”。<br>把本周的原话，与下周的动作放在一起看。</p><div class="w10-hero-stats"><span><i class="dot d-normal"></i>${counts.normal} 正常</span><span><i class="dot d-watch"></i>${counts.watch} 关注</span><span><i class="dot d-lag"></i>${counts.lag} 滞后</span></div></div></div>
        ${groupTabs(ctx, { all: true, cls: "w10-tabs" })}
      </header>
      <main class="w10-main">
        <div class="w10-column-head"><div><span>本周执行</span><b>第 ${weekObj.isoWeek} 周 · ${weekObj.range}</b></div><div class="w10-relay-head"><span>接力</span></div><div><span>下周计划</span><b>${nextWeek ? `第 ${nextWeek.isoWeek} 周 · ${nextWeek.range}` : "样例后续周次"}</b></div></div>
        ${groups.map((g) => {
          const items = tasks.filter((task) => task.groupId === g.id);
          if (!items.length) return "";
          return `<section class="w10-group">
            <div class="w10-group-band"><span>${esc(g.name)}</span><em>${items.length} 项</em><span class="w10-group-line"></span></div>
            ${items.map((task) => {
              const e = entryOf(task, week);
              const next = nextPlanOf(data, task, week);
              return `<article class="w10-row">
                <div class="w10-current">
                  <div class="w10-task-meta"><span class="w10-code">${esc(task.code)}</span><span class="w10-name">${wEd(ctx, task.name, `data-wtask="${task.id}" data-wfield="name" data-ww="${week}"`, "w10-task-name", true)}</span><span class="w10-owners">${ownersHTML(task.owners, 2, "sm")}</span></div>
                  <div class="w10-exec">${wEd(ctx, e.exec, `data-wtask="${task.id}" data-wfield="exec" data-ww="${week}"`, "w10-text")}</div>
                  <div class="w10-source">来源：${esc(task.source)}</div>
                </div>
                <div class="w10-relay">
                  <div class="w10-relay-line"><span></span></div>
                  <div class="w10-relay-node">${ico("arrow-right", 17)}</div>
                  <div class="w10-relay-state">${ctx.edit ? statusSelect(task.id, week, e.status) : statusPill(e.status)}<small>${weekObj.isoWeek} → ${nextWeek ? nextWeek.isoWeek : "—"}</small></div>
                </div>
                <div class="w10-next">
                  <div class="w10-next-label">${nextWeek ? `承接 · ${nextWeek.range}` : "尚未进入后续周次"}</div>
                  ${nextWeek ? (next ? `<div class="w10-next-text">${wEd(ctx, next, `data-wtask="${task.id}" data-wfield="next" data-ww="${week}"`, "w10-text")}</div>` : (ctx.edit ? `<div class="w10-next-text">${wEd(ctx, "", `data-wtask="${task.id}" data-wfield="next" data-ww="${week}"`, "w10-text")}</div>` : `<div class="w10-next-empty">尚未填写下周计划。</div>`)) : `<div class="w10-next-empty">样例到本周为止。</div>`}
                  <div class="w10-next-foot"><i class="dot d-${e.status}"></i>${e.status === "normal" ? "按当前节奏承接" : e.status === "watch" ? "请把卡点一并交接" : "请明确新的完成时间"}</div>
                </div>
              </article>`;
            }).join("")}
          </section>`;
        }).join("")}
      </main>
    </div>`;
  }

  // Read/edit drawer shared by W01 and W09.
  function renderTaskDrawer(data, ctx, task) {
    const week = ctx.ui.week;
    const e = entryOf(task, week);
    const next = nextPlanOf(data, task, week);
    const nextWeek = nextWeekOf(data, week);
    const g = groupById(data, task.groupId);
    const weekObj = weekByStart(data, week);
    return `<div class="gw-overlay" data-wbackdrop>
      <aside class="gw-drawer w-task-drawer" aria-label="任务详情">
        <div class="overlay-head">
          <div><div class="overlay-kicker">${esc(task.code)} · ${esc(g.name)} · 第 ${weekObj.isoWeek} 周</div>${ctx.edit ? `<h2 class="w-drawer-name">${wEd(ctx, task.name, `data-wtask="${task.id}" data-wfield="name" data-ww="${week}"`, "", true)}</h2>` : `<h2>${esc(task.name)}</h2>`}</div>
          <button type="button" class="icon-btn" data-wclose aria-label="关闭">${ico("x", 18)}</button>
        </div>
        <div class="w-drawer-meta">${ownersHTML(task.owners, 4)}<span>${esc(task.owners.join("、"))}</span><i class="tag">${esc(task.priority)}</i><span class="tag">${esc(task.source)}</span></div>
        <div class="w-drawer-status">${ctx.edit ? statusSelect(task.id, week, e.status, "w-drawer-select") : statusPill(e.status, "long")}<span>${weekObj.label} · ${weekObj.range}</span></div>
        <div class="w-drawer-section"><span class="w-drawer-label">本周计划</span>${wEd(ctx, e.plan, `data-wtask="${task.id}" data-wfield="plan" data-ww="${week}"`, "w-drawer-text")}</div>
        <div class="w-drawer-section"><span class="w-drawer-label">执行情况</span>${wEd(ctx, e.exec, `data-wtask="${task.id}" data-wfield="exec" data-ww="${week}"`, "w-drawer-text w-drawer-exec")}</div>
        <div class="w-drawer-section"><span class="w-drawer-label">${nextWeek ? `下周计划 · 第${nextWeek.isoWeek}周` : "后续周次"}</span>${nextWeek ? wEd(ctx, next, `data-wtask="${task.id}" data-wfield="next" data-ww="${week}"`, "w-drawer-text") : `<p class="muted">样例未列更后一周。</p>`}</div>
        <div class="w-drawer-foot">
          ${ctx.edit
            ? `<span class="edit-note">${ico("edit", 13)}已开启编辑 · 修改自动保存</span><button type="button" class="btn btn-dark btn-sm" data-wclose>完成</button>`
            : `<span class="muted">阅读模式</span><button type="button" class="btn btn-dark btn-sm" data-enter-edit>${ico("edit", 14)}编辑这项任务</button>`}
        </div>
      </aside>
    </div>`;
  }

  // ---------------------------------------------------------------------------
  // Shared interaction binder
  // ---------------------------------------------------------------------------
  function bindWeekly(root, ctx, api, conceptId) {
    const data = ctx.data;
    const ui = ctx.ui;

    function ensureSelections() {
      if (conceptId === "w03") {
        const allowed = groupTasks(data, ui.group);
        if (!allowed.some((task) => task.id === ui.focusTask)) ui.focusTask = allowed[0] ? allowed[0].id : data.tasks[0].id;
      }
      if (conceptId === "w05") {
        const allowed = groupTasks(data, ui.group);
        if (!allowed.some((task) => task.id === ui.cellTask)) ui.cellTask = allowed[0] ? allowed[0].id : data.tasks[0].id;
      }
    }

    function applySearch() {
      const input = root.querySelector("[data-w06-search]");
      if (!input) return;
      const query = input.value.trim().toLowerCase();
      ui.query = query;
      let visible = 0;
      root.querySelectorAll(".w06-task-item").forEach((item) => {
        const hit = !query || (item.dataset.search || "").includes(query);
        item.classList.toggle("hidden", !hit);
        if (hit) visible += 1;
      });
      root.querySelectorAll(".w06-index-group").forEach((group) => {
        const any = Array.from(group.querySelectorAll(".w06-task-item")).some((item) => !item.classList.contains("hidden"));
        group.classList.toggle("hidden", !any);
      });
      const empty = root.querySelector(".w06-empty");
      if (empty) empty.classList.toggle("hidden", visible !== 0);
    }

    function updateWCCount() {
      if (conceptId !== "w07") return;
      const target = root.querySelector("[data-wccount]");
      if (!target) return;
      const draft = ensureReportDrafts(data, ui.week);
      target.textContent = `约 ${wordCount(data, ui.week, draft)} 字`;
    }

    function setEditable(el) {
      if (!el) return;
      let text = GW.plainText(el);
      if (el.dataset.wsingle) text = text.replace(/\s*\n\s*/g, " ");
      if (el.dataset.wdoc) {
        data.title = text;
      } else if (el.dataset.wreport) {
        const week = el.dataset.ww || ui.week;
        const draft = ensureReportDrafts(data, week);
        if (el.dataset.wreport === "lead") draft.lead = text;
        if (el.dataset.wreport === "brief") draft.briefs[el.dataset.wgroup] = text;
      } else if (el.dataset.wfollow !== undefined) {
        const week = el.dataset.ww || ui.week;
        const item = (data.followUps[week] || [])[Number(el.dataset.wfollow)];
        if (item) item.text = text;
      } else {
        const task = taskById(data, el.dataset.wtask);
        if (!task) return;
        const week = el.dataset.ww || ui.week;
        const field = el.dataset.wfield;
        if (field === "name") task.name = text;
        if (field === "plan" || field === "exec") {
          if (task.entries[week]) task.entries[week][field] = text;
        }
        if (field === "next") {
          const next = nextWeekOf(data, week);
          if (next && task.entries[next.start]) task.entries[next.start].plan = text;
        }
      }
      api.save();
      updateWCCount();
    }

    root.onclick = (event) => {
      const target = event.target;
      if (target.classList && target.classList.contains("gw-overlay")) {
        if (conceptId === "w01" || conceptId === "w09") { ui.drawer = null; api.refresh(); }
        return;
      }
      const close = target.closest("[data-wclose]");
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
      if (target.closest("[data-wprint]")) {
        window.print();
        return;
      }
      const prev = target.closest("[data-wprev]");
      if (prev) {
        const i = weekIndex(data, ui.week);
        if (i > 0) {
          ui.week = data.weeks[i - 1].start;
          ensureSelections();
          api.refresh();
        }
        return;
      }
      const next = target.closest("[data-wnext]");
      if (next) {
        const i = weekIndex(data, ui.week);
        if (i < data.weeks.length - 1) {
          ui.week = data.weeks[i + 1].start;
          ensureSelections();
          api.refresh();
        }
        return;
      }
      const group = target.closest("[data-wgroup]");
      if (group) {
        ui.group = group.dataset.wgroup;
        if (ui.group === "all") ui.group = "all";
        ensureSelections();
        ui.drawer = null;
        api.refresh();
        return;
      }
      if (target.closest("[data-wedit]")) return;

      if (conceptId === "w01" || conceptId === "w09") {
        const open = target.closest("[data-open-task]");
        if (open && open.dataset.openTask) {
          ui.drawer = open.dataset.openTask;
          api.refresh();
          return;
        }
      }
      if (conceptId === "w03") {
        const cell = target.closest("[data-trace-task]");
        if (cell) {
          ui.focusTask = cell.dataset.traceTask;
          ui.week = cell.dataset.traceWeek;
          api.refresh();
          return;
        }
        const wh = target.closest("[data-trace-week]");
        if (wh) {
          ui.week = wh.dataset.traceWeek;
          ensureSelections();
          api.refresh();
          return;
        }
      }
      if (conceptId === "w05") {
        const cell = target.closest("[data-cell-task]");
        if (cell) {
          ui.cellTask = cell.dataset.cellTask;
          if (cell.dataset.cellWeek) ui.week = cell.dataset.cellWeek;
          api.refresh();
          return;
        }
      }
      if (conceptId === "w06") {
        const pick = target.closest("[data-pick-task]");
        if (pick) {
          ui.taskId = pick.dataset.pickTask;
          api.refresh();
          return;
        }
        const week = target.closest("[data-wtrace-week]");
        if (week) {
          ui.week = week.dataset.wtraceWeek;
          api.refresh();
          return;
        }
      }
      if (conceptId === "w07") {
        const jump = target.closest("[data-jump]");
        if (jump) {
          const node = document.getElementById(jump.dataset.jump);
          if (node) node.scrollIntoView({ behavior: "smooth", block: "start" });
          return;
        }
      }
      if (conceptId === "w09") {
        const tab = target.closest("[data-owner-tab]");
        if (tab) {
          ui.owner = tab.dataset.ownerTab;
          api.refresh();
          return;
        }
      }
    };

    root.onchange = (event) => {
      const weekSelect = event.target.closest("[data-wselect]");
      if (weekSelect) {
        ui.week = weekSelect.value;
        ensureSelections();
        api.refresh();
        return;
      }
      const status = event.target.closest("[data-wstatus-task]");
      if (status) {
        const task = taskById(data, status.dataset.wstatusTask);
        const week = status.dataset.ww;
        if (task && task.entries[week]) {
          task.entries[week].status = status.value;
          api.save();
          api.refresh();
        }
      }
    };

    root.oninput = (event) => {
      if (event.target.matches && event.target.matches("[data-w06-search]")) {
        applySearch();
        return;
      }
      const editable = event.target.closest && event.target.closest("[data-wedit]");
      if (editable) setEditable(editable);
    };

    root.onfocusout = (event) => {
      const editable = event.target.closest && event.target.closest("[data-wedit]");
      if (!editable) return;
      if (!editable.dataset.woriginal) return;
      const required = editable.dataset.wdoc || editable.dataset.wfield === "name";
      if (required && !GW.plainText(editable)) {
        const original = editable.dataset.woriginal;
        editable.textContent = original;
        if (editable.dataset.wdoc) data.title = original;
        else {
          const task = taskById(data, editable.dataset.wtask);
          if (task) task.name = original;
        }
        api.save();
        GW.toast("名称不能为空，已恢复原文", "light");
      }
    };

    root.onkeydown = (event) => {
      if (event.key === "Enter" && !event.shiftKey) {
        const single = event.target.closest && event.target.closest("[data-wedit][data-wsingle]");
        if (single) {
          event.preventDefault();
          single.blur();
        }
      }
    };

    ensureSelections();
    if (conceptId === "w06") applySearch();
    updateWCCount();
  }

  const CONCEPTS = {
    w01: { render: renderW01, ui: () => ({ week: DATA.referenceWeek, group: "all", drawer: null }), editUi: (ui, data) => { if (!ui.drawer) ui.drawer = (data.tasks.find((task) => ui.group === "all" || task.groupId === ui.group) || data.tasks[0]).id; } },
    w02: { render: renderW02, ui: () => ({ week: DATA.referenceWeek, group: "g1" }) },
    w03: { render: renderW03, ui: () => ({ week: DATA.referenceWeek, group: "all", focusTask: "t1" }) },
    w04: { render: renderW04, ui: () => ({ week: DATA.referenceWeek, group: "g1" }) },
    w05: { render: renderW05, ui: () => ({ week: DATA.referenceWeek, group: "g1", cellTask: "t1" }) },
    w06: { render: renderW06, ui: () => ({ week: DATA.referenceWeek, taskId: "t1", query: "" }) },
    w07: { render: renderW07, ui: () => ({ week: DATA.referenceWeek }) },
    w08: { render: renderW08, ui: () => ({ week: DATA.referenceWeek, group: "all" }) },
    w09: { render: renderW09, ui: () => ({ week: DATA.referenceWeek, owner: "all", drawer: null }), editUi: (ui, data) => { if (!ui.drawer) ui.drawer = data.tasks[0].id; } },
    w10: { render: renderW10, ui: () => ({ week: DATA.referenceWeek, group: "g1" }) }
  };

  window.GWWeekly = {
    mount(id) {
      const config = CONCEPTS[id];
      if (!config) throw new Error(`Unknown weekly concept ${id}`);
      return GW.mountConcept({
        id,
        kind: "weekly",
        initial: DATA,
        createUi: config.ui,
        onEnterEdit: config.editUi,
        beforeRender(ctx) {
          const week = ctx.ui.week || ctx.data.referenceWeek;
          if (id === "w07" || id === "w08") ensureReportDrafts(ctx.data, week);
          if (id === "w03") {
            const allowed = groupTasks(ctx.data, ctx.ui.group);
            if (!allowed.some((task) => task.id === ctx.ui.focusTask)) ctx.ui.focusTask = allowed[0] ? allowed[0].id : ctx.data.tasks[0].id;
          }
          if (id === "w05") {
            const allowed = groupTasks(ctx.data, ctx.ui.group);
            if (!allowed.some((task) => task.id === ctx.ui.cellTask)) ctx.ui.cellTask = allowed[0] ? allowed[0].id : ctx.data.tasks[0].id;
          }
        },
        render: config.render,
        bind(root, ctx, api) { bindWeekly(root, ctx, api, id); }
      });
    }
  };
})();
