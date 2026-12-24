//! Pi 作业规格单表（host 侧）：交付通道、提交工具、工具白名单、回执类型与策略倾向的唯一来源。
//
// 本模块不 import 任何内部模块，避免 protocol/task/style/budget/agent/prompt 循环依赖。
// 与 Rust `src/pi_agent/job_spec.rs` 的 `wire_profile` 输出逐字段一致；Rust 在 init 里下发
// `jobProfile` 时，`resolveJobProfile` 会核对它与本模块按 `task.skill` 推导的结果完全一致，
// 防止调用方借 `jobProfile` 扩大工具面或改换交付通道。

export const SUBMIT_DOCUMENT_TOOL = "submit_document";
export const FINISH_REPORT_TOOL = "finish_report";
export const SUBMIT_STYLE_TOOL = "submit_style";
export const SUBMIT_TASK_TOOL = "submit_task";

export const DELIVERY_KINDS = Object.freeze(["document", "report", "style", "task"]);

export const SUBMIT_TOOL_FOR_DELIVERY = Object.freeze({
  document: SUBMIT_DOCUMENT_TOOL,
  report: FINISH_REPORT_TOOL,
  style: SUBMIT_STYLE_TOOL,
  task: SUBMIT_TASK_TOOL,
});

export const STYLE_SKILL = "gongwen-style-learn";
export const EXTRACT_REPORT_SKILL = "gongwen-extract";
export const TASK_EXTRACT_SKILL = "gongwen-task-extract";
export const TASK_FILL_SKILL = "gongwen-task-fill";
export const WIKI_FRAME_SKILL = "gongwen-wiki-frame";
export const WIKI_WRITE_SKILL = "gongwen-wiki-write";
export const WIKI_UPDATE_SKILL = "gongwen-wiki-update";

export const DOCUMENT_SKILLS = Object.freeze([
  "gongwen-draft",
  "gongwen-revise",
  "gongwen-imitate",
  "gongwen-research",
  "gongwen-reply",
]);
const DOCUMENT_SKILL_SET = new Set(DOCUMENT_SKILLS);

export function isDocumentSkill(skill) {
  return DOCUMENT_SKILL_SET.has(skill);
}

export const WIKI_DELIVERY_BY_SKILL = Object.freeze({
  [WIKI_FRAME_SKILL]: Object.freeze({ file: "work/frame.json", key: "themes" }),
  [WIKI_WRITE_SKILL]: Object.freeze({ file: "work/pages.json", key: "pages" }),
  [WIKI_UPDATE_SKILL]: Object.freeze({ file: "work/pages.json", key: "pages" }),
});

export const WIKI_READ_TOOLS = Object.freeze(["wiki_search", "wiki_read", "wiki_links", "wiki_doc_read"]);
const KB_BASE_TOOLS = Object.freeze(["kb_search", "kb_read", "current_date"]);
const TASK_BASE_TOOLS = Object.freeze(["task_search", "task_read", "vocab_search", "current_date"]);

const PROFILE_KINDS = new Set([
  "writing", "custom", "task_extract", "task_fill", "wiki_frame", "wiki_write", "wiki_update", "style",
]);

/** 纯推导：只按技能名得出规范化作业档案（不读 `task.jobProfile`，避免自引用）。 */
export function deriveProfile(task) {
  const skill = typeof task?.skill === "string" ? task.skill : "";
  if (skill === STYLE_SKILL) {
    return {
      kind: "style",
      delivery: "style",
      submitTool: SUBMIT_STYLE_TOOL,
      deliverFile: "work/style.json",
      domainTools: [],
      receiptKinds: ["style"],
      reportLike: true,
      phasedAllowed: true,
    };
  }
  if (skill === TASK_EXTRACT_SKILL || skill === TASK_FILL_SKILL) {
    return {
      kind: skill === TASK_EXTRACT_SKILL ? "task_extract" : "task_fill",
      delivery: "task",
      submitTool: SUBMIT_TASK_TOOL,
      deliverFile: "work/task.json",
      domainTools: [...TASK_BASE_TOOLS, ...WIKI_READ_TOOLS],
      receiptKinds: ["task"],
      reportLike: true,
      phasedAllowed: true,
    };
  }
  const wiki = WIKI_DELIVERY_BY_SKILL[skill];
  if (wiki) {
    return {
      kind: wiki.key === "themes" ? "wiki_frame" : skill === WIKI_WRITE_SKILL ? "wiki_write" : "wiki_update",
      delivery: "task",
      submitTool: SUBMIT_TASK_TOOL,
      deliverFile: wiki.file,
      domainTools: wiki.key === "pages"
        ? [...KB_BASE_TOOLS, ...WIKI_READ_TOOLS]
        : [...KB_BASE_TOOLS],
      receiptKinds: ["task"],
      reportLike: true,
      phasedAllowed: false,
    };
  }
  if (DOCUMENT_SKILL_SET.has(skill)) {
    return {
      kind: "writing",
      delivery: "document",
      submitTool: SUBMIT_DOCUMENT_TOOL,
      deliverFile: "work/final.md",
      domainTools: null,
      receiptKinds: ["document", "report"],
      reportLike: false,
      phasedAllowed: true,
    };
  }
  if (skill === EXTRACT_REPORT_SKILL) {
    return {
      kind: "writing",
      delivery: "report",
      submitTool: FINISH_REPORT_TOOL,
      deliverFile: "work/final.md",
      domainTools: null,
      receiptKinds: ["document", "report"],
      reportLike: true,
      phasedAllowed: true,
    };
  }
  return {
    kind: skill ? "custom" : "writing",
    delivery: null,
    submitTool: null,
    deliverFile: "work/final.md",
    domainTools: null,
    receiptKinds: ["document", "report"],
    reportLike: false,
    phasedAllowed: true,
  };
}

function isStringArray(value) {
  return Array.isArray(value) && value.every((item) => typeof item === "string");
}

function sameArray(left, right) {
  return Array.isArray(left) && Array.isArray(right)
    && left.length === right.length && left.every((item, index) => item === right[index]);
}

/** 校验显式 jobProfile 形状，并与权威推导逐项比对；返回权威规范化对象。 */
export function resolveJobProfile(task, explicit) {
  const expected = deriveProfile(task);
  if (explicit === undefined || explicit === null) return expected;
  if (!explicit || typeof explicit !== "object" || Array.isArray(explicit)) {
    throw new Error("jobProfile 必须是 JSON 对象");
  }
  if (!PROFILE_KINDS.has(explicit.kind)) {
    throw new Error(`jobProfile.kind 不受支持：${String(explicit.kind)}`);
  }
  if (explicit.delivery !== null && !DELIVERY_KINDS.includes(explicit.delivery)) {
    throw new Error(`jobProfile.delivery 不受支持：${String(explicit.delivery)}`);
  }
  if (explicit.submitTool !== null && typeof explicit.submitTool !== "string") {
    throw new Error("jobProfile.submitTool 必须是字符串或 null");
  }
  if (typeof explicit.deliverFile !== "string" || !explicit.deliverFile.startsWith("work/")) {
    throw new Error("jobProfile.deliverFile 必须是 work/ 下的路径");
  }
  if (explicit.domainTools !== null && !isStringArray(explicit.domainTools)) {
    throw new Error("jobProfile.domainTools 必须是字符串数组或 null");
  }
  if (!isStringArray(explicit.receiptKinds) || explicit.receiptKinds.length === 0) {
    throw new Error("jobProfile.receiptKinds 必须是非空字符串数组");
  }
  if (typeof explicit.reportLike !== "boolean" || typeof explicit.phasedAllowed !== "boolean") {
    throw new Error("jobProfile.reportLike / phasedAllowed 必须是布尔值");
  }
  const matches = explicit.kind === expected.kind
    && explicit.delivery === expected.delivery
    && explicit.submitTool === expected.submitTool
    && explicit.deliverFile === expected.deliverFile
    && (explicit.domainTools === null
      ? expected.domainTools === null
      : sameArray(explicit.domainTools, expected.domainTools))
    && sameArray(explicit.receiptKinds, expected.receiptKinds)
    && explicit.reportLike === expected.reportLike
    && explicit.phasedAllowed === expected.phasedAllowed;
  if (!matches) {
    throw new Error("jobProfile 与本轮技能推导出的交付与工具规格不一致，已拒绝");
  }
  return expected;
}

/** 读取作业档案：内部一律按当前 `task.skill` 纯推导，不缓存到 task 上（防止展开改 skill 后带旧档案）。 */
export function profileOf(task) {
  return deriveProfile(task);
}
