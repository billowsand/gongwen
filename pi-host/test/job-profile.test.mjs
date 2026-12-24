import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  createModels,
  fauxAssistantMessage,
  fauxProvider,
  fauxToolCall,
} from "@earendil-works/pi-ai";
import { createHash } from "node:crypto";
import { runAgentJob } from "../src/agent.mjs";
import { ProtocolError, PROTOCOL_VERSION, validateInit } from "../src/protocol.mjs";
import { writeDocumentReceipt } from "../src/delivery.mjs";
import { validateStyleDraft } from "../src/style.mjs";
import { REGULAR_TOOL_LIMIT, PHASED_TOOL_LIMIT } from "../src/budget.mjs";
import {
  MAX_QUESTION_BATCHES,
  MAX_QUESTIONS,
  MAX_TOOL_CALLS,
  WIKI_TOOL_LIMIT,
} from "../src/bridge.mjs";
import {
  DELIVERY_KINDS,
  DOCUMENT_SKILLS,
  SUBMIT_TASK_TOOL,
  TASK_EXTRACT_SKILL,
  TASK_FILL_SKILL,
  WIKI_FRAME_SKILL,
  WIKI_READ_TOOLS,
  WIKI_UPDATE_SKILL,
  WIKI_WRITE_SKILL,
  deriveProfile,
  profileOf,
  resolveJobProfile,
} from "../src/job-profile.mjs";

const repoFile = (rel) => fs.readFileSync(new URL(`../../${rel}`, import.meta.url), "utf8");

function rustConst(source, name) {
  const match = source.match(new RegExp(`const\\s+${name}:\\s*(?:u32|usize)\\s*=\\s*([0-9_]+)`));
  assert.ok(match, `Rust 源码中找不到常量 ${name}`);
  return Number(match[1].replaceAll("_", ""));
}

test("Rust 与 host 的工具、提问、维基预算常量一致", () => {
  const protocolRs = repoFile("src/pi_agent/protocol.rs");
  const processRs = repoFile("src/pi_agent/process.rs");
  const toolsRs = repoFile("src/pi_agent/tools.rs");

  assert.equal(REGULAR_TOOL_LIMIT, rustConst(protocolRs, "MAX_REGULAR_TOOL_CALLS"));
  assert.equal(PHASED_TOOL_LIMIT, rustConst(protocolRs, "MAX_TOTAL_TOOL_CALLS"));
  assert.equal(MAX_TOOL_CALLS, rustConst(protocolRs, "MAX_REGULAR_TOOL_CALLS"));
  assert.equal(MAX_QUESTION_BATCHES, rustConst(processRs, "MAX_QUESTION_BATCHES"));
  assert.equal(MAX_QUESTIONS, rustConst(processRs, "MAX_QUESTIONS_PER_BATCH"));
  assert.equal(WIKI_TOOL_LIMIT, rustConst(toolsRs, "WIKI_TOOL_BUDGET"));

  const wikiToolsRs = toolsRs.match(/fn is_wiki_tool\([^)]*\)[^{]*\{([\s\S]*?)\n\s*\}/)?.[1] ?? "";
  for (const name of WIKI_READ_TOOLS) {
    assert.ok(wikiToolsRs.includes(`"${name}"`), `Rust is_wiki_tool 缺少 ${name}`);
  }
  assert.equal(new Set(WIKI_READ_TOOLS).size, WIKI_READ_TOOLS.length);
});

test("Rust job_spec 与 host job-profile 技能表一致", () => {
  const specRs = repoFile("src/pi_agent/job_spec.rs");
  for (const skill of DOCUMENT_SKILLS) {
    assert.ok(specRs.includes(`"${skill}"`), `job_spec.rs 缺少正文技能 ${skill}`);
  }
  for (const name of [
    "TASK_EXTRACT_SKILL", "TASK_FILL_SKILL", "WIKI_FRAME_SKILL", "WIKI_WRITE_SKILL",
    "WIKI_UPDATE_SKILL", "STYLE_SKILL",
  ]) {
    assert.ok(specRs.includes(`pi_skills::${name}`), `job_spec.rs 应引用 pi_skills::${name}`);
  }
  const skillsRs = repoFile("src/pi_agent/skills/mod.rs");
  for (const skill of [...DOCUMENT_SKILLS, "gongwen-extract"]) {
    assert.ok(skillsRs.includes(`"${skill}"`), `skills/mod.rs 缺少 ${skill}`);
  }
});

test("deriveProfile 覆盖各作业类别，显式 jobProfile 只能与权威推导一致", () => {
  const cases = [
    [{ skill: "gongwen-draft" }, "writing", "document"],
    [{ skill: "gongwen-extract" }, "writing", "report"],
    [{ skill: TASK_EXTRACT_SKILL }, "task_extract", "task"],
    [{ skill: TASK_FILL_SKILL }, "task_fill", "task"],
    [{ skill: WIKI_FRAME_SKILL }, "wiki_frame", "task"],
    [{ skill: WIKI_WRITE_SKILL }, "wiki_write", "task"],
    [{ skill: WIKI_UPDATE_SKILL }, "wiki_update", "task"],
    [{ skill: "gongwen-style-learn" }, "style", "style"],
    [{ skill: "my-custom" }, "custom", null],
    [{}, "writing", null],
  ];
  for (const [task, kind, delivery] of cases) {
    const profile = deriveProfile(task);
    assert.equal(profile.kind, kind, JSON.stringify(task));
    assert.equal(profile.delivery, delivery, JSON.stringify(task));
    assert.ok(DELIVERY_KINDS.includes(profile.delivery) || profile.delivery === null);
    assert.deepEqual(resolveJobProfile(task, profile), profile);
    assert.deepEqual(profileOf({ ...task, jobProfile: profile }), profile);
  }
  // frame 只给知识库检索，整编/更新才给 wiki_*，任务给 task_search/read。
  assert.deepEqual(deriveProfile({ skill: WIKI_FRAME_SKILL }).domainTools, ["kb_search", "kb_read", "current_date"]);
  assert.ok(deriveProfile({ skill: WIKI_WRITE_SKILL }).domainTools.includes("wiki_search"));
  assert.ok(deriveProfile({ skill: TASK_EXTRACT_SKILL }).domainTools.includes("task_search"));
  assert.equal(deriveProfile({ skill: WIKI_UPDATE_SKILL }).phasedAllowed, false);
  assert.equal(deriveProfile({ skill: TASK_EXTRACT_SKILL }).phasedAllowed, true);
});

function initFor(taskExtra, jobProfile) {
  return {
    type: "init",
    protocol: PROTOCOL_VERSION,
    requestId: "req-jp",
    runId: "run-jp",
    workspace: { root: "/tmp/gw-jp-ws", state: "/tmp/gw-jp-state", delivery: "/tmp/gw-jp-run" },
    model: { baseUrl: "http://127.0.0.1:9/v1", modelId: "stub", contextWindow: 32768, maxTokens: 1024 },
    task: { request: "整理", kind: "任务整理", systemDate: "2026-12-24", ...taskExtra },
    ...(jobProfile === undefined ? {} : { jobProfile }),
  };
}

test("validateInit 规范化 jobProfile：缺省补齐、一致接受、提权篡改拒绝", () => {
  const base = validateInit(initFor({ skill: TASK_EXTRACT_SKILL }));
  assert.deepEqual(base.jobProfile, deriveProfile({ skill: TASK_EXTRACT_SKILL }));
  assert.equal(base.task.jobProfile, undefined);
  assert.deepEqual(profileOf(base.task), base.jobProfile);

  const explicit = validateInit(initFor({ skill: WIKI_FRAME_SKILL }, deriveProfile({ skill: WIKI_FRAME_SKILL })));
  assert.equal(explicit.jobProfile.kind, "wiki_frame");
  assert.deepEqual(explicit.jobProfile.domainTools, ["kb_search", "kb_read", "current_date"]);

  // 尝试借 jobProfile 给 frame 加 wiki_search 工具、把 task 交付改成 document、放宽回执类型都必须拒。
  const tamperedTools = { ...deriveProfile({ skill: WIKI_FRAME_SKILL }), domainTools: ["kb_search", "kb_read", "current_date", "wiki_search"] };
  assert.throws(() => validateInit(initFor({ skill: WIKI_FRAME_SKILL }, tamperedTools)), ProtocolError);
  const tamperedDelivery = { ...deriveProfile({ skill: TASK_EXTRACT_SKILL }), delivery: "document", submitTool: "submit_document" };
  assert.throws(() => validateInit(initFor({ skill: TASK_EXTRACT_SKILL }, tamperedDelivery)), ProtocolError);
  const tamperedReceipt = { ...deriveProfile({ skill: TASK_EXTRACT_SKILL }), receiptKinds: ["task", "document"] };
  assert.throws(() => validateInit(initFor({ skill: TASK_EXTRACT_SKILL }, tamperedReceipt)), ProtocolError);
  const phasedWiki = { ...deriveProfile({ skill: WIKI_WRITE_SKILL }), phasedAllowed: true };
  assert.throws(() => validateInit(initFor({ skill: WIKI_WRITE_SKILL }, phasedWiki)), ProtocolError);
});

test("风格档案 golden 共享夹具与 Rust validate_draft 同判", () => {
  const dir = new URL("../../tests/fixtures/pi_delivery/style/", import.meta.url);
  const names = fs.readdirSync(dir).filter((name) => name.endsWith(".json")).sort();
  assert.ok(names.length >= 15, `风格共享夹具数量不足：${names.length}`);
  for (const name of names) {
    const fixture = JSON.parse(fs.readFileSync(new URL(name, dir), "utf8"));
    if (fixture.expectOk) {
      assert.doesNotThrow(() => validateStyleDraft(fixture.text), `${name} 应通过`);
    } else {
      assert.throws(() => validateStyleDraft(fixture.text), undefined, `${name} 应被拒`);
    }
  }
});

function taskFixture() {
  const base = fs.mkdtempSync(path.join(os.tmpdir(), "gongwen-jp-task-"));
  const root = path.join(base, "workspace");
  const run = path.join(base, "run");
  for (const sub of ["input/materials", "work", "skills/gongwen-markdown", "skills/pi-skills/gongwen-task-extract"]) {
    fs.mkdirSync(path.join(root, sub), { recursive: true });
  }
  fs.mkdirSync(run, { recursive: true });
  const material = "办公室负责本周完成台账整理。\n责任人：李四。\n";
  fs.writeFileSync(path.join(root, "input/current.md"), "");
  fs.writeFileSync(path.join(root, "input/request.md"), "整理本周材料。");
  fs.writeFileSync(path.join(root, "input/materials/01.md"), material);
  fs.writeFileSync(path.join(root, "input/materials/index.json"), "[]");
  return { base, root, run };
}

const EXTRACT_JSON = JSON.stringify({
  mode: "extract",
  items: [{
    kind: "new_task", task_id: null, name: "台账整理", owner: "李四", progress: null,
    next_step: null, risks: null, deadline: null, speaker: null, about: null, note: null,
    evidence: "办公室负责本周完成台账整理",
  }],
  notes: [],
});
const call = (name, args) => fauxAssistantMessage([fauxToolCall(name, args)], { stopReason: "toolUse" });

test("任务作业显式 jobProfile 交付、resume 回执重放不调模型、错类回执拒绝", { timeout: 30_000 }, async () => {
  const space = taskFixture();
  try {
    const rawInit = initFor({
      skill: TASK_EXTRACT_SKILL,
      materials: [{ file: "input/materials/01.md", title: "本周材料", source: "测试", role: "fact", sha256: "0".repeat(64), bytes: 60 }],
    }, deriveProfile({ skill: TASK_EXTRACT_SKILL }));
    const config = validateInit({ ...rawInit, workspace: { root: space.root, delivery: space.run, state: path.join(space.run, "session") } });
    const makeBackend = () => {
      const faux = fauxProvider({ provider: "faux-jp", models: [{ id: "stub", contextWindow: 32768, maxTokens: 4096 }] });
      const models = createModels();
      models.setProvider(faux.provider);
      return { faux, models, model: faux.getModel() };
    };
    const first = makeBackend();
    first.faux.setResponses([
      call("write", { path: "work/task.json", content: EXTRACT_JSON }),
      call(SUBMIT_TASK_TOOL, { path: "work/task.json", summary: "整理完成" }),
    ]);
    const delivered = await runAgentJob({ config, ...first, emit: () => {} });
    assert.equal(delivered.snapshot.receipt.kind, "task");
    assert.equal(profileOf(config.task).kind, "task_extract");

    // 直接重放：0 模型调用（重放前就返回，faux 用抛错函数兜底）。
    const replayBackend = makeBackend();
    replayBackend.faux.setResponses([() => { throw new Error("回执重放不应调用模型"); }]);
    const resumeConfig = { ...config, recovery: { resume: true } };
    const replay = await runAgentJob({ config: resumeConfig, ...replayBackend, emit: () => {} });
    assert.equal(replay.receipt.kind, "task");
    assert.equal(replay.receipt.runId, "run-jp");

    // 已有正文回执却按任务作业恢复：拒绝 receipt_kind_mismatch。
    const docContent = "# 正文\n";
    writeDocumentReceipt(space.run, {
      runId: "run-jp", requestId: "req-jp", relative: "work/final.md",
      content: docContent, sha256: createHash("sha256").update(docContent).digest("hex"),
      bytes: Buffer.byteLength(docContent, "utf8"), summary: "错误类型", callId: "c1",
    });
    await assert.rejects(
      () => runAgentJob({ config: resumeConfig, ...makeBackend(), emit: () => {} }),
      (error) => error.code === "receipt_kind_mismatch",
    );
  } finally {
    fs.rmSync(space.base, { recursive: true, force: true });
  }
});

test("共享 job_profiles.json 黄金夹具：host 推导一致且 resolveJobProfile 接受、拒绝篡改", () => {
  const rows = JSON.parse(repoFile("tests/fixtures/pi_jobs/job_profiles.json"));
  assert.ok(rows.length >= 15);
  for (const row of rows) {
    const derived = deriveProfile({ skill: row.skill });
    assert.deepEqual(derived, row.profile, `skill=${row.skill} 的推导与黄金夹具不一致`);
    assert.deepEqual(resolveJobProfile({ skill: row.skill }, row.profile), derived);
    // 从 Rust camelCase 序列化还原后再下发（serde_json 键序不同不影响解析）
    const roundTripped = JSON.parse(JSON.stringify(row.profile));
    assert.deepEqual(resolveJobProfile({ skill: row.skill }, roundTripped), derived);
    const tampered = { ...row.profile, phasedAllowed: !row.profile.phasedAllowed };
    assert.throws(() => resolveJobProfile({ skill: row.skill }, tampered), /jobProfile/);
  }
});
