#!/usr/bin/env python3
"""Build the scale-demo dataset for the two MDEX-style final workbenches.

The eleven real weekly tasks and six real roadmap tasks from the earlier
exploration are used as seeds. Around them this script synthesises a realistic
working-paper scenario with:

  weekly   5 groups x 15 tasks = 75 tasks x 7 weeks
  roadmap  6 categories x 20 tasks = 120 tasks, about 24-25 nodes per category

Everything synthesised is demo data and is marked as such in the UI.
"""
from __future__ import annotations

import json
import re
from datetime import date, timedelta
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
OLD = ROOT / "designs/work-plan-interfaces/assets/data.js"
OUT = ROOT / "designs/work-plan-final/assets/data.js"

WEEK_STARTS = [
    "2026-11-02", "2026-11-09", "2026-11-16", "2026-11-23",
    "2026-11-30", "2026-12-07", "2026-12-14",
]
REF_WEEK = "2026-11-16"
REF_MONTH = "2026-11"
ROAD_MONTHS = [
    "2026-03", "2026-04", "2026-05", "2026-06", "2026-07", "2026-08",
    "2026-09", "2026-10", "2026-11", "2026-12", "2027-01", "2027-02",
    "2027-03", "2027-04", "2027-05", "2027-06",
]

ROSTER = [
    {"short": "周明", "full": "周明（教学运行科）", "role": "教学运行科"},
    {"short": "林悦", "full": "林悦（教务值班）", "role": "教务值班"},
    {"short": "高远", "full": "高远（质量办）", "role": "质量办"},
    {"short": "陈晨", "full": "陈晨（学生工作科）", "role": "学生工作科"},
    {"short": "吴桐", "full": "吴桐（后勤保障科）", "role": "后勤保障科"},
    {"short": "赵岚", "full": "赵岚（安全保卫科）", "role": "安全保卫科"},
]
BY_SHORT = {p["short"]: p for p in ROSTER}

WEEK_GROUPS = [
    {"id": "g1", "name": "教学运行", "color": "#246B45"},
    {"id": "g2", "name": "学生发展", "color": "#92500E"},
    {"id": "g3", "name": "后勤保障", "color": "#1C5B63"},
    {"id": "g4", "name": "安全保卫", "color": "#3E637D"},
    {"id": "g5", "name": "综合协调", "color": "#6A3B7A"},
]

WEEK_TASKS = {
    "g1": [
        "课表编排、调课申请处理与跨校区教学资源统筹",
        "期中教学检查",
        "实验实训室排课协调",
        "考试安排与监考统筹",
        "学籍异动与休复学办理",
        "教材征订与发放核对",
        "跨校区通勤课程排布",
        "毕业资格初审与材料复核",
        "选修课管理与学分认定",
        "教学督导听课安排",
        "教师教学能力竞赛组织",
        "教学成果奖申报服务",
        "教务系统数据维护",
        "教室资源调度与借用",
        "教学质量周报汇总",
    ],
    "g2": [
        "校园读书月活动",
        "学生社团招新",
        "心理健康教育讲座",
        "新生入学教育",
        "奖助学金评审",
        "学风建设月",
        "就业指导服务周",
        "创新创业项目申报",
        "学生代表大会筹备",
        "宿舍文化节",
        "志愿服务项目登记",
        "困难学生精准帮扶",
        "学生诉求回应台账",
        "辅导员培训与考核",
        "家校沟通与家长开放日",
    ],
    "g3": [
        "食堂食品安全检查",
        "冬季供暖设备巡检",
        "校园绿化补植",
        "校舍维修项目跟踪",
        "水电能耗月度核算",
        "固定资产盘点",
        "办公用品采购与发放",
        "公务用车调度",
        "物业保洁质量检查",
        "校园垃圾分类推进",
        "食堂价格与菜品核对",
        "宿舍设施维修响应",
        "防汛防涝物资检查",
        "能源节约宣传月",
        "校园快递点秩序整治",
    ],
    "g4": [
        "消防疏散演练",
        "门禁系统升级验收",
        "校园安全隐患排查",
        "电动车充电区域整治",
        "实验室危化品检查",
        "校门出入管理优化",
        "反诈宣传周",
        "大型活动安保方案",
        "视频监控设备巡检",
        "值班值守与应急联络",
        "防溺水专题教育",
        "校车与通勤车辆检查",
        "应急预案修订",
        "重点部位夜间巡查",
        "平安校园台账整理",
    ],
    "g5": [
        "周工作统筹与纪要",
        "年度重点任务督办",
        "公文流转与催办",
        "会务组织与保障",
        "对外联络与接待",
        "信息报送与公示",
        "档案整理与归档",
        "保密自查与培训",
        "规章制度清理",
        "预算执行进度跟踪",
        "重点项目采购协调",
        "校友联络与走访",
        "校园文化建设",
        "新闻宣传与舆情回应",
        "办公自动化推广",
    ],
}

NEW_SOURCES = ["年度工作要点", "学期专项安排", "上级通知", "业务工作", "例行工作", "专项工作"]
ISSUES = [
    "跨部门协调事项仍需确认",
    "部分基础材料还需补充",
    "关键数据口径尚待统一",
    "审批环节比预计有所延长",
    "现场核查安排临时调整",
    "少数节点责任人反馈偏晚",
    "外部单位反馈时间延后",
    "系统数据核对还需复核",
]
WEEK_PLANS = [
    "制定{name}推进方案，明确责任分工与时间节点",
    "围绕{name}开展首轮排查，形成工作清单",
    "落实{name}本周安排，逐项核对进度与材料",
    "汇总{name}阶段情况，形成问题清单和整改台账",
    "对照{name}整改清单补齐短板，完善过程材料",
    "开展{name}复核检查，确认重点事项闭环",
    "完成{name}阶段总结，提出下一阶段工作安排",
]
WEEK_NORMAL = [
    "已完成本周安排，{name}按计划推进。",
    "{name}本周任务已办结，过程材料同步归档。",
    "按照时间节点完成{name}本周事项，未发现遗留问题。",
]

ROAD_CATEGORIES = [
    {"id": "c1", "name": "课程建设", "short": "课程", "color": "#246B45", "ordinal": "一",
     "primary": "教务处（课程建设与教学运行科）", "secondary": "教研中心（课程与教材研究室）",
     "owners": ["周明", "林悦"]},
    {"id": "c2", "name": "队伍发展", "short": "队伍", "color": "#92500E", "ordinal": "二",
     "primary": "人事处（教师发展科）", "secondary": "教务处",
     "owners": ["陈晨", "高远"]},
    {"id": "c3", "name": "数字校园", "short": "数字", "color": "#2B5399", "ordinal": "三",
     "primary": "信息中心", "secondary": "办公室",
     "owners": ["高远", "赵岚"]},
    {"id": "c4", "name": "科研与社会服务", "short": "科研", "color": "#6A3B7A", "ordinal": "四",
     "primary": "科研处", "secondary": "教务处",
     "owners": ["林悦", "周明"]},
    {"id": "c5", "name": "校园治理", "short": "治理", "color": "#1C5B63", "ordinal": "五",
     "primary": "办公室", "secondary": "质量办",
     "owners": ["赵岚", "陈晨"]},
    {"id": "c6", "name": "后勤保障", "short": "后勤", "color": "#585877", "ordinal": "六",
     "primary": "后勤处", "secondary": "财务处",
     "owners": ["吴桐", "高远"]},
]

ROAD_TASKS = {
    "c1": [
        "建设跨学科实践课程群", "推进过程性评价改革", "开发通识教育核心课程", "建设课程思政示范课程",
        "开展首批示范课程包建设", "建设线上线下混合式课程", "推进项目式学习课程试点", "建设专业群课程资源库",
        "开展课程目标达成度评价", "推进课程教学大纲修订", "建设校企联合开发课程", "建设劳动教育实践课程",
        "建设美育浸润课程", "建设创新创业特色课程", "推进课程教学创新团队培育", "完善课程负责人管理制度",
        "建设优质教材与数字资源", "开展课堂教学质量诊断", "深化公共基础课改革", "开展课程建设年度评估",
    ],
    "c2": [
        "实施青年教师导师制", "组建学科骨干教师工作坊", "推进双师型教师培养", "开展教师教学能力提升培训",
        "实施高层次人才引育计划", "完善教师分类评价机制", "建设教师企业实践基地", "开展辅导员专业能力培训",
        "推进教研室主任能力建设", "实施管理干部履职能力提升", "建立教师发展档案", "开展师德师风专题教育",
        "支持教师参加教学竞赛", "推进跨学院教学团队建设", "完善教师荣誉表彰体系", "开展教师心理健康关爱",
        "实施新进教师岗前培训", "建设教师教学创新工作室", "推进教师国际交流合作", "开展教师队伍建设年度分析",
    ],
    "c3": [
        "升级校园综合服务平台", "建设校园数据资源目录", "上线教学运行分析看板", "推进教务系统移动端适配",
        "建设统一身份认证平台", "完善校园网络基础设施", "推进智慧教室改造", "建设实验实训智慧管理系统",
        "实施数据质量专项治理", "推进一网通办服务", "建设学生成长档案系统", "开展网络安全应急演练",
        "完善数据共享交换机制", "建设校园物联网管理平台", "推进档案数字化加工", "建设教师发展数字档案",
        "升级财务报销信息系统", "建设资产全生命周期平台", "推广办公自动化应用", "开展数字素养提升培训",
    ],
    "c4": [
        "组建跨学科科研团队", "建设校级科研创新平台", "推进纵向科研项目申报", "开展横向技术服务项目",
        "建立科研成果转化清单", "举办学术活动月", "推进产学研合作基地建设", "完善科研诚信管理制度",
        "建设科研信息管理系统", "开展青年学者学术沙龙", "推进科研仪器开放共享", "组织科技成果路演",
        "建设社会培训课程体系", "开展社区教育服务项目", "推进职业技能等级认定", "开展乡村振兴帮扶项目",
        "完善科研经费管理机制", "培育教学科研创新团队", "推进学术期刊建设", "开展科研工作年度评价",
    ],
    "c5": [
        "完善学校章程配套制度", "开展规章制度清理", "推进依法治校示范创建", "完善三重一大决策机制",
        "建设内控管理体系", "推进信息公开规范化", "完善督查督办工作机制", "开展信访矛盾化解",
        "推进校园文化建设", "加强新闻宣传与舆情管理", "深化校院两级管理改革", "完善绩效评价与考核",
        "推进校友会建设", "开展民族团结进步教育", "完善学生代表大会制度", "推进绿色学校创建",
        "开展法治宣传教育", "完善应急管理工作体系", "推进档案规范化建设", "开展年度重点工作督办评估",
    ],
    "c6": [
        "实施食堂服务质量提升", "推进学生宿舍条件改善", "完成校园供水管网改造", "建设智慧后勤管理平台",
        "开展校园安全隐患整治", "推进能源节约与双碳管理", "完善校园绿化景观", "推进老旧校舍维修改造",
        "建设标准化物业服务体系", "完善公务用车管理", "推进共享实训基地建设", "优化校园餐饮供给结构",
        "建设健康校园促进体系", "完善传染病防控机制", "推进无障碍设施改造", "建设节约型校园",
        "开展校园环境综合治理", "完善资产采购内控机制", "建设后勤服务评价体系", "开展校园设施年度检修",
    ],
}


def old_data() -> dict:
    raw = OLD.read_text(encoding="utf-8")
    match = re.search(r"window\.GW_DATA\s*=\s*(\{.*\});\s*$", raw, re.S)
    if not match:
        raise SystemExit("cannot parse the seed data.js")
    return json.loads(match.group(1))


def week_meta(start: str) -> dict:
    day = date.fromisoformat(start)
    end = day + timedelta(days=6)
    return {
        "start": start,
        "end": end.isoformat(),
        "isoWeek": day.isocalendar().week,
        "label": f"第{day.isocalendar().week}周",
        "range": f"{day.month:02d}.{day.day:02d}–{end.month:02d}.{end.day:02d}",
        "month": day.month,
    }


def generated_week_status(g: int, w: int) -> str:
    if w == 0:
        if g % 31 == 7:
            return "lag"
        return "watch" if g % 13 == 0 else "normal"
    if w == 1:
        if g % 17 == 5:
            return "lag"
        return "watch" if g % 7 == 1 else "normal"
    if w == 2:
        if g % 19 == 7:
            return "lag"
        return "watch" if g % 6 == 2 else "normal"
    if w == 3:
        return "watch" if g % 11 == 2 else "normal"
    if w == 5:
        return "watch" if g % 9 == 4 else "normal"
    return "normal"


def make_entries(name: str, g: int) -> dict:
    issue = ISSUES[g % len(ISSUES)]
    entries = {}
    for w, start in enumerate(WEEK_STARTS):
        status = generated_week_status(g, w)
        plan = WEEK_PLANS[w].format(name=name)
        if status == "normal":
            text = WEEK_NORMAL[g % len(WEEK_NORMAL)].format(name=name)
        elif status == "watch":
            text = f"{name}正在推进，{issue}，已明确跟进人和完成时限。"
        else:
            text = f"{name}本周安排未完全办结，{issue}，已列入下周重点。"
        entries[start] = {"plan": plan, "exec": text, "status": status}
    return entries, issue


def build_weekly(seed: dict) -> dict:
    old_groups = {g["id"]: g["name"] for g in seed["weekly"]["groups"]}
    old_tasks = seed["weekly"]["tasks"]
    old_by_code = {t["code"]: t for t in old_tasks}
    tasks = []
    global_idx = 0
    group_index = 0
    for group in WEEK_GROUPS:
        gid = group["id"]
        names = WEEK_TASKS[gid]
        assert len(names) == 15, (gid, len(names))
        for i, name in enumerate(names, start=1):
            code = f"{group_index + 1}-{i}"
            seed_task = None
            if gid == "g1" and i <= 3:
                seed_task = old_by_code.get(f"1-{i}")
            elif gid == "g2" and i <= 3:
                seed_task = old_by_code.get(f"2-{i}")
            elif gid == "g3" and i <= 3:
                seed_task = old_by_code.get(f"3-{i}")
            elif gid == "g4" and i <= 2:
                seed_task = old_by_code.get(f"4-{i}")
            if seed_task:
                owners = []
                for full in seed_task["owners"]:
                    short = re.sub(r"[（(].*?[)）]", "", full).strip()
                    owners.append(BY_SHORT[short]["full"])
                issue = ""
                if code == "1-1":
                    issue = "3 处跨学院合班方案需在周五前复核"
                elif code == "2-2":
                    issue = "2 个社团注册材料不全，名单仍在公示"
                elif code == "3-3":
                    issue = "余下 4 处补植点位顺延下周"
                tasks.append({
                    "id": f"wt{global_idx + 1}", "code": code, "groupId": gid, "name": name,
                    "source": seed_task["source"], "owners": owners, "priority": seed_task["priority"],
                    "issue": issue, "seed": True, "entries": seed_task["entries"],
                })
            else:
                primary = ROSTER[(global_idx + group_index * 2) % len(ROSTER)]
                co = ROSTER[(global_idx + 2 + group_index) % len(ROSTER)]
                owners = [primary["full"]]
                if co["short"] != primary["short"] and global_idx % 3 == 0:
                    owners.append(co["full"])
                entries, issue = make_entries(name, global_idx)
                tasks.append({
                    "id": f"wt{global_idx + 1}", "code": code, "groupId": gid, "name": name,
                    "source": NEW_SOURCES[(global_idx + group_index) % len(NEW_SOURCES)],
                    "owners": owners,
                    "priority": "重点" if global_idx % 5 == 2 else "常规",
                    "issue": issue if any(e["status"] != "normal" for e in entries.values()) else "",
                    "seed": False, "entries": entries,
                })
            global_idx += 1
        group_index += 1
    return {
        "meta": {
            "title": "中心办公室周工作任务统筹推进表",
            "period": "2026 年 11 月 — 12 月",
            "referenceWeek": REF_WEEK,
            "referenceDate": "2026-11-16",
            "scaleLabel": "规模演示",
            "demo": True,
            "summary": "5 个组 × 15 项任务 = 75 项，7 周记录；其中 11 项取自原始样例，其余为规模演示补齐。",
            "seedTasks": 11,
            "generatedTasks": 64,
        },
        "weeks": [week_meta(s) for s in WEEK_STARTS],
        "groups": WEEK_GROUPS,
        "owners": ROSTER,
        "tasks": tasks,
    }


def road_node_status(cat_idx: int, task_idx: int, node_idx: int, due_idx: int) -> str:
    if due_idx < 8:
        if (task_idx + cat_idx * 3 + node_idx * 2) % 7 == 0:
            return "delayed"
        return "done"
    if (task_idx + cat_idx + node_idx) % 3 == 0:
        return "doing"
    return "todo"


def stage_name(due_idx: int, node_idx: int) -> str:
    if node_idx == 2:
        return "完成阶段验收与资料归档"
    if due_idx <= 2:
        return "需求调研与方案论证"
    if due_idx <= 6:
        return "启动实施与任务分解"
    if due_idx <= 10:
        return "中期推进与问题整改"
    if due_idx <= 13:
        return "阶段检查与成果完善"
    return "验收总结与成果归档"


def build_roadmap() -> dict:
    tasks = []
    node_counter = 0
    for c_idx, cat in enumerate(ROAD_CATEGORIES):
        names = ROAD_TASKS[cat["id"]]
        assert len(names) == 20, (cat["id"], len(names))
        for i, name in enumerate(names):
            task_id = c_idx * 20 + i + 1
            base_idx = (i * 3 + c_idx * 2) % len(ROAD_MONTHS)
            due_indices = [base_idx]
            if i % 4 == 0 and base_idx <= 13:
                due_indices.append(base_idx + 2)
            nodes = []
            for n_i, due_idx in enumerate(due_indices, start=1):
                status = road_node_status(c_idx, i, n_i, due_idx)
                done = 2 if status == "done" else (1 if status in ("doing", "delayed") else 0)
                node_counter += 1
                primary_owner = BY_SHORT[cat["owners"][i % 2]]
                co_owner = BY_SHORT[cat["owners"][(i + 1) % 2]]
                owners = [primary_owner["full"]]
                # Let the second node of a task also carry the peer owner on part of the work.
                if co_owner["short"] != primary_owner["short"] and (i + n_i) % 3 == 0:
                    owners.append(co_owner["full"])
                units = [cat["primary"]]
                if len(owners) > 1:
                    units.append(cat["secondary"])
                if n_i == 1:
                    node_name = stage_name(base_idx, 1)
                    deliverable = f"{name}阶段成果材料"
                    acceptance = [
                        f"{name}实施方案经责任部门审核并完成备案",
                        "形成可核验的阶段成果，关键数据与过程记录齐全",
                    ]
                else:
                    node_name = stage_name(base_idx, 2)
                    deliverable = f"{name}阶段验收报告"
                    acceptance = [
                        "验收意见全部闭环，并形成整改说明",
                        "验收材料完成归档，后续责任与时间节点清晰",
                    ]
                nodes.append({
                    "id": f"n{task_id}-{n_i}", "index": n_i, "name": node_name,
                    "due": ROAD_MONTHS[due_idx], "deliverable": deliverable,
                    "acceptance": [{"text": acceptance[k], "done": k < done} for k in range(2)],
                    "units": units, "owners": owners, "status": status,
                    "done": done, "isGate": n_i == len(due_indices) and n_i > 1,
                    "priority": "关键" if i % 5 == 0 and n_i == 1 else "常规",
                })
            tasks.append({
                "id": f"rt{task_id}", "code": str(task_id), "categoryId": cat["id"],
                "subcategory": cat["short"], "name": name,
                "priority": "重点" if i % 5 == 0 else "常规", "nodes": nodes,
            })
    categories = [
        {k: c[k] for k in ("id", "name", "short", "color", "ordinal")}
        for c in ROAD_CATEGORIES
    ]
    return {
        "meta": {
            "title": "中心 2026—2027 年度重点工作推进路线图",
            "period": "2026 年 3 月 — 2027 年 6 月",
            "referenceMonth": REF_MONTH,
            "referenceDate": "2026-11-16",
            "scaleLabel": "规模演示",
            "demo": True,
            "summary": "6 个类别 × 20 项任务 = 120 项，约 24–25 个节点/类；其中 6 项取自原始样例，其余为规模演示补齐。",
        },
        "categories": categories,
        "owners": ROSTER,
        "tasks": tasks,
        "months": ROAD_MONTHS,
    }


def main() -> None:
    seed = old_data()
    weekly = build_weekly(seed)
    roadmap = build_roadmap()
    payload = {"weekly": weekly, "roadmap": roadmap}
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(
        "// Generated by tools/build_scale_data.py for the MDEX final workbenches.\n"
        "// Scale-demo data; the UI labels it as demo. Do not edit by hand.\n"
        "window.GW_FINAL = " + json.dumps(payload, ensure_ascii=False, indent=2) + ";\n",
        encoding="utf-8",
    )
    wt = weekly["tasks"]
    w_counts = {s: sum(1 for t in wt if t["entries"][REF_WEEK]["status"] == s) for s in ("normal", "watch", "lag")}
    rt = roadmap["tasks"]
    nodes = [n for t in rt for n in t["nodes"]]
    r_counts = {s: sum(1 for n in nodes if n["status"] == s) for s in ("done", "doing", "todo", "delayed")}
    print(f"wrote {OUT.relative_to(ROOT)} ({OUT.stat().st_size:,} bytes)")
    print(f"weekly: {len(weekly['groups'])} groups, {len(wt)} tasks, {len(weekly['weeks'])} weeks, current statuses {w_counts}")
    print(f"roadmap: {len(roadmap['categories'])} categories, {len(rt)} tasks, {len(nodes)} nodes, statuses {r_counts}")


if __name__ == "__main__":
    main()
