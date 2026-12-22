//! 「插入 → 流程图 / Mermaid」下拉的内置模板与插入动作。
//!
//! 模板语法取自本机 merman 引擎测试通过的样例结构，图题紧跟结束围栏写在下一行
//! `图：…`，预览、PDF 与 Word 统一由程序配「图 N」流水号。

use crate::draft_page::DraftPage;
use eframe::egui;

/// 一张可选图表：(按钮名, 悬停说明, 图内源码, 默认图题)。
pub(crate) const DIAGRAM_TEMPLATES: [(&str, &str, &str, &str); 5] = [
    (
        "流程图（纵向）",
        "flowchart TD：环节自上而下排，适合多步骤办理流程；插入后改方括号里的文字即可",
        "flowchart TD\n  A[事项提出] --> B{审核是否通过}\n  B -- 是 --> C[组织实施]\n  B -- 否 --> D[修改完善]\n  D --> B",
        "事项办理流程",
    ),
    (
        "序列图",
        "sequenceDiagram：两个角色之间按时间顺序交互消息",
        "sequenceDiagram\n  经办部门->>审核部门: 报送材料\n  审核部门-->>经办部门: 反馈意见",
        "报审衔接流程",
    ),
    (
        "甘特图",
        "gantt：按日期排出各阶段任务与先后衔接（横道进度）",
        "gantt\n  dateFormat YYYY-MM-DD\n  section 准备阶段\n  方案起草 :a1, 2026-01-01, 7d\n  征求意见 :a2, after a1, 5d\n  section 实施阶段\n  组织实施 :a3, after a2, 10d",
        "工作进度安排",
    ),
    (
        "饼图",
        "pie：扇区名用英文双引号包住；图内百分比按所给数值绘制",
        "pie\n  \"人员经费\" : 45\n  \"公用经费\" : 30\n  \"项目支出\" : 25",
        "经费构成占比",
    ),
    (
        "时间线",
        "timeline：按时间段列里程碑事项",
        "timeline\n  section 上半年\n    制定方案 : 完成起草\n  section 下半年\n    推进落实 : 组织实施",
        "工作推进时间线",
    ),
];

/// 拼成一段完整的公文助手 Markdown：Mermaid 围栏 + 紧跟的「图：」图题行。
pub(crate) fn diagram_markdown(source: &str, caption: &str) -> String {
    format!("```mermaid\n{source}\n```\n图：{caption}")
}

impl DraftPage<'_> {
    /// 在光标处插入一张 Mermaid 图表模板，并选中默认图题方便用户直接改字。
    pub(crate) fn insert_diagram_template(
        &mut self,
        ctx: &egui::Context,
        source: &str,
        caption: &str,
    ) {
        if !self.doc.can_edit_body() {
            *self.status = "当前稿件只读，不能插入图表。".into();
            return;
        }
        let snippet = diagram_markdown(source, caption);
        let (updated, position) = self.block_insertion(ctx, &snippet);
        let caption_start = position + snippet.len().saturating_sub(caption.len());
        let caption_end = position + snippet.len();
        self.write_markdown_with_undo(ctx, updated, caption_start.min(caption_end)..caption_end);
        *self.status =
            "已插入 Mermaid 图表模板：选中处是图题（程序自动编图号），上方方括号/文字是图中内容。"
                .into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_menu_diagram_template_parses_and_renders() {
        for (label, _hint, source, caption) in DIAGRAM_TEMPLATES {
            crate::mermaid::layout_svg_for_test(source)
                .unwrap_or_else(|e| panic!("模板「{label}」merman 渲染失败：{e}"));
            let md = diagram_markdown(source, caption);
            let blocks = crate::export::parse_markdown(&md);
            let diagrams: Vec<_> = blocks
                .iter()
                .filter(|b| matches!(b, crate::export::MarkdownBlock::Diagram { .. }))
                .collect();
            assert_eq!(
                diagrams.len(),
                1,
                "模板「{label}」应被解析成恰好一张图表：{md}"
            );
            match diagrams[0] {
                crate::export::MarkdownBlock::Diagram {
                    caption: parsed_cap,
                    ..
                } => {
                    assert_eq!(parsed_cap, caption, "模板「{label}」图题应解析为给定图题");
                }
                _ => unreachable!(),
            }
        }
    }
}
