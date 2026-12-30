//! 「插入图片」图注与 PDF 页码确认框，以及图片行右键的图注/页码编辑。
//!
//! 背景：公文与研报的排版规则都是「图片 alt（方括号文字）非空就印『图 N　alt』」。
//! 以前插图把原文件名自动塞进 alt，会把 `IMG_1234` 直接印到纸面图下方。现在插图后
//! 先由用户确认图注（默认留空=只插图不编号）与 PDF 页码，图注也可事后在右键改。

use crate::draft_page::{DraftPage, editor_cursor};
use crate::theme;
use eframe::egui;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub(crate) struct ImageInsertRow {
    pub path: PathBuf,
    pub caption: String,
    pub page: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ImageInsertState {
    pub rows: Vec<ImageInsertRow>,
}

#[derive(Debug, Clone)]
pub(crate) struct ImageLineEditState {
    pub line_start: usize,
    pub expected_line: String,
    pub caption: String,
    pub page: String,
    pub is_pdf: bool,
    pub focus_page: bool,
    pub focus_caption: bool,
}

/// 解析独占一行的图片引用，返回 (行首空白, alt, src含可能的#page锚, 右括号后的尾巴如锚点)。
pub(crate) fn parse_image_line(line: &str) -> Option<(String, String, String, String)> {
    let trimmed_start = line.trim_start();
    let indent = &line[..line.len() - trimmed_start.len()];
    let rest = trimmed_start.strip_prefix("![")?;
    let close = rest.find(']')?;
    let after_close = &rest[close + 1..];
    if !after_close.starts_with('(') {
        return None;
    }
    let after_open = &after_close[1..];
    let close_paren = after_open.find(')')?;
    let src = after_open[..close_paren].trim().to_string();
    if src.is_empty() {
        return None;
    }
    let suffix = after_open[close_paren + 1..].to_string();
    Some((indent.to_string(), rest[..close].to_string(), src, suffix))
}

/// 按新图注 / 新页码改写一行图片 Markdown；None 表示该项保持原值。
/// 页码只在大于 1 时写 `#page=N`；研报行尾的 `{#id}` 锚点尾巴原样保留。
pub(crate) fn rewrite_image_line(
    line: &str,
    new_caption: Option<&str>,
    new_page: Option<u32>,
) -> Option<String> {
    let (indent, old_alt, src, suffix) = parse_image_line(line)?;
    let (base_src, _) = crate::images::split_page_anchor(&src);
    let alt = match new_caption {
        Some(text) => crate::images::sanitize_caption(text),
        None => old_alt,
    };
    let src_new = match new_page {
        Some(p) if p > 1 => format!("{base_src}#page={p}"),
        Some(_) => base_src.to_string(),
        None => src.clone(),
    };
    Some(format!("{indent}![{alt}]({src_new}){suffix}"))
}

/// 按文件扩展名判断原文件是否 PDF（插入对话框里原始路径扩展名还在，最直接）。
pub(crate) fn path_is_pdf(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

fn line_range_containing(text: &str, byte: usize) -> (usize, usize) {
    let mut byte = byte.min(text.len());
    while byte > 0 && !text.is_char_boundary(byte) {
        byte -= 1;
    }
    let start = text[..byte].rfind('\n').map_or(0, |i| i + 1);
    let end = text[byte..].find('\n').map_or(text.len(), |i| byte + i);
    (start, end)
}

/// 光标所在行是不是图片行；返回是否 PDF 与当前 alt 非空（供右键菜单决定显示哪些项）。
pub(crate) fn image_line_info(markdown: &str, cursor_byte: usize) -> Option<(bool, bool)> {
    let (start, end) = line_range_containing(markdown, cursor_byte);
    let line = &markdown[start..end];
    let (_, alt, src, _) = parse_image_line(line)?;
    let is_pdf = crate::images::is_pdf_ref(&src);
    Some((is_pdf, !alt.trim().is_empty()))
}

impl DraftPage<'_> {
    /// 文件对话框选好图片后调用：打开图注与页码确认框（此时尚未写正文，也不阻塞主线程）。
    pub(crate) fn open_image_insert_dialog(&mut self, files: &[PathBuf]) {
        if !self.doc.can_edit_body() {
            *self.status = "当前稿件只读，不能插入图片。".into();
            return;
        }
        let rows: Vec<ImageInsertRow> = files
            .iter()
            .filter(|p| crate::images::is_supported(p))
            .map(|p| ImageInsertRow {
                path: p.clone(),
                caption: String::new(),
                page: "1".to_string(),
            })
            .collect();
        if rows.is_empty() {
            *self.status =
                "没有可插入的图片文件（支持 PNG / JPG / WebP / BMP / GIF / PDF）。".into();
            return;
        }
        self.doc.image_insert = Some(ImageInsertState { rows });
    }

    pub(crate) fn image_insert_modal(&mut self, ctx: &egui::Context) {
        if self.doc.image_insert.is_none() {
            return;
        }
        let mut confirm = false;
        let mut cancel = false;
        let mut remove_idx: Option<usize> = None;
        let mut fill_all_names = false;
        let mut clear_all = false;

        let response = egui::Modal::new(egui::Id::unique(("image_insert_options", self.doc.key)))
            .frame(theme::card())
            .show(ctx, |ui| {
                ui.set_width(620.0);
                ui.heading("插入图片 / PDF 插图");
                ui.add_space(4.0);
                ui.label("图注留空：只插图，不排图号和图题；填写图注：图下方自动印「图 N　图注」。");
                ui.weak("多页 PDF 可指定页码（从第 1 页起）；图片先入资源库，确认后后台写入正文，可 Ctrl+Z 撤销。");
                ui.add_space(8.0);

                if let Some(state) = &mut self.doc.image_insert {
                    ui.horizontal(|ui| {
                        if ui.small_button("全部用文件名作图注").clicked() {
                            fill_all_names = true;
                        }
                        if ui.small_button("全部清空图注").clicked() {
                            clear_all = true;
                        }
                    });
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .max_height(340.0)
                        .show(ui, |ui| {
                            for (idx, row) in state.rows.iter_mut().enumerate() {
                                let file_name = row
                                    .path
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("图片");
                                ui.group(|ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.label(egui::RichText::new(file_name).strong()).on_hover_text(
                                            row.path.display().to_string(),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui
                                                    .small_button("移除")
                                                    .on_hover_text(
                                                        "从本次插入列表移除（不删除磁盘上的原图文件）",
                                                    )
                                                    .clicked()
                                                {
                                                    remove_idx = Some(idx);
                                                }
                                                if ui
                                                    .small_button("用文件名")
                                                    .on_hover_text(
                                                        "将图注设为文件名（不含扩展名）",
                                                    )
                                                    .clicked()
                                                {
                                                    row.caption = file_stem_of(&row.path);
                                                }
                                            },
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label("图注");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut row.caption)
                                                .hint_text("可留空（不排图号图题）")
                                                .desired_width(360.0),
                                        );
                                        if path_is_pdf(&row.path) {
                                            ui.label("页码");
                                            ui.add(
                                                egui::TextEdit::singleline(&mut row.page)
                                                    .desired_width(52.0),
                                            );
                                        }
                                    });
                                });
                                ui.add_space(4.0);
                            }
                        });
                }

                ui.separator();
                ui.horizontal(|ui| {
                    let count = self.doc.image_insert.as_ref().map_or(0, |s| s.rows.len());
                    if theme::primary_icon_button_enabled(
                        ui,
                        count > 0,
                        theme::Icon::Image,
                        &format!("插入 {count} 项"),
                    )
                    .clicked()
                    {
                        confirm = true;
                    }
                    if ui.button("取消").clicked() {
                        cancel = true;
                    }
                });
            });

        if fill_all_names && let Some(state) = &mut self.doc.image_insert {
            for row in &mut state.rows {
                row.caption = file_stem_of(&row.path);
            }
        }
        if clear_all && let Some(state) = &mut self.doc.image_insert {
            for row in &mut state.rows {
                row.caption.clear();
            }
        }
        if let (Some(idx), Some(state)) = (remove_idx, &mut self.doc.image_insert)
            && idx < state.rows.len()
        {
            state.rows.remove(idx);
        }

        if confirm {
            let items: Vec<(PathBuf, String, u32)> = self
                .doc
                .image_insert
                .take()
                .map(|s| {
                    s.rows
                        .into_iter()
                        .map(|row| {
                            let page = row
                                .page
                                .trim()
                                .parse::<u32>()
                                .ok()
                                .filter(|p| *p >= 1)
                                .unwrap_or(1);
                            (row.path, row.caption, page)
                        })
                        .collect()
                })
                .unwrap_or_default();
            if !items.is_empty() {
                self.actions
                    .push(crate::app::DraftAction::ImportImagesWithOptions {
                        key: self.doc.key,
                        items,
                    });
                *self.status = "正在后台导入图片并写入正文…".into();
            }
        } else if cancel || response.should_close() {
            self.doc.image_insert = None;
        }
    }

    /// 打开光标所在图片行的图注/页码编辑框（edit_page=true 时光标先落在页码框）。
    pub(crate) fn open_image_line_edit(&mut self, ctx: &egui::Context, edit_page: bool) {
        if !self.doc.can_edit_body() {
            *self.status = "只读稿件不能修改图注与页码。".into();
            return;
        }
        let text = self.doc.generated_markdown.clone();
        let cursor = editor_cursor(ctx, &text).unwrap_or(text.len());
        let (start, end) = line_range_containing(&text, cursor);
        let line = text[start..end].to_string();
        let Some((_, alt, src, _)) = parse_image_line(&line) else {
            *self.status = "请把光标放在图片引用那一行再编辑图注或页码。".into();
            return;
        };
        let (base_src, old_page) = crate::images::split_page_anchor(&src);
        let is_pdf = crate::images::is_pdf_ref(base_src);
        self.doc.image_line_edit = Some(ImageLineEditState {
            line_start: start,
            expected_line: line,
            caption: alt,
            page: old_page.unwrap_or(1).to_string(),
            is_pdf,
            focus_page: edit_page,
            focus_caption: !edit_page,
        });
        self.doc.pending_source_jump = Some(start);
    }

    pub(crate) fn clear_image_line_caption(&mut self, ctx: &egui::Context) {
        if !self.doc.can_edit_body() {
            *self.status = "只读稿件不能修改图注。".into();
            return;
        }
        let text = self.doc.generated_markdown.clone();
        let cursor = editor_cursor(ctx, &text).unwrap_or(text.len());
        let (start, end) = line_range_containing(&text, cursor);
        let line = &text[start..end];
        let Some(rewritten) = rewrite_image_line(line, Some(""), None) else {
            *self.status = "光标所在行不是图片引用行。".into();
            return;
        };
        let mut updated = text.clone();
        updated.replace_range(start..end, &rewritten);
        let caret = start + rewritten.len();
        if self.write_markdown_with_undo(ctx, updated, caret..caret) {
            *self.status = "已去掉图题文字：图片不再编号、不占图号（可按 Ctrl+Z 撤销）。".into();
        }
    }

    pub(crate) fn image_line_edit_modal(&mut self, ctx: &egui::Context) {
        if self.doc.image_line_edit.is_none() {
            return;
        }
        let mut confirm = false;
        let mut cancel = false;
        let response = egui::Modal::new(egui::Id::unique(("image_line_edit", self.doc.key)))
            .frame(theme::card())
            .show(ctx, |ui| {
                ui.set_width(440.0);
                ui.heading("编辑图注与 PDF 页码");
                ui.add_space(4.0);
                ui.label("图注留空则不排图号图题；填写后图片下方印「图 N　图注」。");
                ui.add_space(8.0);
                if let Some(state) = &mut self.doc.image_line_edit {
                    ui.horizontal(|ui| {
                        ui.label("图注");
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut state.caption)
                                .hint_text("可留空")
                                .desired_width(330.0),
                        );
                        if state.focus_caption {
                            resp.request_focus();
                            state.focus_caption = false;
                        }
                    });
                    if state.is_pdf {
                        ui.horizontal(|ui| {
                            ui.label("页码");
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut state.page).desired_width(80.0),
                            );
                            if state.focus_page {
                                resp.request_focus();
                                state.focus_page = false;
                            }
                            ui.weak("第 N 页（从 1 起，只插一页）");
                        });
                    }
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if theme::primary_icon_button(ui, theme::Icon::Check, "确定").clicked() {
                        confirm = true;
                        ui.close();
                    }
                    if ui.button("取消").clicked() {
                        cancel = true;
                        ui.close();
                    }
                });
            });

        if confirm {
            if let Some(state) = self.doc.image_line_edit.take() {
                self.apply_image_line_edit(ctx, &state);
            }
        } else if cancel || response.should_close() {
            self.doc.image_line_edit = None;
        }
    }

    fn apply_image_line_edit(&mut self, ctx: &egui::Context, state: &ImageLineEditState) {
        let text = self.doc.generated_markdown.clone();
        let (start, end) = line_range_containing(&text, state.line_start);
        let current_line = &text[start..end];
        if current_line != state.expected_line {
            *self.status = "这行图片在编辑期间已改动，本次修改未写入，请重新打开编辑。".into();
            return;
        }
        let page = state
            .page
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|p| *p >= 1)
            .unwrap_or(1);
        let new_page = if state.is_pdf { Some(page) } else { None };
        let Some(rewritten) = rewrite_image_line(current_line, Some(&state.caption), new_page)
        else {
            *self.status = "无法解析图片引用行，未做修改。".into();
            return;
        };
        let mut updated = text;
        updated.replace_range(start..end, &rewritten);
        let caret = start + rewritten.len();
        if self.write_markdown_with_undo(ctx, updated, caret..caret) {
            *self.status = "已更新图注/页码（可按 Ctrl+Z 撤销）。".into();
        }
    }
}

fn file_stem_of(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_line_rewrite_keeps_research_label_and_updates_caption_and_page() {
        let line = "  ![旧图题](images/abc#page=3){#fig:flow}";
        let (indent, alt, src, suffix) = parse_image_line(line).unwrap();
        assert_eq!(indent, "  ");
        assert_eq!(alt, "旧图题");
        assert_eq!(src, "images/abc#page=3");
        assert_eq!(suffix, "{#fig:flow}");

        // 只改图注不动页码
        assert_eq!(
            rewrite_image_line(line, Some("新图题"), None).unwrap(),
            "  ![新图题](images/abc#page=3){#fig:flow}"
        );
        // 改页码保留图注
        assert_eq!(
            rewrite_image_line(line, None, Some(5)).unwrap(),
            "  ![旧图题](images/abc#page=5){#fig:flow}"
        );
        // 清空图注并回到第 1 页（去掉 #page 锚）
        assert_eq!(
            rewrite_image_line(line, Some("  "), Some(1)).unwrap(),
            "  ![](images/abc){#fig:flow}"
        );
    }

    #[test]
    fn sanitize_caption_blocks_bracket_breakout_and_allows_empty() {
        assert_eq!(
            crate::images::sanitize_caption("图 [1] (方案)\n"),
            "图 ［1］ (方案)"
        );
        assert_eq!(crate::images::sanitize_caption("   "), "");
    }

    #[test]
    fn image_line_info_detects_pdf_anchor_and_alt() {
        let md = "前文\n![](images/x#page=2)\n后文";
        let pos = md.find("![").unwrap() + 2;
        assert_eq!(image_line_info(md, pos), Some((false, false)));
        assert_eq!(
            image_line_info("![](images/x){#fig:a}\n", 4),
            Some((false, false))
        );
    }
}
