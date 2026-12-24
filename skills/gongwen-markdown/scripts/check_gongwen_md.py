#!/usr/bin/env python3
"""公文助手 Markdown 自检脚本。

只用标准库。检查的是公文助手（gongwen-assistant）解析器会出问题、或校对规则会拦下
的写法，不评判文采。用法：

    python check_gongwen_md.py 稿件.md --kind 公函
    python check_gongwen_md.py 稿件.md --kind research
    cat 稿件.md | python check_gongwen_md.py - --kind 白头件

退出码：有 ERROR 为 1，否则为 0。WARN 需要人工判断。
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from typing import NamedTuple

KINDS = {
    "official-letter": "公函",
    "phone-notice": "电话通知",
    "phone-record": "电话记录单",
    "plain-document": "普通公文",
    "meeting-agenda": "会议议程",
    "meeting-minutes": "会议纪要",
    "white-paper": "白头件",
    "red-head-approval": "红头呈批件",
    "research-report": "研究报告",
}
ALIASES = {
    "公函": "official-letter",
    "函": "official-letter",
    "letter": "official-letter",
    "电话通知": "phone-notice",
    "电话记录单": "phone-record",
    "notice": "phone-notice",
    "普通公文": "plain-document",
    "plain": "plain-document",
    "会议议程": "meeting-agenda",
    "agenda": "meeting-agenda",
    "会议纪要": "meeting-minutes",
    "纪要": "meeting-minutes",
    "minutes": "meeting-minutes",
    "白头件": "white-paper",
    "呈批件": "white-paper",
    "white": "white-paper",
    "红头呈批件": "red-head-approval",
    "red": "red-head-approval",
    "研究报告": "research-report",
    "research": "research-report",
}

# 手写编号前缀、小数保护词尾、官方标记集合与 rule_id 全集由 Rust 单一事实源生成：
# 见 src/markdown_check.rs 的 python_rules_block()（标记区间内的内容请勿手改，
# 修改 Rust 常量表后运行 GONGWEN_WRITE_MARKDOWN_RULES=1 的写回测试同步）。
# 多级点号编号（第 8 条，索引 7）单独判小数保护；索引 9「数字+空格」单独归 number-space-title。
# BEGIN GENERATED RULES
MANUAL_NUMBER_PATTERNS = (
    "^附录\\s*[A-Za-z0-9]+(?:[.\\-][A-Za-z0-9]+)*\\s*[、.．:：]?\\s*",
    "^(?i:appendix)\\s*[A-Za-z0-9]+(?:[.\\-][A-Za-z0-9]+)*\\s*[、.．:：]?\\s*",
    "^第[一二三四五六七八九十百零\\d]+(?:[章节条]|部分)\\s*[、.．]?\\s*",
    "^[（(][一二三四五六七八九十百零]+[）)]\\s*[、.．]?\\s*",
    "^[一二三四五六七八九十百零]+[、,.．]\\s*",
    "^[（(]\\d+[）)]\\s*[、.．]?\\s*",
    "^\\(\\d+\\)\\s*[、.．]?\\s*",
    "^\\d+(?:\\.\\d+)+[.．]?\\s*",
    "^\\d+[.．、]\\s+",
    "^\\d{1,3}\\s+",
)
DECIMAL_TAILS = (
    "个百分点",
    "百分点",
    "千分点",
    "个基点",
    "亿元",
    "万元",
    "元",
    "倍",
)
OFFICIAL_MARKERS = frozenset({
    "正文",
    "body",
    "附件",
    "附录",
    "attachment",
    "attachments",
    "appendix",
    "居中",
    "center",
    "居右",
    "右对齐",
    "right",
    "序号表",
    "序号表格",
    "numbered-table",
    "numbered_table",
    "numberedtable",
    "副标题",
    "附标题",
    "subtitle",
})
RESEARCH_MARKERS = frozenset({
    "正文",
    "body",
    "附件",
    "附录",
    "attachment",
    "attachments",
    "appendix",
    "居中",
    "center",
    "居右",
    "右对齐",
    "right",
    "序号表",
    "序号表格",
    "numbered-table",
    "numbered_table",
    "numberedtable",
    "副标题",
    "附标题",
    "subtitle",
    "摘要",
    "abstract",
    "目录",
    "toc",
    "版本变更记录",
    "changelog",
    "version",
    "参考文献",
    "references",
    "bibliography",
    "部分",
    "part",
    "不编号",
    "unnumbered",
    "nonumber",
    "no-number",
    "no_number",
})
RULE_IDS = frozenset({
    "MD-AGENDA-EXTRA",
    "MD-AGENDA-HEADING",
    "MD-AGENDA-ITEM-PUNCT",
    "MD-AGENDA-LAST-PUNCT",
    "MD-AGENDA-LIST-TABLE",
    "MD-AGENDA-ORDER",
    "MD-AGENDA-ROW-MISSING",
    "MD-ANCHOR-DUP",
    "MD-ATTACHMENT-SUMMARY",
    "MD-ATTACHMENT-TITLE",
    "MD-ATTACHMENT-TITLE-NUMBER",
    "MD-BLOCKQUOTE",
    "MD-CODE-FENCE",
    "MD-CODE-FENCE-START",
    "MD-DATE-LINE",
    "MD-ELEMENT-LINE",
    "MD-EMPTY",
    "MD-FENCE-UNCLOSED",
    "MD-FOOTNOTE",
    "MD-FOOTNOTE-SYNTAX",
    "MD-FORMULA",
    "MD-H1-DUPLICATE",
    "MD-HALF-QUOTE",
    "MD-HEADING-LEVEL",
    "MD-HEADING-PERIOD",
    "MD-HEADING-SKIP",
    "MD-HR-LINE",
    "MD-HTML-TAG",
    "MD-IMAGE-LINE",
    "MD-LEADING-SPACE",
    "MD-LINK",
    "MD-LIST-APPROVAL",
    "MD-LIST-MINUTES",
    "MD-MANUAL-NUMBER",
    "MD-MANUAL-NUMBER-DIGIT",
    "MD-MINUTES-LINE",
    "MD-MINUTES-TITLE",
    "MD-REF-MISSING",
    "MD-RELATIVE-DATE",
    "MD-REQUEST-CLOSING",
    "MD-SUBTITLE",
    "MD-TABLE-COLUMNS",
    "MD-TABLE-HEADER-WIDTH",
    "MD-TABLE-NO-SEPARATOR",
    "MD-TABLE-SEPARATOR",
    "MD-TIME-24H",
    "MD-TITLE-FIRST-LINE",
    "MD-UNKNOWN-MARKER",
    "MD-YAML-FRONTMATTER",
})
# END GENERATED RULES
DOTTED_MANUAL_NUMBER = re.compile(MANUAL_NUMBER_PATTERNS[7])
PLAIN_SPACE_NUMBER = re.compile(MANUAL_NUMBER_PATTERNS[9])
MANUAL_NUMBER = re.compile(
    "(?:" + "|".join(pattern[1:] for i, pattern in enumerate(MANUAL_NUMBER_PATTERNS) if i not in (7, 9)) + ")"
)
COMMENT = re.compile(r"^<!--\s*(.+?)\s*-->$")
BRACKETED = re.compile(r"^[\[【]\s*([^\]】]+?)\s*[\]】]$")
# 会议纪要的名单、编号与「……印发」行由程序排。
MINUTES_LINE = re.compile(r"^(?:出席|列席|请假|分送)[：:]|^.*\d{4}年.*印发$|^〔\d{4}〕\s*\d*\s*号$")
ELEMENT_LINE = re.compile(
    r"^(?:主送(?:单位)?[：:]|抄送(?:单位)?[：:]|承办(?:单位)?[：:]|联系人[：:]|联系电话[：:]"
    r"|发文字号[：:]|密级[：:]|保密期限[：:]|印发|签发人[：:])"
)
DATE_ONLY = re.compile(r"^[0-9〇一二三四五六七八九十]{2,4}年[0-9〇一二三四五六七八九十]{1,2}月[0-9〇一二三四五六七八九十]{1,3}日$")
LIST_ITEM = re.compile(r"^(?:\d{1,9}\.\s|[-*]\s)")
RELATIVE_DATE = re.compile(r"今天|明天|后天|大后天|昨天|本周[一二三四五六日天]|下周[一二三四五六日天]?")


class Finding(NamedTuple):
    level: str
    line: int
    rule_id: str
    message: str


class Report:
    """收集检查结果；每条都带稳定 rule_id，消息正文保持既有字面不变。"""

    def __init__(self) -> None:
        self.items: list[Finding] = []

    def error(self, line: int, rule_id: str, message: str) -> None:
        assert rule_id in RULE_IDS, f"未登记的 rule_id：{rule_id}"
        self.items.append(Finding("ERROR", line, rule_id, message))

    def warn(self, line: int, rule_id: str, message: str) -> None:
        assert rule_id in RULE_IDS, f"未登记的 rule_id：{rule_id}"
        self.items.append(Finding("WARN", line, rule_id, message))

    def sorted_items(self) -> list[Finding]:
        return sorted(self.items, key=lambda item: item.line)

    def as_dicts(self) -> list[dict]:
        return [
            {"rule_id": item.rule_id, "level": item.level, "line": item.line, "message": item.message}
            for item in self.sorted_items()
        ]

    def print(self) -> int:
        for item in self.sorted_items():
            where = f"第{item.line}行" if item.line else "全文"
            print(f"{item.level}\t{where}\t{item.message}")
        return self._finish()

    def print_json(self) -> int:
        print(json.dumps(self.as_dicts(), ensure_ascii=False, indent=2))
        return self._finish()

    def _finish(self) -> int:
        errors = sum(1 for item in self.items if item.level == "ERROR")
        warns = len(self.items) - errors
        print(f"\n共 {errors} 个错误、{warns} 个提醒。", file=sys.stderr)
        return 1 if errors else 0

def manual_number_kind(text: str) -> str | None:
    """返回手写编号类别："number" / "digit_space"，非手写编号返回 None。

    与 Rust `markdown_syntax::manual_number` 判定等价；只检测剥除前缀，不修改字符串。
    """
    match = DOTTED_MANUAL_NUMBER.match(text)
    if match:
        rest = text[match.end() :].lstrip()
        if (not rest or rest[0] not in "0123456789%％‰") and not rest.startswith(DECIMAL_TAILS):
            return "number"
    if PLAIN_SPACE_NUMBER.match(text):
        return "digit_space"
    if MANUAL_NUMBER.match(text):
        return "number"
    return None


def has_manual_number(text: str) -> bool:
    return manual_number_kind(text) is not None


def marker_name(line: str) -> str | None:
    match = COMMENT.match(line.strip())
    if not match:
        return None
    name = match.group(1).strip()
    bracketed = BRACKETED.match(name)
    if bracketed:
        name = bracketed.group(1)
    return name.strip().lower() or None


def table_cells(line: str) -> int:
    value = line.strip()
    if value.startswith("|"):
        value = value[1:]
    if value.endswith("|"):
        value = value[:-1]
    return len(value.split("|"))


def is_table_row(line: str) -> bool:
    """与程序 export::parse::is_table_row 同一判据：含 `|` 且至少两格。

    表格不要求首尾竖线，所以 `甲 | 乙` 也算一行。
    """
    return "|" in line and table_cells(line) >= 2


class FenceTracker:
    """与 Rust `markdown_syntax::FenceTracker` 同一口径的围栏状态机。

    - 开围栏：去行首空白后连续 >=3 个反引号或波浪号；反引号开围栏的信息串里不能再含反引号；
    - 闭围栏：与开围栏同字符、个数不少于开围栏个数，且标记之后只剩空白；
    - `feed` 返回 True 表示本行属于围栏块或是开/闭围栏标记行，调用方跳过内容判据。
    """

    def __init__(self) -> None:
        self.open: tuple[str, int] | None = None

    @property
    def in_fence(self) -> bool:
        return self.open is not None

    def feed(self, line: str) -> bool:
        trimmed = line.lstrip()
        current = self.open
        if current is not None:
            open_ch, open_len = current
            count = len(trimmed) - len(trimmed.lstrip(open_ch))
            if count >= open_len and not trimmed[count:].strip():
                self.open = None
            return True
        if not trimmed or trimmed[0] not in ("`", "~"):
            return False
        ch = trimmed[0]
        count = len(trimmed) - len(trimmed.lstrip(ch))
        if count < 3:
            return False
        if ch == "`" and "`" in trimmed[count:]:
            return False
        self.open = (ch, count)
        return True


def is_mermaid_open(line: str) -> bool:
    """与 Rust `markdown_syntax::is_mermaid_open` 同一口径（去空白后 ```` ``` ```` + mermaid）。"""
    trimmed = line.strip()
    if not trimmed.startswith("```"):
        return False
    return trimmed[3:].strip().lower() == "mermaid"


def is_table_separator(line: str) -> bool:
    """与程序 export::parse::is_table_separator 同一判据：每格至少三个短横。"""
    cells = [cell.strip() for cell in line.split("|")]
    if line.strip().startswith("|"):
        cells = cells[1:]
    if line.strip().endswith("|"):
        cells = cells[:-1]
    if len(cells) < 2:
        return False
    return all(
        len(cell.strip().strip(":")) >= 3 and set(cell.strip().strip(":")) <= {"-"}
        for cell in cells
    )


def check(text: str, kind: str) -> Report:
    report = Report()
    research = kind == "research-report"
    lines = text.replace("\r\n", "\n").split("\n")
    stripped = [line.strip() for line in lines]
    nonblank = [(index + 1, line) for index, line in enumerate(stripped) if line]
    if not nonblank:
        report.error(0, "MD-EMPTY", "内容为空")
        return report

    first_no, first = nonblank[0]
    if first.startswith("```"):
        report.error(first_no, "MD-CODE-FENCE-START", "文件以代码围栏开头：交付的 .md 内容里不能带 ``` 包裹")
    if first == "---":
        report.error(first_no, "MD-YAML-FRONTMATTER", "疑似 YAML frontmatter：要素在程序表单里填，不写元数据")
    # 会议纪要的纪要标志（红头）在表单里，正文标题可选：只有专题纪要才单列 `# 标题`。
    minutes = kind == "meeting-minutes"
    if not first.startswith("# ") and not minutes:
        report.error(first_no, "MD-TITLE-FIRST-LINE", "第一行应是唯一的 `# 正式标题`")
    if minutes and first.startswith("# ") and not first.rstrip("。").endswith("纪要"):
        report.warn(first_no, "MD-MINUTES-TITLE", "会议纪要的标题以“纪要”结尾；一般会议纪要不写标题，纪要名称在表单里")

    allowed = RESEARCH_MARKERS if research else OFFICIAL_MARKERS
    in_attachment = False
    expecting_title = True
    titles_in_body = 0
    attachment_count = 0
    last_level = 1
    has_attachment_summary = None
    fence = FenceTracker()
    open_fence_line = 0
    in_part = False
    after_main_title = False
    subtitle_used = False
    subtitle_text_line_no = 0
    anchors: set[str] = set()
    refs: list[tuple[int, str]] = []

    for number, (raw, line) in enumerate(zip(lines, stripped), start=1):
        was_in_fence = fence.in_fence
        if fence.feed(line):
            if not was_in_fence:
                open_fence_line = number
                if not is_mermaid_open(line):
                    report.error(number, "MD-CODE-FENCE", "只用 ```mermaid 围栏画图表，其他代码块不要写")
            continue
        if not line:
            continue

        name = marker_name(line)
        if name is not None:
            if name in {"副标题", "附标题", "subtitle"}:
                nxt = lines[number].strip() if number < len(lines) else ""
                nxt_structural = (
                    not nxt
                    or nxt.startswith("#")
                    or nxt.startswith("<!--")
                    or nxt.startswith(">")
                    or nxt.startswith("|")
                    or nxt.startswith("```")
                    or LIST_ITEM.match(nxt) is not None
                )
                in_zone = after_main_title and not in_attachment and not subtitle_used
                if not in_zone:
                    report.warn(
                        number,
                        "MD-SUBTITLE",
                        "副标题标记只在普通公文 / 公文格式研究报告的主标题下生效（附件标题、正文段落后或多个副标题不生效），未生效时按普通正文处理",
                    )
                elif nxt_structural:
                    report.warn(
                        number,
                        "MD-SUBTITLE",
                        "副标题文字要紧贴在标记下一行写（中间不空行、不能是标题/列表/表格/注释），当前标记未生效",
                    )
                else:
                    subtitle_used = True
                    subtitle_text_line_no = number + 1
                continue
            if name not in allowed:
                report.warn(number, "MD-UNKNOWN-MARKER", f"不认识的标记 <!-- [{name}] -->，会被忽略")
            if name in {"附件", "attachment", "attachments", "附录", "appendix"}:
                in_attachment = True
                after_main_title = False
                expecting_title = True
                attachment_count += 1
                last_level = 1
            if name in {"正文", "body"}:
                in_attachment = False
                expecting_title = True
                last_level = 1
            if name in {"部分", "part"}:
                in_part = True
            if name in {
                "附件", "附录", "attachment", "attachments", "appendix",
                "参考文献", "references", "bibliography",
                "版本变更记录", "changelog", "version",
            }:
                in_part = False
            continue
        if line.startswith("<!--"):
            continue
        if number == subtitle_text_line_no:
            continue
        # 走到这里的非空行都是正文内容块（段落、列表、表格、图片等），主标题后的副标题区间到此关闭。
        after_main_title = False

        heading = re.match(r"^(#{1,})\s+(.*)$", line)
        if heading:
            level = len(heading.group(1))
            content = heading.group(2)
            if research:
                content = re.sub(r"\s*\{#[A-Za-z][\w:.-]*\}\s*$", "", content)
            if level == 1:
                if not in_attachment and not (research and in_part):
                    titles_in_body += 1
                    if titles_in_body > 1:
                        report.error(number, "MD-H1-DUPLICATE", "正文区出现第二个 `#` 标题：`#` 只给文档标题和附件标题用（研究报告“部分”区除外）")
                elif not expecting_title and not research:
                    report.error(number, "MD-ATTACHMENT-TITLE", "一份附件里只能有一个 `#` 附件标题，下一份附件前要再写 <!-- [附件] -->")
                expecting_title = False
                after_main_title = (not in_attachment and titles_in_body == 1)
                if re.match(r"^附件\s*\d*\s*[：:、]?", content) and not research:
                    report.warn(number, "MD-ATTACHMENT-TITLE-NUMBER", "附件标题不要写“附件1”，程序自动编号；`#` 后直接写附件正式标题")
            else:
                if level > 5:
                    report.error(number, "MD-HEADING-LEVEL", f"{level} 级标题不编号，最多用到 #####")
                if has_manual_number(content):
                    report.error(number, ("MD-MANUAL-NUMBER-DIGIT" if manual_number_kind(content) == "digit_space" else "MD-MANUAL-NUMBER"), f"标题手写了编号「{content[:8]}…」，程序会剥掉重编，请删去")
                if level > last_level + 1 and last_level >= 1 and level > 2:
                    report.warn(number, "MD-HEADING-SKIP", f"标题跳级：上一个标题是 {last_level} 级 `#`，这里直接用了 {level} 级")
                if content.endswith("。") and not research:
                    report.warn(number, "MD-HEADING-PERIOD", "标题末尾一般不加句号")
            last_level = level
            continue

        if line in {"---", "***", "___"} or re.fullmatch(r"-{3,}|\*{3,}|_{3,}", line):
            report.error(number, "MD-HR-LINE", "不要写分隔线，版记横线由程序画")
        if re.match(r">(\s|>|$)", line) and not research:
            report.warn(number, "MD-BLOCKQUOTE", "公文没有引文、文框版式，引用块 `>` 按普通段落排；行首要写字面 `>` 时写 `\\>`")
        if re.search(r"(?<!!)\[[^\]]+\]\((?:https?:|www\.)", line):
            report.warn(number, "MD-LINK", "公文不放超链接，`[文字](网址)` 会原样印出")
        if re.search(r"<(?!!--)[a-zA-Z/][^>]*>", line):
            report.warn(number, "MD-HTML-TAG", "不要写 HTML 标签")
        if "![" in line and not re.fullmatch(r"!\[[^\]]*\]\(\S+\)(?:\s*\{#[A-Za-z][\w:.-]*\})?", line):
            report.error(number, "MD-IMAGE-LINE", "图片必须独占一行：`![图注](images/x.png)`")
        if raw.startswith((" ", "\t", "　")) and not LIST_ITEM.match(line):
            report.warn(number, "MD-LEADING-SPACE", "行首有空格或全角空格：程序自动首行缩进，不要手打")

        if not in_attachment and ELEMENT_LINE.match(line):
            report.error(number, "MD-ELEMENT-LINE", "疑似版头 / 版记要素，这些在程序表单里填，不写进正文")
        if re.match(r"^附件[：:]\s*(?:1|一)", line):
            has_attachment_summary = number

        if kind in {"white-paper", "red-head-approval"} and not in_attachment and LIST_ITEM.match(line):
            report.error(number, "MD-LIST-APPROVAL", "呈批件不得使用列表，段内枚举写成“一是……；二是……。”")
        if minutes and not in_attachment:
            if LIST_ITEM.match(line):
                report.error(number, "MD-LIST-MINUTES", "会议纪要不用列表，段内枚举写成“一是……。二是……。”")
            if MINUTES_LINE.match(line):
                report.error(number, "MD-MINUTES-LINE", "出席、列席、请假名单与分送、印发版记由程序按表单排，不写进正文")
        if not research and re.search(r"\$[^$\s][^$]*\$", line):
            report.warn(number, "MD-FORMULA", "公文文种不支持公式，`$` 按普通字符印出")
        if re.search(r'"[^"]*[一-鿿][^"]*"', line):
            report.warn(number, "MD-HALF-QUOTE", "中文里用了半角引号，改用全角“”")
        date_line = re.sub(r"[“‘「『][^”’」』]*[”’」』]", "", line)
        if kind not in {"research-report", "phone-record"} and not in_attachment and not line.startswith(">") and RELATIVE_DATE.search(date_line):
            report.warn(number, "MD-RELATIVE-DATE", "有相对日期（今天、下周等），请核对材料基准日期后明确日程或期限，不直接按导出当天换算")
        if re.search(r"(?:上午|下午|晚上)\s*(?:1[3-9]|2[0-3])(?:(?::|：)\d{2}|时)", line):
            report.warn(number, "MD-TIME-24H", "24 小时制时间前不加“上午/下午”")


        if line.startswith("|"):
            continue
        if research:
            for match in re.finditer(r"\{#([A-Za-z][\w:.-]*)\}", line):
                anchors.add(match.group(1))
            for match in re.finditer(r"\{@([A-Za-z][\w:.-]*)\}", line):
                refs.append((number, match.group(1)))
            if re.search(r"\[\^[^\]]+\](?![:：][(（])", line):
                report.warn(number, "MD-FOOTNOTE-SYNTAX", "脚注要写成 `[^id]:(内容)`，只写 `[^id]` 会原样印出")
        elif re.search(r"\[\^[^\]]+\]", line):
            report.warn(number, "MD-FOOTNOTE", "公文文种不支持脚注，`[^id]` 会原样印出")

    if fence.in_fence:
        report.error(open_fence_line, "MD-FENCE-UNCLOSED", "代码围栏未闭合：请补上结束围栏标记，否则后续正文会被吞进代码块")

    # 研究报告里标题、表题行上的锚点也要收进来（上面跳过了标题行）。
    if research:
        first_defined: dict[str, int] = {}
        for index, line in enumerate(stripped, start=1):
            match = re.search(r"\{#([A-Za-z][\w:.-]*)\}\s*$", line)
            if match:
                anchor = match.group(1)
                if anchor in first_defined:
                    report.error(index, "MD-ANCHOR-DUP", f"锚点 {{#{anchor}}} 与第 {first_defined[anchor]} 行重复，导出 PDF 会中止；改成不同的 id（可加 -2）")
                else:
                    first_defined[anchor] = index
            for match in re.finditer(r"\{#([A-Za-z][\w:.-]*)\}", line):
                anchors.add(match.group(1))
        for number, ref in refs:
            if ref not in anchors:
                report.error(number, "MD-REF-MISSING", f"交叉引用 {{@{ref}}} 找不到对应的锚点 {{#{ref}}}")

    check_tables(stripped, report)

    if attachment_count and has_attachment_summary and not research:
        report.error(has_attachment_summary, "MD-ATTACHMENT-SUMMARY", "已有附件区段，程序会按附件标题自动生成附件说明，不要手写")
    # 呈批件是版式，只在主标题明确为请示时核对结语；不设标点或用词配额。
    section = "正文"
    main_title = None
    own_lines = []
    for line in stripped:
        marker = re.match(r"^<!--\s*[\[【]?(正文|附件|附录|body|attachment|appendix)[\]】]?\s*-->$", line, re.I)
        if marker:
            section = "正文" if marker.group(1).lower() in {"正文", "body"} else "附件"
            continue
        if section != "正文" or line.startswith(">"):
            continue
        if main_title is None and line.startswith("# "):
            main_title = line[2:].strip()
        elif not line.startswith("#"):
            own_lines.append(re.sub(r"[“‘「『][^”’」』]*[”’」』]", "", line))
    closing = r"(?:妥否|当否|可否|是否妥当)[，,]?\s*请(?:批示|指示|示下|审批)|请予(?:批复|批准)|特此请示"
    if kind in {"white-paper", "red-head-approval"} and main_title and main_title.endswith("请示"):
        if not any(re.search(rf"(?:^|[。！？])\s*(?:以上意见|以上请示|以上事项)?(?:{closing})[。！.!]?\s*$", line) for line in own_lines):
            report.warn(0, "MD-REQUEST-CLOSING", "请示缺少请求性结语，请核对是否需要“妥否，请批示”等结语；报告不加")
    if kind == "meeting-agenda":
        check_agenda(nonblank, report)

    tail = nonblank[-3:]
    if not research:
        for date_no, date_line in tail:
            if DATE_ONLY.match(date_line):
                report.error(date_no, "MD-DATE-LINE", "文末不要手写成文日期，由程序按要素生成")
    return report


def looks_like_separator(line: str) -> bool:
    """像分隔行但不是合格分隔行的行：只有 `|`、`-`、`:` 和空白。"""
    value = line.strip()
    if "-" not in value or "|" not in value:
        return False
    return re.fullmatch(r"[|\-:\s]+", value) is not None


def check_tables(lines: list[str], report: Report) -> None:
    """按解析器的判据查表格：连续几行含 `|` 且紧接分隔行才成表，不要求首尾竖线。
    分隔行之前的各行都是表头（多行表头）。

    围栏里的内容不算（Mermaid 里就有 `|`），所以进出 ``` 都要跳过。
    """
    index = 0
    fence = FenceTracker()
    while index < len(lines):
        line = lines[index]
        if fence.feed(line):
            index += 1
            continue
        if not is_table_row(line):
            index += 1
            continue
        separator = index + 1
        while (
            separator < len(lines)
            and is_table_row(lines[separator])
            and not is_table_separator(lines[separator])
        ):
            separator += 1
        if separator < len(lines) and is_table_separator(lines[separator]):
            width = table_cells(lines[separator])
            for header in range(index, separator):
                if table_cells(lines[header]) != width:
                    report.error(header + 1, "MD-TABLE-HEADER-WIDTH", "表头列数与分隔行不一致")
            index = separator + 1
            while index < len(lines) and is_table_row(lines[index]):
                cells = table_cells(lines[index])
                if cells > width:
                    report.error(index + 1, "MD-TABLE-COLUMNS", f"这一行有 {cells} 格，多于表头的 {width} 列")
                index += 1
            continue
        # 含 `|` 却没有合格分隔行：解析器要求分隔行紧跟表头各行，否则整组按正文印出。
        start = index
        while index < len(lines) and is_table_row(lines[index]):
            index += 1
        rows = index - start
        following = lines[index] if index < len(lines) else ""
        if rows >= 2 or looks_like_separator(following):
            report.error(start + 1, "MD-TABLE-SEPARATOR", "这一组含 `|` 的行不构成合格表格：表头各行之后必须紧跟 "
                "`| --- | --- |`（每格至少 3 个短横、格数与表头一致），否则整张表按正文印出")
        else:
            report.warn(start + 1, "MD-TABLE-NO-SEPARATOR", "这一行含 `|` 却没有分隔行，不构成表格，会按正文印出；"
                "正文里要写字面的 `|` 请避开")


def check_agenda(nonblank: list[tuple[int, str]], report: Report) -> None:
    # 附件区段另页排版，有自己的 # 附件标题与表格/列表，不计入三节议程骨架检查。
    main_nonblank: list[tuple[int, str]] = []
    for item in nonblank:
        if re.match(r"^<!--\s*[\[【]?(?:附件|附录|attachment|attachments|appendix)[\]】]?\s*-->$", item[1], re.I):
            break
        main_nonblank.append(item)
    body = [line for _, line in main_nonblank]
    expected = ["一、时间地点：", "二、参加人员：", "三、研讨内容："]
    positions = []
    for label in expected:
        found = next((i for i, line in enumerate(body) if line.startswith(label)), None)
        if found is None:
            report.error(0, "MD-AGENDA-ROW-MISSING", f"会议议程缺少固定行“{label}”")
        positions.append(found)
    if all(p is not None for p in positions) and positions != sorted(positions):
        report.error(0, "MD-AGENDA-ORDER", "“一、时间地点”“二、参加人员”“三、研讨内容”顺序不能变")
    for number, line in main_nonblank[1:]:
        if line.startswith("#"):
            report.error(number, "MD-AGENDA-HEADING", "会议议程除第一行标题外不用 `#` 标题")
        if line.startswith(("- ", "* ", "|")):
            report.error(number, "MD-AGENDA-LIST-TABLE", "会议议程不用项目符号或表格，议程用 1. 2. 3. 编号")
    if positions[2] is not None:
        items = body[positions[2] + 1 :]
        extra = [line for line in items if not re.match(r"^\d+\.\s", line)]
        if extra:
            report.error(0, "MD-AGENDA-EXTRA", "“三、研讨内容：”之后只能是 1. 2. 3. 议程项，不加其他段落")
        for i, line in enumerate(items):
            if not re.match(r"^\d+\.\s", line):
                continue
            last = i == len(items) - 1
            line = line.rstrip("】")
            if last and not line.endswith("。"):
                report.warn(0, "MD-AGENDA-LAST-PUNCT", "最后一项议程以句号结尾")
            if not last and not line.endswith("；"):
                report.warn(0, "MD-AGENDA-ITEM-PUNCT", f"非末项议程以分号结尾：{line[:12]}…")


def selftest() -> int:
    """自查判据本身：故意写坏的稿子要报出来，写对的不能被冤枉。

    改过本脚本（尤其是手写编号前缀、表格判据）就跑一次
    `python check_gongwen_md.py --selftest`。用例与程序行为一一对应，
    改判据时先在这里体现预期。
    """
    # (文种, 稿子, 期望命中的 ERROR 关键词；None 表示不许有 ERROR)
    cases: list[tuple[str, str, str | None]] = [
        (
            "official-letter",
            "# 关于××××的函\n\n<!-- [正文] -->\n\n## 第三部分部署\n\n内容。\n",
            "手写了编号",
        ),
        (
            "official-letter",
            "# 关于××××的函\n\n<!-- [正文] -->\n\n## 第三分部署\n\n内容。\n",
            None,
        ),
        (
            "official-letter",
            "# 关于××××的函\n\n<!-- [正文] -->\n\n## 一、总体要求\n\n内容。\n",
            "手写了编号",
        ),
        (
            "official-letter",
            "# 关于××××的函\n\n<!-- [正文] -->\n\n## 2027 年度系统运维经费保障意见\n\n内容。\n",
            None,
        ),
        (
            "official-letter",
            "# 关于××××的函\n\n<!-- [正文] -->\n\n## 1 事项\n\n内容。\n",
            "手写了编号",
        ),
        (
            "official-letter",
            "# 关于××××的函\n\n<!-- [正文] -->\n\n甲 | 乙\n--- | ---\n1 | 2 | 3\n",
            "多于表头",
        ),
        (
            "official-letter",
            "# 关于××××的函\n\n<!-- [正文] -->\n\n| 甲 | 乙 |\n| --- | --- |\n| 1 | 2 |\n",
            None,
        ),
        (
            # 多行表头：分隔行之前的各行都是表头，不算「没有分隔行」。
            "official-letter",
            "# 关于××××的函\n\n<!-- [正文] -->\n\n| 单位 | 经费 ||\n| ^^ | 计划 | 完成 |\n| --- | --- | --- |\n| 甲 | 1 | 2 |\n",
            None,
        ),
        (
            "official-letter",
            "# 关于××××的函\n\n<!-- [正文] -->\n\n| 单位 | 经费 |\n| ^^ | 计划 | 完成 |\n| --- | --- | --- |\n| 甲 | 1 | 2 |\n",
            "表头列数与分隔行不一致",
        ),
        (
            "official-letter",
            "# 关于××××的函\n\n<!-- [正文] -->\n\n| 甲 | 乙 |\n| ---: |\n| 1 | 2 |\n",
            "不构成合格表格",
        ),
        (
            "official-letter",
            "# 关于××××的函\n\n<!-- [正文] -->\n\n这一段提到 A | B 的写法。\n",
            None,
        ),
        (
            # 行首 *重点* 是楷体强调，不是 * 开头的列表项。
            "official-letter",
            "# 关于××××的函\n\n<!-- [正文] -->\n\n*重点*内容与**加粗**、_要点_混排。\n",
            None,
        ),
        (
            "white-paper",
            "# 关于××××的请示\n\n*重点*内容。\n",
            None,
        ),
        (
            "official-letter",
            "# 关于××××的函\n\n<!-- [正文] -->\n\n```mermaid\nflowchart LR\n  A[收文] -->|是| B[会签]\n```\n\n图：办理流程\n",
            None,
        ),
        (
            "white-paper",
            "# 关于××××的请示\n\n正文。\n\n- 第一项\n",
            "不得使用列表",
        ),
        (
            "white-paper",
            "# 关于××××的请示\n\n正文。\n\n<!-- [附件] -->\n\n# 附件表\n\n内容。\n",
            None,
        ),
        (
            "phone-record",
            "# 电话记录单\n\n<!-- [正文] -->\n\n来电内容。\n\n<!-- [附件] -->\n\n# 附件表\n\n内容。\n",
            None,
        ),
        (
            "meeting-agenda",
            "# 【会议标题】\n\n一、时间地点：【2026年8月20日（星期四）14:30，三楼会议室。】\n\n二、参加人员：【各处室负责人。】\n\n三、研讨内容：\n\n1. 【汇报进展；】\n\n2. 【研究事项。】\n\n<!-- [附件] -->\n\n# 议程材料\n\n内容。\n",
            None,
        ),
        (
            "meeting-agenda",
            "# 会议\n\n一、时间地点：2026年10月20日（星期二）14:30，三楼会议室。\n",
            "会议议程缺少固定行",
        ),
        (
            "meeting-minutes",
            "<!-- [正文] -->\n\n会议认为，工作有成效。一是摸清底数。二是落实经费。\n",
            None,
        ),
        (
            "meeting-minutes",
            "<!-- [正文] -->\n\n会议要求，抓好落实。\n\n出席：王局长、李副局长\n",
            "名单与分送、印发版记",
        ),
        (
            "meeting-minutes",
            "<!-- [正文] -->\n\n会议要求：\n\n1. 压实责任；\n2. 强化督导。\n",
            "会议纪要不用列表",
        ),
        (
            "research-report",
            "# 报告题名\n\n<!-- [正文] -->\n\n## 章标题\n\n如 {@sec:none} 所述。\n",
            "找不到对应的锚点",
        ),
        (
            "research-report",
            "# 报告题名\n\n<!-- [正文] -->\n\n## 章标题 {#sec:one}\n\n如 {@sec:one} 所述。\n",
            None,
        ),
        (
            "meeting-minutes",
            "# 会议纪要\n\n<!-- [附件] -->\n\n# 任务清单\n\n- 附件清单\n\n<!-- [正文] -->\n\n会议认为，基础扎实。\n\n- 正文列表\n",
            "会议纪要不用列表",
        ),
        (
            "official-letter",
            "# 关于××××的函\n\n## 3.2个百分点\n\n内容。\n",
            None,
        ),
        (
            "official-letter",
            "# 关于××××的函\n\n## 3.2 增长情况\n\n内容。\n",
            "手写了编号",
        ),
        (
            "research-report",
            "# 报告题名\n\n<!-- [正文] -->\n\n## 章标题\n\n正文*楷体强调*与_下划线强调_。\n",
            None,
        ),
    ]
    failed = 0
    for number, (kind, text, expected) in enumerate(cases, start=1):
        items = check(text, kind).items
        errors = [item.message for item in items if item.level == "ERROR"]
        assert all(item.rule_id in RULE_IDS for item in items), f"用例 {number} 出现未登记 rule_id"
        if expected is None:
            if errors:
                failed += 1
                print(f"用例 {number}（{kind}）：不该报错，却报了 {errors}")
        elif not any(expected in message for message in errors):
            failed += 1
            print(f"用例 {number}（{kind}）：应报「{expected}」，实际报 {errors}")
    total = len(cases)
    # 时间混用属于 WARN，不进上面的 ERROR 断言，单独核对。
    warn_cases = [
        (
            "# 关于××××的函\n\n上午 8:30 开会。\n",
            False,
        ),
        (
            "# 关于××××的函\n\n下午 15:30 开会。\n",
            True,
        ),
    ]
    for text, should_warn in warn_cases:
        total += 1
        warns = [
            item.message
            for item in check(text, "official-letter").items
            if item.level == "WARN" and "时间" in item.message
        ]
        if bool(warns) != should_warn:
            failed += 1
            print(f"时间混用自查失败：{text!r} 期望警告={should_warn}，实际 {warns}")
    # 精确核对 rule_id 归类（--json 与 gongwen-skill-eval.py 依赖这些稳定 ID）。
    rule_id_cases = [
        ("official-letter", "# 函\n\n## 1 事项\n", "ERROR", "MD-MANUAL-NUMBER-DIGIT"),
        ("official-letter", "# 函\n\n## 一、事项\n", "ERROR", "MD-MANUAL-NUMBER"),
        ("official-letter", "# 函\n\n## 3.2个百分点\n", None, None),
        ("meeting-minutes", "<!-- [正文] -->\n\n会议要求：\n\n- 压实责任\n", "ERROR", "MD-LIST-MINUTES"),
        ("meeting-minutes", "<!-- [正文] -->\n\n会议要求：\n\n-\t压实责任\n", "ERROR", "MD-LIST-MINUTES"),
        ("white-paper", "# 请示\n\n1. 第一项\n", "ERROR", "MD-LIST-APPROVAL"),
        ("official-letter", "# 函\n\n甲 | 乙\n--- | ---\n1 | 2 | 3\n", "ERROR", "MD-TABLE-COLUMNS"),
        ("meeting-agenda", "# 会\n\n一、时间地点：×\n", "ERROR", "MD-AGENDA-ROW-MISSING"),
        ("official-letter", "# 函\n\n```mermaid\nflowchart LR\n```\n", None, None),
    ]
    for kind, text, level_want, rid_want in rule_id_cases:
        total += 1
        got = [(item.level, item.rule_id) for item in check(text, kind).items]
        hit = (level_want, rid_want) in got if level_want is not None else all(
            item.level != "ERROR" for item in check(text, kind).items
        )
        if not hit:
            failed += 1
            print(f"rule_id 自查失败：{kind} 期望 ({level_want}, {rid_want})，实际 {got}")
    # 未闭合围栏报 MD-FENCE-UNCLOSED 且行号落在开围栏行；正常闭合不报。
    unclosed_fence_cases = [
        ("official-letter", "# 函\n\n```\n正文被吞\n", 3),
        ("official-letter", "# 函\n\n```rust\ncode\n", 3),
        ("official-letter", "# 函\n\n~~~\n内容\n", 3),
        ("official-letter", "# 函\n\n````\n```\n仍未闭\n", 3),
        ("official-letter", "# 函\n\n```\n``` 带字不算关闭\n", 3),
        ("official-letter", "# 函\n\n```mermaid\nflowchart LR\n", 3),
        ("official-letter", "# 函\n\n```mermaid\nflowchart LR\n```\n", None),
        ("official-letter", "# 函\n\n~~~\n内容\n~~~\n正文。\n", None),
        ("official-letter", "# 函\n\n````\n```\n````\n正文。\n", None),
    ]
    for kind, text, open_line_want in unclosed_fence_cases:
        total += 1
        got = [
            item.line
            for item in check(text, kind).items
            if item.rule_id == "MD-FENCE-UNCLOSED" and item.level == "ERROR"
        ]
        want = [] if open_line_want is None else [open_line_want]
        if got != want:
            failed += 1
            print(f"围栏闭合自查失败：期望行 {want}，实际行 {got}（输入 {text!r}）")
    # 副标题标记是 WARN 级提示（不阻断导出，无效位置退回普通正文），单独断言告警行为。
    subtitle_cases = [
        ("plain-document", "# 主标题\n<!-- [副标题] -->\n副标题\n\n正文。\n", False),
        ("plain-document", "# 主标题\n\n<!-- [副标题] -->\n—副标题\n正文。\n", False),
        ("plain-document", "# 主标题\n<!-- [副标题] -->\n\n正文第一段。\n", True),
        ("plain-document", "# 主标题\n\n正文。\n\n<!-- [副标题] -->\n——副标题\n", True),
        ("plain-document", "# 主标题\n<!-- [副标题] -->\n——一\n\n<!-- [副标题] -->\n——二\n", True),
        ("plain-document", "# 主标题\n\n<!-- [附件] -->\n\n# 附件\n<!-- [副标题] -->\n——附件副标题\n", True),
        ("research-report", "# 报告题名\n\n<!-- [正文] -->\n\n<!-- [副标题] -->\n副标题\n\n## 章\n\n正文。\n", False),
    ]
    for kind, text, want_warn in subtitle_cases:
        warns = [
            item.message
            for item in check(text, kind).items
            if item.level == "WARN" and "副标题" in item.message
        ]
        if bool(warns) != want_warn:
            failed += 1
            print(f"副标题自测（{kind}）期望 warn={want_warn}，实际 {warns}：{text!r}")
    total += len(subtitle_cases)
    print(f"自查 {total - failed}/{total} 条通过。", file=sys.stderr)
    return 1 if failed else 0


def main() -> int:
    parser = argparse.ArgumentParser(description="检查 Markdown 是否符合公文助手的公文子集")
    parser.add_argument("file", nargs="?", help="Markdown 文件路径，- 表示从标准输入读取")
    parser.add_argument(
        "--kind",
        default="official-letter",
        help="文种：公函 / 电话通知 / 电话记录单 / 普通公文 / 会议议程 / 会议纪要 / 白头件 / 红头呈批件 / 研究报告（也认英文名）",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="输出带 rule_id 的 JSON 数组（供差分测试与评测脚本使用），退出码规则不变",
    )
    parser.add_argument(
        "--selftest",
        action="store_true",
        help="不检查稿件，改为自查本脚本的判据（改过脚本就跑一次）",
    )
    args = parser.parse_args()
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
        sys.stderr.reconfigure(encoding="utf-8")
    if args.selftest:
        return selftest()
    if not args.file:
        parser.error("要给一个 Markdown 文件，或用 --selftest 自查")
    kind = ALIASES.get(args.kind, args.kind)
    if kind not in KINDS:
        parser.error(f"不认识的文种：{args.kind}")
    if args.file == "-":
        text = sys.stdin.buffer.read().decode("utf-8-sig")
    else:
        with open(args.file, encoding="utf-8-sig") as handle:
            text = handle.read()
    print(f"按「{KINDS[kind]}」检查", file=sys.stderr)
    report = check(text, kind)
    return report.print_json() if args.json else report.print()


if __name__ == "__main__":
    sys.exit(main())
