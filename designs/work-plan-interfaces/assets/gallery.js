(function () {
  "use strict";
  const GW = window.GW;
  const CATALOG = window.GW_CATALOG || [];
  const STORAGE_KEY = "gw-work-plan-candidates:v1";
  const ico = GW.icon;
  const esc = GW.esc;
  let kind = "all";
  let onlyCandidates = false;
  let candidates = [];

  try {
    const stored = JSON.parse(localStorage.getItem(STORAGE_KEY) || "[]");
    if (Array.isArray(stored)) candidates = stored.filter((id) => CATALOG.some((c) => c.id === id));
  } catch (error) { candidates = []; }

  const root = document.getElementById("groot");
  const empty = document.getElementById("gEmpty");
  const tabs = document.querySelectorAll("[data-gkind]");
  const candidateFilter = document.getElementById("gShowCand");
  const dock = document.getElementById("gCandDock");
  const dockCopy = document.getElementById("gDockCopy");
  const emptyReset = document.getElementById("gEmptyReset");
  const toastHost = document.getElementById("gToastHost");

  function save() {
    try { localStorage.setItem(STORAGE_KEY, JSON.stringify(candidates)); } catch (error) { /* ignore */ }
  }

  function toast(message) {
    const node = document.createElement("div");
    node.className = "g-toast";
    node.textContent = message;
    toastHost.appendChild(node);
    window.setTimeout(() => node.remove(), 2400);
  }

  function isPicked(id) {
    return candidates.includes(id);
  }

  function typeLabel(item) {
    return item.kind === "weekly" ? "周报表" : "路线图";
  }

  function cardHTML(item) {
    const picked = isPicked(item.id);
    const href = item.kind === "weekly" ? `weekly/${item.id}.html` : `roadmap/${item.id}.html`;
    return `<article class="g-card ${picked ? "is-picked" : ""}" data-id="${item.id}">
      <a class="g-visual" href="${href}" aria-label="打开 ${esc(item.code)} ${esc(item.name)} 界面原型">
        <img src="screenshots/thumbs/${item.id}.webp" alt="${esc(item.code)} ${esc(item.name)}：${esc(item.family)}界面预览" loading="lazy" width="900" height="625">
        <span class="g-visual-code">${item.code}</span>
        <span class="g-visual-open">打开原型 ${ico("arrow-up-right", 13)}</span>
      </a>
      <div class="g-card-body">
        <div class="g-card-top"><span class="g-family">${esc(item.family)}</span><span class="g-palette" aria-label="方案色板">${item.palette.map((color) => `<i style="background:${esc(color)}"></i>`).join("")}</span></div>
        <h3><a href="${href}">${esc(item.name)}</a></h3>
        <p class="g-tagline">${esc(item.tagline)}</p>
        <p class="g-job"><span>适合</span><strong>${esc(item.job)}</strong></p>
        <p class="g-desc"><span>布局</span><span>${esc(item.layout)}</span></p>
        <p class="g-edit"><span>编辑</span><span>${esc(item.edit)}</span></p>
        <div class="g-tags">${item.tags.map((tag) => `<span>${esc(tag)}</span>`).join("")}</div>
        <div class="g-actions">
          <a class="g-open" href="${href}">查看界面 ${ico("arrow-right", 14)}</a>
          <a class="g-edit-link" href="${href}?mode=edit">直接进编辑</a>
          <button type="button" class="g-candidate ${picked ? "is-picked" : ""}" data-candidate="${item.id}" aria-pressed="${picked ? "true" : "false"}">${picked ? ico("check", 12) + "已加入候选" : ico("plus", 12) + "加入候选"}</button>
        </div>
      </div>
    </article>`;
  }

  function sectionHTML(kindId, items) {
    const meta = kindId === "weekly"
      ? { index: "01", label: "周报表", title: "把一周讲清楚", desc: "从总览、流程、台账到成稿，把“计划—执行—下周”放进不同的工作方式。" }
      : { index: "02", label: "路线图", title: "把一年排明白", desc: "围绕任务、节点、到期月、验收与责任人，展开不同的年度督办方式。" };
    if (!items.length) return "";
    return `<section class="g-section" aria-labelledby="g-section-${kindId}">
      <header class="g-section-head">
        <div class="g-section-title"><span>${meta.index} / ${meta.label}</span><h2 id="g-section-${kindId}">${meta.title}</h2><em>${items.length} 个方向</em></div>
        <p>${meta.desc}</p>
      </header>
      <div class="g-grid">${items.map(cardHTML).join("")}</div>
    </section>`;
  }

  function visibleItems(kindId) {
    return CATALOG.filter((item) => item.kind === kindId && (!onlyCandidates || isPicked(item.id)));
  }

  function updateChrome() {
    tabs.forEach((tab) => {
      const active = tab.dataset.gkind === kind;
      tab.classList.toggle("is-active", active);
      tab.setAttribute("aria-pressed", active ? "true" : "false");
    });
    const count = candidates.length;
    const total = kind === "all" ? CATALOG.length : CATALOG.filter((item) => item.kind === kind).length;
    const label = onlyCandidates ? `候选 ${count} 个` : `共 ${total} 个方案`;
    document.getElementById("gResultCount").textContent = label;
    document.getElementById("gCandCount").textContent = count;
    document.getElementById("gDockCount").textContent = count;
    candidateFilter.classList.toggle("is-active", onlyCandidates);
    candidateFilter.setAttribute("aria-pressed", onlyCandidates ? "true" : "false");
    candidateFilter.querySelector("em").textContent = count;
    document.getElementById("gDockToggle").textContent = onlyCandidates ? "显示全部方案" : "只看候选";
    dockCopy.disabled = count === 0;
  }

  function render() {
    const weekly = visibleItems("weekly");
    const roadmap = visibleItems("roadmap");
    let html = "";
    if (kind === "all" || kind === "weekly") html += sectionHTML("weekly", weekly);
    if (kind === "all" || kind === "roadmap") html += sectionHTML("roadmap", roadmap);
    root.innerHTML = html;
    const emptyVisible = (weekly.length + roadmap.length) === 0;
    empty.classList.toggle("is-visible", emptyVisible);
    updateChrome();
  }

  function toggleCandidate(id, button) {
    const index = candidates.indexOf(id);
    if (index >= 0) candidates.splice(index, 1);
    else candidates.push(id);
    save();
    if (onlyCandidates) {
      render();
      return;
    }
    const picked = isPicked(id);
    const buttonEl = button || root.querySelector(`[data-candidate="${id}"]`);
    if (buttonEl) {
      buttonEl.classList.toggle("is-picked", picked);
      buttonEl.setAttribute("aria-pressed", picked ? "true" : "false");
      buttonEl.innerHTML = picked ? `${ico("check", 12)}已加入候选` : `${ico("plus", 12)}加入候选`;
    }
    const card = root.querySelector(`.g-card[data-id="${id}"]`);
    if (card) card.classList.toggle("is-picked", picked);
    updateChrome();
    toast(picked ? "已加入候选，最后可在底部复制清单" : "已从候选移除");
  }

  function copyShortlist() {
    const ordered = CATALOG.filter((item) => isPicked(item.id));
    if (!ordered.length) {
      toast("还没有候选方案");
      return;
    }
    const text = "工作计划界面方向候选\n" + ordered.map((item) => `${item.code} ${item.name}（${typeLabel(item)} · ${item.family}）`).join("\n");
    const fallback = () => {
      try {
        const area = document.createElement("textarea");
        area.value = text;
        area.style.position = "fixed";
        area.style.opacity = "0";
        document.body.appendChild(area);
        area.select();
        const ok = document.execCommand("copy");
        area.remove();
        toast(ok ? "候选清单已复制" : "浏览器未允许复制，请手动记录");
      } catch (error) { toast("浏览器未允许复制，请手动记录"); }
    };
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(() => toast("候选清单已复制"), fallback);
    } else fallback();
  }

  root.addEventListener("click", (event) => {
    const candidate = event.target.closest("[data-candidate]");
    if (candidate) {
      toggleCandidate(candidate.dataset.candidate, candidate);
    }
  });

  tabs.forEach((tab) => {
    tab.addEventListener("click", () => {
      kind = tab.dataset.gkind;
      render();
      const bar = document.querySelector(".g-filter-bar");
      const top = bar.getBoundingClientRect().top + window.scrollY;
      if (window.scrollY > top) window.scrollTo({ top });
    });
  });

  candidateFilter.addEventListener("click", () => {
    onlyCandidates = !onlyCandidates;
    render();
  });
  document.getElementById("gDockToggle").addEventListener("click", () => {
    if (!onlyCandidates && candidates.length === 0) {
      toast("先点方案右下角的“加入候选”");
      return;
    }
    onlyCandidates = !onlyCandidates;
    render();
    if (onlyCandidates) window.scrollTo({ top: document.getElementById("groot").getBoundingClientRect().top + window.scrollY - 64, behavior: "smooth" });
  });
  dockCopy.addEventListener("click", copyShortlist);
  emptyReset.addEventListener("click", () => {
    kind = "all";
    onlyCandidates = false;
    render();
  });

  // Populate static counts from the catalog so they cannot drift.
  document.getElementById("gCountAll").textContent = CATALOG.length;
  document.getElementById("gCountWeekly").textContent = CATALOG.filter((item) => item.kind === "weekly").length;
  document.getElementById("gCountRoadmap").textContent = CATALOG.filter((item) => item.kind === "roadmap").length;
  render();
})();
