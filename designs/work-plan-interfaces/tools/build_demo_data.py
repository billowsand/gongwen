#!/usr/bin/env python3
"""Build the offline demo dataset for the work-plan interface explorations.

Source worksheets:
  examples/工作计划_周报表_测试样例.xlsx
  examples/工作计划_路线图_测试样例.xlsx

Weekly status is stored as the Excel cell fill, not as cell text, so it is read
from the top-left cell of each merged plan/execution block. Roadmap acceptance
ticks are genuinely empty in the sample workbook; the `DEMO_DONE` table below
only supplies realistic checkbox states for presenting the UI concepts. It is
labelled as demo-only in the interface, README and gallery.
"""
from __future__ import annotations

import json
from datetime import date, timedelta
from pathlib import Path

from openpyxl import load_workbook

ROOT = Path(__file__).resolve().parents[3]
OUT = ROOT / "designs" / "work-plan-interfaces" / "assets" / "data.js"

WEEKLY_FILE = ROOT / "examples" / "工作计划_周报表_测试样例.xlsx"
ROADMAP_FILE = ROOT / "examples" / "工作计划_路线图_测试样例.xlsx"

WEEK_STARTS = [
    "2026-11-02", "2026-11-09", "2026-11-16", "2026-11-23",
    "2026-11-30", "2026-12-07", "2026-12-14",
]
WEEK_COLUMNS = ["G", "N", "U", "AB", "AI", "AP", "AW"]
REFERENCE_WEEK = "2026-11-16"
REFERENCE_DATE = "2026-11-16"

STATUS_BY_COLOR = {"FF92D050": "normal", "FFFFC000": "watch", "FFFF3300": "lag"}
PRIORITY = {
    "1-1": "重点", "1-2": "重点", "1-3": "常规", "2-1": "常规", "2-2": "重点",
    "2-3": "常规", "3-1": "常规", "3-2": "常规", "3-3": "重点", "4-1": "常规",
    "4-2": "重点",
}

# Grounded follow-ups: each line is a concise restatement of the execution
# paragraph in that week's workbook cell. No new facts are introduced.
FOLLOW_UPS = {
    "2026-11-02": [
        {"code": "1-1", "text": "3 处跨学院合班已形成协调清单，周五前复核", "due": "本周五", "kind": "coordination"},
        {"code": "4-2", "text": "2 处门禁数据不同步，已联系厂商处理", "due": "本周", "kind": "issue"},
    ],
    "2026-11-09": [
        {"code": "1-1", "text": "跨学院合班方案本周五前复核", "due": "本周五", "kind": "coordination"},
        {"code": "1-2", "text": "听课发现 2 处问题，继续完成其余班级", "due": "下周", "kind": "issue"},
        {"code": "3-3", "text": "苗木采购因比价流程延后", "due": "待排期", "kind": "risk"},
    ],
    "2026-11-16": [
        {"code": "1-2", "text": "检查通报初稿已完成，待领导审阅", "due": "待审阅", "kind": "review"},
        {"code": "2-2", "text": "2 个社团注册材料不全，名单仍在公示", "due": "下周", "kind": "issue"},
        {"code": "3-3", "text": "补植完成 10 处，余下 4 处下周继续", "due": "下周", "kind": "coordination"},
    ],
}

HIGHLIGHTS = {
    "2026-11-16": [
        {"code": "1-1", "metric": "18 个教学班", "text": "抽查首周课表，2 处通勤偏紧已调整"},
        {"code": "2-3", "metric": "180 名学生", "text": "心理健康教育讲座完成"},
        {"code": "3-1", "metric": "全员参训", "text": "食堂食品安全知识培训完成"},
    ],
    "2026-11-09": [
        {"code": "1-1", "metric": "5 条记录", "text": "修正教室容量与排课时间冲突"},
        {"code": "2-2", "metric": "约 600 人", "text": "社团招新集中展示两天"},
    ],
    "2026-11-02": [
        {"code": "1-1", "metric": "126 个教学班", "text": "完成三校区课表初排与核对"},
        {"code": "4-2", "metric": "2 处不同步", "text": "门禁系统联调发现数据问题"},
    ],
}

# Demo-only acceptance progress for the roadmap UI. (task code, node index) -> done count.
DEMO_DONE = {
    ("1", 0): 2, ("1", 1): 1,
    ("2", 0): 2, ("2", 1): 1,
    ("3", 0): 2, ("3", 1): 1,
    ("4", 0): 0,
    ("5", 0): 2, ("5", 1): 1, ("5", 2): 0,
    ("6", 0): 0, ("6", 1): 0,
}

ROADMAP_TASK_META = {
    "1": {"category": "course", "rows": [4, 5]},
    "2": {"category": "course", "rows": [6, 7]},
    "3": {"category": "team", "rows": [9, 10]},
    "4": {"category": "team", "rows": [11]},
    "5": {"category": "digital", "rows": [13, 14, 15]},
    "6": {"category": "digital", "rows": [16, 17]},
}


def split_lines(value: str | None) -> list[str]:
    return [line.strip() for line in (value or "").splitlines() if line.strip()]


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


def build_weekly() -> dict:
    ws = load_workbook(WEEKLY_FILE, data_only=True).active
    groups: list[dict] = []
    tasks: list[dict] = []
    current_group = ""
    for row in range(4, 26, 2):
        group_name = ws[f"A{row}"].value or current_group
        current_group = group_name
        if group_name and not any(g["name"] == group_name for g in groups):
            groups.append({"id": f"g{len(groups) + 1}", "name": group_name})
        group = next(g for g in groups if g["name"] == group_name)
        code = str(ws[f"B{row}"].value).strip()
        owners = [s.strip() for s in split_lines(ws[f"F{row}"].value)]
        entries = {}
        for index, (start, col) in enumerate(zip(WEEK_STARTS, WEEK_COLUMNS)):
            plan = ws[f"{col}{row}"].value or ""
            execution = ws[f"{col}{row + 1}"].value or ""
            fill = ws[f"{col}{row}"].fill
            color = fill.fgColor.rgb if fill.fill_type == "solid" else None
            status = STATUS_BY_COLOR.get(color, "none")
            entries[start] = {
                "plan": str(plan),
                "exec": str(execution),
                "status": status,
            }
        tasks.append({
            "id": f"t{len(tasks) + 1}",
            "code": code,
            "groupId": group["id"],
            "name": str(ws[f"C{row}"].value).strip(),
            "source": str(ws[f"D{row}"].value).strip(),
            "owners": owners,
            "priority": PRIORITY[code],
            "entries": entries,
        })
    return {
        "title": "中心办公室周工作任务统筹推进表",
        "period": "2026 年 11 月 — 12 月",
        "referenceDate": REFERENCE_DATE,
        "referenceWeek": REFERENCE_WEEK,
        "weeks": [week_meta(s) for s in WEEK_STARTS],
        "groups": groups,
        "tasks": tasks,
        "followUps": FOLLOW_UPS,
        "highlights": HIGHLIGHTS,
        "notes": {
            "source": "excel-fill",
            "priority": "shown as an added metadata field in the prototypes",
            "nextPlan": "derived from the following week's plan cell",
        },
    }


def build_roadmap() -> dict:
    ws = load_workbook(ROADMAP_FILE, data_only=True).active
    categories = [
        {"id": "course", "name": "课程建设", "short": "课程", "ordinal": "一"},
        {"id": "team", "name": "队伍发展", "short": "队伍", "ordinal": "二"},
        {"id": "digital", "name": "数字校园", "short": "数字", "ordinal": "三"},
    ]
    tasks: list[dict] = []
    for code, meta in ROADMAP_TASK_META.items():
        rows = meta["rows"]
        first = rows[0]
        task = {
            "id": f"rt{code}",
            "code": code,
            "categoryId": meta["category"],
            "subcategory": str(ws[f"B{first}"].value).strip(),
            "name": str(ws[f"C{first}"].value).strip(),
            "nodes": [],
        }
        for offset, row in enumerate(rows):
            raw_due = str(ws[f"E{row}"].value).replace("\n", "")
            due = raw_due.replace("年", "-").replace("月", "").strip()
            year, month = due.split("-")
            due = f"{year}-{int(month):02d}"
            acceptance = split_lines(ws[f"G{row}"].value)
            done_count = DEMO_DONE[(code, offset)]
            items = [
                {"text": text, "done": i < done_count}
                for i, text in enumerate(acceptance)
            ]
            done = sum(1 for item in items if item["done"])
            if done == len(items):
                status = "done"
            elif done > 0:
                status = "doing"
            else:
                status = "todo"
            if due < REFERENCE_DATE[:7] and done < len(items):
                status = "delayed"
            units = split_lines(ws[f"H{row}"].value)
            owners = split_lines(ws[f"I{row}"].value)
            task["nodes"].append({
                "id": f"n{code}-{offset + 1}",
                "index": offset + 1,
                "name": str(ws[f"D{row}"].value).strip(),
                "due": due,
                "deliverable": str(ws[f"F{row}"].value).strip(),
                "acceptance": items,
                "units": units,
                "owners": owners,
                "status": status,
                "done": done,
                "isGate": offset == len(rows) - 1,
            })
        tasks.append(task)
    return {
        "title": "中心 2026—2027 年度重点工作推进路线图",
        "period": "2026 年 3 月 — 2027 年 6 月",
        "referenceDate": REFERENCE_DATE,
        "referenceMonth": REFERENCE_DATE[:7],
        "categories": categories,
        "tasks": tasks,
        "notes": {
            "source": "excel-rows",
            "acceptance": "checkbox states are demo-only; the workbook has no ticks",
            "progress": "derived from acceptance items",
            "risk": "not-done nodes due before the reference month are marked delayed",
        },
    }


def main() -> None:
    payload = {"weekly": build_weekly(), "roadmap": build_roadmap()}
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(
        "// Generated by tools/build_demo_data.py from the two sample workbooks.\n"
        "// Do not edit by hand; rerun the script after changing the mapping.\n"
        "window.GW_DATA = " + json.dumps(payload, ensure_ascii=False, indent=2) + ";\n",
        encoding="utf-8",
    )
    print(f"wrote {OUT.relative_to(ROOT)}")
    weekly, roadmap = payload["weekly"], payload["roadmap"]
    print(f"weekly: {len(weekly['groups'])} groups, {len(weekly['tasks'])} tasks, {len(weekly['weeks'])} weeks")
    print(f"roadmap: {len(roadmap['categories'])} categories, {len(roadmap['tasks'])} tasks, "
          f"{sum(len(t['nodes']) for t in roadmap['tasks'])} nodes")


if __name__ == "__main__":
    main()
