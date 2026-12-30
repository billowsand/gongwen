//! 起草页外壳：create_ui 主入口、只读横幅与清空审校确认。
//!
//! 由 src/draft_page.rs 拆分而来：本文件是模块 `draft_page::page`，与其它子模块共享
//! `draft_page` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::app::{
    DraftAction, FORM_CONTENT_MIN_WIDTH, FORM_PANEL_DEFAULT_WIDTH, FORM_PANEL_MAX_WIDTH,
    FORM_PANEL_MIN_WIDTH, accent, warn,
};
use crate::draft_page::{DraftDiffState, DraftPage, MarkdownFindState};
use crate::models::ManuscriptStatus;
use crate::theme;
use eframe::egui;

/// 右侧抽屉（审校结果）的默认宽度。
const DRAWER_DEFAULT_WIDTH: f32 = 300.0;

impl DraftPage<'_> {
    pub(crate) fn create_ui(&mut self, ui: &mut egui::Ui) {
        self.sync_candidates(ui.ctx());
        #[cfg(feature = "ai-workbench")]
        self.sync_ai_session();
        egui::Panel::top("draft_toolbar")
            .show_separator_line(!theme::smartisan::active())
            .frame(theme::panel(theme::surface(), 10))
            .show(ui, |ui| self.ribbon(ui));
        // AI 侧栏先于审校抽屉声明，贴在最右边。
        #[cfg(feature = "ai-workbench")]
        if !self.doc.writing.open {
            self.ai_panel_side(ui);
        }
        // 历史版本时间轴：第 ④ 期并入左侧时间轴列，旧右侧抽屉下线。
        let mut result_open = self.doc.result_drawer_open && !self.doc.writing_history_open();
        let mut close_result = false;
        egui::Panel::right("review_result_drawer_right_v1")
            .default_size(DRAWER_DEFAULT_WIDTH)
            .size_range(240.0..=460.0)
            .frame(theme::panel(theme::canvas(), 12))
            .show_collapsible(ui, &mut result_open, |ui| {
                close_result = self.result_drawer_ui(ui);
            });
        if close_result {
            result_open = false;
        }
        self.doc.result_drawer_open = result_open;
        if !self.doc.form_collapsed {
            // 新 ID 用于丢弃旧版本持久化的超宽面板尺寸，让紧凑默认值立即生效。
            egui::Panel::left("create_form_compact_v3")
                .default_size(FORM_PANEL_DEFAULT_WIDTH)
                .size_range(FORM_PANEL_MIN_WIDTH..=FORM_PANEL_MAX_WIDTH)
                .frame(theme::panel(
                    if theme::smartisan::active() {
                        theme::surface()
                    } else {
                        theme::canvas()
                    },
                    12,
                ))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.strong("文档要素");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::icon_button_with_tip(
                                ui,
                                theme::Icon::PanelClose,
                                "收起文档要素填报区",
                                "收起左侧填报区，扩大审校稿空间",
                            )
                            .clicked()
                            {
                                self.doc.form_collapsed = true;
                            }
                        });
                    });
                    ui.separator();
                    // 必须在进入纵向 ScrollArea 前取得有限宽度；滚动内容内部的
                    // available_width 首帧可能为无穷大，会反向把侧栏撑到最大值。
                    let form_content_width =
                        (ui.available_width() - 18.0).max(FORM_CONTENT_MIN_WIDTH);
                    let editable = !self.doc.read_only();
                    // 文种、套版和缩略导航图是"去哪儿填"，不跟着"填什么"一起滚。
                    ui.add_enabled_ui(editable, |ui| self.form_header_ui(ui, form_content_width));
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("form_scroll")
                        .auto_shrink([false; 2])
                        .show(ui, |ui| {
                            ui.add_enabled_ui(editable, |ui| self.form_ui(ui, form_content_width));
                        });
                });
        }
        // 文号行的取号卡在表单里只登记请求，查库放到这里：不在表单绘制中间开库。
        if self.resolve_issue_hint() {
            ui.ctx().request_repaint();
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                self.read_only_banner(ui);
                #[cfg(feature = "ai-workbench")]
                if self.doc.writing.open {
                    self.writing_workspace(ui);
                    return;
                }
                if let Some(loaded) = &self.doc.loaded_version
                    && self.doc.manuscript_id == Some(loaded.manuscript_id)
                {
                    ui.group(|ui| {
                        ui.colored_label(
                            accent(),
                            format!(
                                "当前编辑内容来自版本 v{}《{}》，提交版本将追加为新版本。",
                                loaded.version_number, loaded.name
                            ),
                        );
                    });
                    ui.add_space(6.0);
                }
                self.preview_ui(ui);
            });
        self.clear_review_confirm_modal(ui.ctx());
        self.heading_focus_modal(ui.ctx());
        self.reference_picker_modal(ui.ctx());
        self.kind_switch_modal(ui.ctx());
        self.image_insert_modal(ui.ctx());
        self.image_line_edit_modal(ui.ctx());
    }

    /// 清空审校稿的确认框使用真正的 Modal：遮罩会阻止点击穿透到编辑器或功能区，
    /// Esc、点遮罩和“取消”都只关闭确认，不改稿件。
    pub(crate) fn clear_review_confirm_modal(&mut self, ctx: &egui::Context) {
        if !self.doc.clear_review_confirm {
            return;
        }

        let mut confirm = false;
        let response = egui::Modal::new(egui::Id::unique(("clear_review_confirm", self.doc.key)))
            .frame(theme::card())
            .show(ctx, |ui| {
                ui.set_width(360.0);
                ui.heading("清空审校稿？");
                ui.add_space(4.0);
                ui.label("正文、审校提示、查找状态和本次导出结果都会被清除。");
                ui.colored_label(
                    theme::warn(),
                    "正文清空后可按 Ctrl+Z 撤销恢复；不会删除稿件库中的已保存版本。",
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(theme::warning_icon_button(theme::Icon::Trash, "确认清空"))
                        .clicked()
                    {
                        confirm = true;
                    }
                    if ui.button("取消").clicked() {
                        ui.close();
                    }
                });
            });

        if confirm {
            if self.clear_review_output(ctx) {
                *self.status =
                    "已清空审校稿（可按 Ctrl+Z 撤销正文）；稿件库中的已保存版本未受影响。".into();
            }
            self.doc.clear_review_confirm = false;
        } else if response.should_close() {
            self.doc.clear_review_confirm = false;
        }
    }

    /// 清空与审校稿内容绑定的全部瞬时状态，避免正文没了但旧提示、旧导出链接或
    /// “来自版本 vN”的横幅仍留在界面上。
    pub(crate) fn clear_review_output(&mut self, ctx: &egui::Context) -> bool {
        if !self.doc.can_edit_body() {
            *self.status = "当前稿件只读，不能清空正文。".into();
            return false;
        }
        crate::draft_page::diff_editor::replace_with_undo_for_key(
            ctx,
            self.doc.key,
            true,
            &mut self.doc.generated_markdown,
            String::new(),
            0..0,
        );
        self.doc.batch_edit_undo = None;
        self.doc.warnings.clear();
        // 建议全都锚在这份正文上，正文没了就一条也不成立；旧建议清单重置，正文本身可 Ctrl+Z 撤销。
        self.doc.revisions.clear();
        self.doc.proof_warnings.clear();
        self.doc.proof_markdown.clear();
        self.doc.output_files.clear();
        self.doc.export_error = None;
        self.doc.loaded_version = None;
        self.doc.draft_diff = DraftDiffState::default();
        self.doc.result_drawer_open = false;
        self.doc.preview_anchor = None;
        self.doc.editor_selection.clear();
        self.doc.selection_toolbar.reset();
        self.doc.pending_source_jump = None;
        self.doc.pending_source_selection = None;
        self.doc.pending_render_jump = false;
        self.doc.pending_source_reveal = false;
        self.doc.markdown_find = MarkdownFindState::default();
        self.doc.heading_focus = None;
        true
    }

    /// 只读稿件的顶部横幅。发布件可以就地退回草稿继续改，归档件只作说明。
    pub(crate) fn read_only_banner(&mut self, ui: &mut egui::Ui) {
        if !self.doc.read_only() {
            return;
        }
        let published = self.doc.record_status == ManuscriptStatus::Published;
        ui.horizontal(|ui| {
            ui.colored_label(
                warn(),
                if published {
                    "这篇已发布，当前为只读。可预览、导出、看版本，但不能改。"
                } else {
                    "这篇已归档，归档稿不可修改。可预览、导出、查看版本历史。"
                },
            );
            if published
                && let Some(id) = self.doc.manuscript_id
                && ui
                    .add(theme::icon_text_button(theme::Icon::Edit, "退回草稿并编辑"))
                    .clicked()
            {
                self.actions.push(DraftAction::RevertToDraft(id));
            }
        });
        ui.add_space(6.0);
    }
}
