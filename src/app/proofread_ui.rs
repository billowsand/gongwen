//! 校对词表管理页：改、停用、自建、试规则。
//!
//! 由 src/app.rs 拆分而来：本文件是模块 `app::proofread_ui`，与其它子模块共享
//! `app` 根模块的私有可见性。
//!
//! 内置的 155 条是编译进二进制的**种子**，发行版里用户碰不到那个文件，所以
//! 这一页是唯一的管理入口。三条语义与 AI 提示词页保持一致：内置条目可改、
//! 可停用、可恢复默认，但删不掉；自建条目可以删。
//!
//! 编辑区里刻意不让用户裸写正则——命中条件走下拉，「后接/前接」这类前后文
//! 判断由程序做。真需要正则时也有入口，但会当场试编译并红字报错，而不是等到
//! 校对时才发现规则没生效。旁边的试验区是配套的：粘一段话进去立刻看命中在
//! 哪儿，否则用户写完规则心里没底，就不会写第二条。

use std::collections::BTreeMap;

use super::file_dialog::FileDialogSpec;
use crate::app::GongwenApp;
use crate::app::export_flow::{DestinationOffer, ExportRequest, SealOffer};
use crate::app::import_flow::{CredentialPolicy, ImportSession, ImportSource};
use crate::export::pipeline::policy::Sensitivity;
use crate::export::pipeline::seal::SealMode;
use crate::import::{ImportFailure, InboundBudget};
use crate::models::ProofreadRule;
use crate::proofread::{self, Entry, Level};
use crate::theme;
use eframe::egui;

/// 命中条件的五种形态。界面上是下拉框，避免用户为了"后接"去学正则。
const CONDITION_KINDS: [(&str, &str); 6] = [
    ("总是", "出现即命中"),
    ("后接", "紧随其后是这些词之一才命中"),
    ("不后接", "紧随其后不是这些词才命中"),
    ("前接", "紧邻其前是这些词之一才命中"),
    ("不前接", "紧邻其前不是这些词才命中"),
    ("正则", "整句型问题才用，如「通过…使…」缺主语"),
];

const LEVELS: [(&str, &str); 3] = [
    ("必错", "确定的错误，可一键替换"),
    ("疑似", "需人判断，只提示不自动改"),
    ("提示", "弱提示，可整组关闭"),
];

/// 词表页的界面状态。不进配置文件——都是当次会话的筛选和编辑暂存。
#[derive(Default)]
pub(crate) struct ProofreadPageState {
    pub(crate) document_kind: crate::models::TemplateKind,
    pub(crate) filter: String,
    /// 分组筛选；空串表示全部。
    pub(crate) group: String,
    /// 级别筛选；`None` 表示全部。
    pub(crate) level: Option<Level>,
    /// 当前选中的条目编号。
    pub(crate) selected: Option<String>,
    /// 新建或筛选后把列表带回顶部。
    pub(crate) scroll_to_top: bool,
    /// 切换词条时让编辑区回到顶部。
    pub(crate) editor_scroll_to_top: bool,
    /// 新建后聚焦错误写法输入框。
    pub(crate) focus_new_rule: Option<String>,
    /// 试验区的文本，跨条目保留——试完一条接着试下一条不用重贴。
    pub(crate) sample: String,
}

impl GongwenApp {
    pub(crate) fn proofread_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.heading("校对词表");
            ui.add_space(6.0);
            theme::chip(
                ui,
                "仅保存在本机",
                theme::text_muted(),
                theme::surface_sunk(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::primary_icon_button(ui, theme::Icon::Save, "保存更改").clicked() {
                    self.config.proofread.prune();
                    self.persist();
                }
                if ui
                    .add(theme::icon_text_button(theme::Icon::Plus, "新建词条"))
                    .on_hover_text("新增一条本单位自己的校对规则")
                    .clicked()
                {
                    let id = self.config.proofread.next_custom_id();
                    self.config.proofread.custom.push(ProofreadRule {
                        id: id.clone(),
                        level: "疑似".into(),
                        condition: "总是".into(),
                        group: "自定义".into(),
                        enabled: true,
                        ..Default::default()
                    });
                    self.proofread_page.selected = Some(id.clone());
                    self.proofread_page.filter.clear();
                    self.proofread_page.group.clear();
                    self.proofread_page.level = None;
                    self.proofread_page.scroll_to_top = true;
                    self.proofread_page.editor_scroll_to_top = true;
                    self.proofread_page.focus_new_rule = Some(id);
                }
                if ui
                    .add(theme::icon_text_button(theme::Icon::FileUp, "导入 Excel"))
                    .on_hover_text("按条目编号增量合并；与内置一致的行不会留下改动")
                    .clicked()
                {
                    self.import_proofread_xlsx();
                }
                if ui
                    .add(theme::icon_text_button(theme::Icon::FileDown, "导出 Excel"))
                    .on_hover_text("导出当前生效的全部词条，改完再导回来")
                    .clicked()
                {
                    self.export_proofread_xlsx();
                }
            });
        });

        // 按钮可能刚新建或导入词条，必须在操作后重建本帧的生效词表。
        let lexicon = proofread::Lexicon::resolved_shared(&self.config.proofread);
        ui.add_space(4.0);
        self.proofread_overview_ui(ui, &lexicon);
        self.document_rule_catalog_ui(ui);

        for warning in &lexicon.load_warnings {
            theme::notice(
                ui,
                theme::Icon::TriangleAlert,
                theme::danger(),
                theme::danger_soft(),
                warning,
            );
        }

        ui.add_space(4.0);
        let previous_filters = (
            self.proofread_page.filter.clone(),
            self.proofread_page.group.clone(),
            self.proofread_page.level,
        );
        self.proofread_filters_ui(ui, &lexicon);
        if previous_filters
            != (
                self.proofread_page.filter.clone(),
                self.proofread_page.group.clone(),
                self.proofread_page.level,
            )
        {
            self.proofread_page.scroll_to_top = true;
        }
        ui.add_space(4.0);

        let visible_entries = proofread_visible_entries(&lexicon, &self.proofread_page);
        if !visible_entries
            .iter()
            .any(|entry| self.proofread_page.selected.as_deref() == Some(entry.id.as_str()))
        {
            let next = visible_entries.first().map(|entry| entry.id.clone());
            if self.proofread_page.selected != next {
                self.proofread_page.selected = next;
                self.proofread_page.scroll_to_top = true;
                self.proofread_page.editor_scroll_to_top = true;
            }
        }
        let scroll_to_top = std::mem::take(&mut self.proofread_page.scroll_to_top);

        // 两栏各自滚动，编辑长规则时不丢失左侧当前词条的位置。
        let available = ui.available_width();
        let height = ui.available_height();
        let list_width = (available * 0.40).clamp(320.0, 560.0);
        let editor_width = (available - list_width - 8.0).max(240.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(list_width, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let mut scroll = egui::ScrollArea::vertical()
                        .id_salt("proofread_list")
                        .max_width(list_width)
                        .auto_shrink([false; 2]);
                    if scroll_to_top {
                        scroll = scroll.vertical_scroll_offset(0.0);
                    }
                    scroll.show(ui, |ui| {
                        self.proofread_list_ui(ui, &visible_entries, list_width)
                    });
                },
            );
            ui.add_space(8.0);
            ui.allocate_ui_with_layout(
                egui::vec2(editor_width, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let mut scroll = egui::ScrollArea::vertical()
                        .id_salt("proofread_editor")
                        .auto_shrink([false; 2]);
                    if std::mem::take(&mut self.proofread_page.editor_scroll_to_top) {
                        scroll = scroll.vertical_scroll_offset(0.0);
                    }
                    scroll.show(ui, |ui| {
                        self.proofread_editor_ui(ui, &lexicon, &visible_entries)
                    });
                },
            );
        });
    }

    /// 展示词表之外的文档检查，并按模板选用风格提示。
    fn document_rule_catalog_ui(&mut self, ui: &mut egui::Ui) {
        ui.collapsing("文档规则与要素校验（含适用范围）", |ui| {
            ui.weak("文档规则独立于词表；强制检查只读，风格提示默认关闭，按模板明确选用。");
            egui::ComboBox::from_id_salt("document_rule_template")
                .selected_text(self.proofread_page.document_kind.label())
                .show_ui(ui, |ui| {
                    for kind in crate::models::TemplateKind::ALL {
                        ui.selectable_value(&mut self.proofread_page.document_kind, kind, kind.label());
                    }
                });
            egui::ScrollArea::vertical().id_salt("document_rule_catalog").max_height(240.0).show(ui, |ui| {
                for rule in crate::proofread_rules::RULES {
                    ui.push_id(rule.id, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if rule.optional {
                                let mut enabled = crate::proofread_rules::style_enabled(&self.config.proofread, self.proofread_page.document_kind, rule.id);
                                if ui.checkbox(&mut enabled, rule.name).changed() {
                                    crate::proofread_rules::set_style(&mut self.config.proofread, self.proofread_page.document_kind, rule.id, enabled);
                                }
                            } else {
                                ui.strong(rule.name);
                                ui.weak("程序检查");
                            }
                            ui.weak(rule.id);
                            ui.weak(rule.level_label());
                        });
                        ui.label(format!("适用：{}", rule.scope));
                        ui.label(format!("条件：{}", rule.condition));
                        ui.weak(format!("依据：{}", rule.basis));
                        ui.separator();
                    });
                }
                ui.strong("要素／模板校验（程序检查）");
                for description in [
                    "密级、保密期限与份号：按模板槽位及配置的保密规则核对。",
                    "主送、发文、呈报领导、联系人：按模板必填项与标准词库核对。",
                    "联合发文：主办单位、单位互斥、承办人和电话绑定关系。",
                    "正文结构：标题、附件标记、待核实占位；真实日期与星期冲突。",
                    "会议议程：仅所选议程模板的固定字段、顺序与标点要求。",
                    "研究报告：封面要素、区段、锚点、交叉引用与参考文献。",
                ] { ui.label(description); }
                ui.weak("要素校验不挡排版导出；签发前需人工核对。风格提示的修改点「保存更改」后持久保存。");
            });
        });
    }

    /// 概况压成一行，让列表在首屏显示更多词条。
    fn proofread_overview_ui(&mut self, ui: &mut egui::Ui, lexicon: &proofread::Lexicon) {
        let enabled = lexicon.entries.iter().filter(|entry| entry.enabled).count();
        let custom = self.config.proofread.custom.len();
        let changed = self.config.proofread.overrides.len();
        let flagged = self.metrics.underperforming().len();
        let ignored = self.config.proofread.ignored.len();

        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("全部 {}", lexicon.entries.len()));
            ui.separator();
            ui.label(format!("启用 {enabled}"));
            ui.label(format!("自建 {custom}"));
            ui.label(format!("已改内置 {changed}"));
            if flagged > 0 {
                ui.colored_label(theme::warn(), format!("建议检查 {flagged} 条"));
            }
            if ignored > 0 {
                ui.label(format!("不再提示 {ignored} 条"));
                if ui
                    .add(theme::icon_text_button(theme::Icon::RotateCcw, "恢复提示"))
                    .on_hover_text("清空「不再提示」名单，这些写法重新参与校对")
                    .clicked()
                {
                    self.config.proofread.ignored.clear();
                    self.persist();
                }
            }
        });
    }

    fn export_proofread_xlsx(&mut self) {
        const FILE_NAME: &str = "公文助手校对词表.xlsx";
        let config = self.config.proofread.clone();
        let request = ExportRequest {
            native_ext: "xlsx",
            expected_single: true,
            seal_offer: SealOffer::Choose {
                default: SealMode::NativeFile,
                allow_native: true,
                allow_archive7z: true,
            },
            destination_offer: DestinationOffer::Local,
            ..ExportRequest::new(
                "导出校对词表 Excel",
                "导出校对词表 Excel（默认原生加密 xlsx，也可选密码 7z 包；含从稿件派生的用语）",
                Sensitivity::AuxiliarySensitive,
                "公文助手校对词表",
            )
        }
        .with_memory_job(move |_input, _progress| {
            let bytes = crate::proofread_xlsx::to_xlsx_bytes(&config)?;
            Ok(vec![(FILE_NAME.into(), bytes)])
        });
        self.open_export_session(&egui::Context::default(), request);
    }

    fn import_proofread_xlsx(&mut self) {
        self.request_file_with_context(
            FileDialogSpec::pick_file().filter("Excel 词表", &["xlsx", "7z"]),
            |app, path, ctx| {
                let Some(path) = path else {
                    return;
                };
                app.start_proofread_xlsx_import(ctx, vec![ImportSource::from(path)]);
            },
        );
    }

    /// 走统一导入会话：读文件、7z / Office Agile 解密与密码框重试、解析都在框架后台线程完成，
    /// 主线程只在工作区守卫校验通过后原子合并落盘。
    fn start_proofread_xlsx_import(&mut self, ctx: egui::Context, sources: Vec<ImportSource>) {
        let session = ImportSession::new(
            ctx,
            "导入校对词表",
            sources,
            InboundBudget::workbook(),
            CredentialPolicy {
                label: "校对词表密码".into(),
                ..Default::default()
            },
            |payload| {
                let xlsx_bytes = match payload.body {
                    crate::app::import_flow::DecodedBody::Archive(entries) => {
                        let entries: BTreeMap<String, Vec<u8>> = entries
                            .into_iter()
                            .map(|entry| (entry.name, entry.bytes))
                            .collect();
                        crate::proofread_xlsx::pick_xlsx_from_entries(entries)
                    }
                    crate::app::import_flow::DecodedBody::Raw(bytes)
                    | crate::app::import_flow::DecodedBody::Office(bytes) => Ok(bytes),
                }
                .map_err(|e| ImportFailure::Business(format!("导入校对词表失败：{e:#}")))?;
                crate::proofread_xlsx::parse_bytes(&xlsx_bytes)
                    .map_err(|e| ImportFailure::Business(format!("导入校对词表失败：{e:#}")))
            },
            |app, (rules, warnings), _guard| app.apply_proofread_xlsx_result(rules, warnings),
        );
        self.status = "正在读取校对词表…".into();
        self.start_import_session(session);
    }

    fn apply_proofread_xlsx_result(
        &mut self,
        rules: Vec<ProofreadRule>,
        warnings: Vec<String>,
    ) -> Result<String, String> {
        // 先克隆配置在暂存副本上合并并落盘，写盘成功后再替换内存配置，
        // 避免保存失败时内存词表已变、界面却报「已导入」。
        let report =
            super::import_flow::commit_staged_config(self, "导入校对词表", |staged| {
                let report = crate::proofread_xlsx::merge(&mut staged.proofread, rules);
                Ok(report)
            })?;
        // 坏行数量要说出来。只报"导入成功"，用户不会知道有几条被丢了。
        Ok(if warnings.is_empty() {
            format!("校对词表已导入：{}。", report.summary())
        } else {
            format!(
                "校对词表已导入：{}；{} 行有问题被跳过（{}）。",
                report.summary(),
                warnings.len(),
                warnings.join("；")
            )
        })
    }

    /// 搜索 + 分组 + 级别三个筛选，外加整组启停。
    fn proofread_filters_ui(&mut self, ui: &mut egui::Ui, lexicon: &proofread::Lexicon) {
        let mut groups: Vec<String> = lexicon
            .entries
            .iter()
            .map(|entry| entry.group.clone())
            .collect();
        groups.sort();
        groups.dedup();

        ui.horizontal_wrapped(|ui| {
            ui.add(theme::field(
                &mut self.proofread_page.filter,
                "搜索写法、编号或说明",
                240.0,
            ));

            egui::ComboBox::from_id_salt("proofread_group")
                .selected_text(if self.proofread_page.group.is_empty() {
                    "全部分组".to_string()
                } else {
                    self.proofread_page.group.clone()
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.proofread_page.group, String::new(), "全部分组");
                    for group in &groups {
                        ui.selectable_value(
                            &mut self.proofread_page.group,
                            group.clone(),
                            group.as_str(),
                        );
                    }
                });

            egui::ComboBox::from_id_salt("proofread_level")
                .selected_text(
                    self.proofread_page
                        .level
                        .map_or("全部级别", |level| level.label()),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.proofread_page.level, None, "全部级别");
                    for level in [Level::MustFix, Level::Suspect, Level::Hint] {
                        ui.selectable_value(
                            &mut self.proofread_page.level,
                            Some(level),
                            level.label(),
                        );
                    }
                });

            if (!self.proofread_page.filter.is_empty()
                || !self.proofread_page.group.is_empty()
                || self.proofread_page.level.is_some())
                && ui
                    .add(theme::icon_text_button(
                        theme::Icon::SearchClear,
                        "清除筛选",
                    ))
                    .clicked()
            {
                self.proofread_page.filter.clear();
                self.proofread_page.group.clear();
                self.proofread_page.level = None;
            }

            // 整组启停：套话虚词这类整片开关的需求，逐条点太折磨人。
            if !self.proofread_page.group.is_empty() {
                let group = self.proofread_page.group.clone();
                let ids: Vec<String> = lexicon
                    .entries
                    .iter()
                    .filter(|entry| entry.group == group)
                    .map(|entry| entry.id.clone())
                    .collect();
                if ui
                    .add(theme::icon_text_button(theme::Icon::Power, "整组启用"))
                    .clicked()
                {
                    self.set_proofread_enabled(&ids, true);
                }
                if ui
                    .add(theme::icon_text_button(theme::Icon::PowerOff, "整组停用"))
                    .clicked()
                {
                    self.set_proofread_enabled(&ids, false);
                }
            }
        });
    }

    /// 批量改启用状态。内置条目写覆盖层，自建条目直接改本体。
    fn set_proofread_enabled(&mut self, ids: &[String], enabled: bool) {
        for id in ids {
            if let Some(rule) = self
                .config
                .proofread
                .custom
                .iter_mut()
                .find(|rule| &rule.id == id)
            {
                rule.enabled = enabled;
                continue;
            }
            // 与种子默认值一致时不留覆盖记录，配置文件才不会越攒越大。
            let default_enabled = proofread::builtin_entry(id).is_some_and(|entry| entry.enabled);
            if enabled == default_enabled {
                let patch = self.config.proofread.override_mut(id);
                patch.enabled = None;
            } else {
                self.config.proofread.override_mut(id).enabled = Some(enabled);
            }
        }
        self.config.proofread.prune();
    }

    fn proofread_list_ui(
        &mut self,
        ui: &mut egui::Ui,
        visible_entries: &[&Entry],
        list_width: f32,
    ) {
        // 宽度只取自外层分栏，并预留滚动条和边距；不能由行内容反推宽度。
        if theme::smartisan::active() {
            ui.spacing_mut().item_spacing.y = 1.0;
        }
        let row_width = (list_width - 44.0).max(240.0);
        let show_group = list_width >= 430.0;
        let fixed_width = if show_group { 220.0 } else { 152.0 };
        let title_width = row_width - fixed_width;
        let mut toggle: Option<(String, bool)> = None;
        let mut select: Option<String> = None;
        let mut shown = 0usize;

        for &entry in visible_entries {
            shown += 1;

            let selected = self.proofread_page.selected.as_deref() == Some(entry.id.as_str());
            let frame = egui::Frame::new()
                .fill(if selected {
                    theme::accent_soft()
                } else {
                    theme::surface()
                })
                .corner_radius(theme::chrome_radius(6))
                .inner_margin(egui::Margin::symmetric(6, 2));
            // 整行可点（复选框除外）：手型指针 + 悬停/按下底色过渡，见 `theme::clickable_card`。
            let row = theme::clickable_card(
                ui,
                ("proofread_row", entry.id.as_str()),
                frame,
                selected,
                |ui| {
                    ui.set_width(row_width);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let mut enabled = entry.enabled;
                        if ui.checkbox(&mut enabled, "").changed() {
                            toggle = Some((entry.id.clone(), enabled));
                        }

                        let wrong = if entry.wrong.is_empty() {
                            "（未填写错误写法）"
                        } else {
                            entry.wrong.as_str()
                        };
                        let title = format!("{wrong} → {}", entry.suggestion);
                        let stat = self.metrics.get(&entry.id);
                        let mut detail =
                            format!("{} · {} · {}", entry.id, entry.group, entry.level.label());
                        if stat.decisions() > 0 {
                            detail.push_str(&format!(
                                " · {} 次采纳 / {} 次忽略",
                                stat.accepted, stat.ignored
                            ));
                        }
                        if stat.is_underperforming() {
                            detail.push_str(" · 建议停用");
                        }
                        let label = egui::RichText::new(&title)
                            .strong()
                            .color(if entry.enabled {
                                theme::text()
                            } else {
                                theme::text_muted()
                            });
                        // 标题左对齐，紧跟复选框；悬停看完整写法与统计。
                        ui.allocate_ui_with_layout(
                            egui::vec2(title_width, 26.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(title_width);
                                ui.add(egui::Label::new(label).truncate())
                                    .on_hover_text(format!("{title}\n{detail}"));
                            },
                        );

                        if show_group {
                            ui.add_sized([64.0, 26.0], egui::Label::new(&entry.group).truncate())
                                .on_hover_text(&entry.group);
                        }
                        ui.add_sized(
                            [42.0, 26.0],
                            egui::Label::new(
                                egui::RichText::new(entry.level.label())
                                    .color(level_color(entry.level)),
                            ),
                        );
                        ui.add_sized(
                            [72.0, 26.0],
                            egui::Label::new(
                                egui::RichText::new(&entry.id).color(theme::text_muted()),
                            ),
                        );
                    });
                },
            );
            theme::smartisan::index_row(ui.painter(), row.response.rect, selected);
            if row.response.clicked() {
                select = Some(entry.id.clone());
            }
            if !theme::smartisan::active() {
                ui.add_space(2.0);
            }
        }

        if shown == 0 {
            ui.weak("没有符合筛选条件的词条。");
        }
        if let Some((id, enabled)) = toggle {
            self.set_proofread_enabled(&[id], enabled);
        }
        if let Some(id) = select {
            self.proofread_page.selected = Some(id);
            self.proofread_page.editor_scroll_to_top = true;
        }
    }

    fn proofread_editor_ui(
        &mut self,
        ui: &mut egui::Ui,
        lexicon: &proofread::Lexicon,
        visible_entries: &[&Entry],
    ) {
        let Some(id) = self.proofread_page.selected.clone() else {
            ui.weak(if visible_entries.is_empty() {
                "没有符合筛选条件的词条。请调整筛选，或新建词条。"
            } else {
                "在左侧选一条词条进行编辑，或点右上角「新建词条」。"
            });
            return;
        };
        let Some(entry) = lexicon.entries.iter().find(|entry| entry.id == id) else {
            self.proofread_page.selected = None;
            return;
        };
        let builtin = entry.is_builtin();
        let next_after_delete = visible_entries
            .iter()
            .position(|item| item.id == id)
            .and_then(|index| {
                visible_entries.get(index + 1).or_else(|| {
                    index
                        .checked_sub(1)
                        .and_then(|previous| visible_entries.get(previous))
                })
            })
            .map(|entry| entry.id.clone());
        let mut deleted = false;

        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.heading(if entry.wrong.is_empty() {
                    "新建词条".to_string()
                } else {
                    format!("{} → {}", entry.wrong, entry.suggestion)
                });
                ui.weak(&id);
                if builtin {
                    theme::chip(ui, "内置", theme::info(), theme::surface_sunk());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if builtin {
                        let changed = self.config.proofread.override_for(&id).is_some();
                        if ui
                            .add_enabled(
                                changed,
                                theme::icon_text_button(theme::Icon::RotateCcw, "恢复默认"),
                            )
                            .on_hover_text("丢弃对这条内置词条的全部改动")
                            .clicked()
                        {
                            self.config.proofread.clear_override(&id);
                        }
                    } else if theme::danger_icon_button(ui, theme::Icon::Trash, "删除本条")
                        .clicked()
                    {
                        self.config.proofread.custom.retain(|rule| rule.id != id);
                        self.proofread_page.selected = next_after_delete.clone();
                        self.proofread_page.editor_scroll_to_top = true;
                        deleted = true;
                    }
                });
            });
            if !deleted {
                ui.separator();
                if builtin {
                    self.proofread_builtin_fields_ui(ui, entry);
                } else {
                    self.proofread_custom_fields_ui(ui, &id);
                }
            }
        });

        if deleted {
            return;
        }
        ui.add_space(4.0);
        self.proofread_sample_ui(ui, entry);
    }

    /// 内置条目：错误写法与分组是种子的一部分，不给改——改了就等于换了一条
    /// 规则，那该新建而不是改内置。可改的是级别、建议写法、命中条件和说明。
    fn proofread_builtin_fields_ui(&mut self, ui: &mut egui::Ui, entry: &Entry) {
        let id = entry.id.clone();
        let default = proofread::builtin_entry(&id);

        ui.columns(2, |columns| {
            columns[0].horizontal(|ui| {
                ui.label("错误写法");
                ui.weak(&entry.wrong);
            });
            columns[1].horizontal(|ui| {
                ui.label("分组");
                ui.weak(&entry.group);
            });
        });

        ui.columns(2, |columns| {
            columns[0].horizontal(|ui| {
                ui.label("级别");
                let mut level = entry.level;
                egui::ComboBox::from_id_salt(("proofread_level_edit", &id))
                    .selected_text(level.label())
                    .show_ui(ui, |ui| {
                        for (label, hint) in LEVELS {
                            let value = match label {
                                "必错" => Level::MustFix,
                                "疑似" => Level::Suspect,
                                _ => Level::Hint,
                            };
                            ui.selectable_value(&mut level, value, label)
                                .on_hover_text(hint);
                        }
                    });
                if level != entry.level {
                    let same_as_default = default.is_some_and(|entry| entry.level == level);
                    let patch = self.config.proofread.override_mut(&id);
                    patch.level = (!same_as_default).then(|| level.label().to_string());
                    self.config.proofread.prune();
                }
            });

            columns[1].horizontal(|ui| {
                ui.label("建议写法");
                let mut suggestion = entry.suggestion.clone();
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut suggestion)
                            .desired_width(ui.available_width()),
                    )
                    .changed()
                {
                    let same = default.is_some_and(|entry| entry.suggestion == suggestion);
                    let patch = self.config.proofread.override_mut(&id);
                    patch.suggestion = (!same).then(|| suggestion.clone());
                    self.config.proofread.prune();
                }
            });
        });

        // 命中条件仍占整行，长正则和前后文词组需要足够的输入宽度。
        let current = entry.condition_text.clone();
        if let Some(next) = condition_editor_ui(ui, &id, &current) {
            let same = proofread::builtin_condition_text(&id).is_some_and(|text| text == next);
            let patch = self.config.proofread.override_mut(&id);
            patch.condition = (!same).then_some(next);
            self.config.proofread.prune();
        }

        let mut note = entry.note.clone();
        ui.horizontal(|ui| {
            ui.label("说明");
            if ui
                .add(egui::TextEdit::singleline(&mut note).desired_width(ui.available_width()))
                .changed()
            {
                let same = default.is_some_and(|entry| entry.note == note);
                let patch = self.config.proofread.override_mut(&id);
                patch.note = (!same).then(|| note.clone());
                self.config.proofread.prune();
            }
        });

        if !entry.is_replaceable() {
            ui.weak("这条不提供一键替换：只有「必错 + 非正则 + 建议写法是纯词」才会替换正文。");
        }
    }

    /// 自建条目：所有字段都能改，直接写本体。
    fn proofread_custom_fields_ui(&mut self, ui: &mut egui::Ui, id: &str) {
        let Some(index) = self
            .config
            .proofread
            .custom
            .iter()
            .position(|rule| rule.id == id)
        else {
            return;
        };

        // 命中条件要单独取出来编辑，避免同时可变借用 rule 和 self。
        let current = self.config.proofread.custom[index].condition.clone();
        let focus_new = self.proofread_page.focus_new_rule.take().as_deref() == Some(id);
        let rule = &mut self.config.proofread.custom[index];
        ui.columns(2, |columns| {
            columns[0].horizontal(|ui| {
                ui.label("错误写法");
                let response = ui.add(
                    egui::TextEdit::singleline(&mut rule.wrong)
                        .hint_text("要挑出来的写法")
                        .desired_width(ui.available_width()),
                );
                if focus_new {
                    response.request_focus();
                }
            });
            columns[1].horizontal(|ui| {
                ui.label("建议写法");
                ui.add(
                    egui::TextEdit::singleline(&mut rule.suggestion)
                        .desired_width(ui.available_width()),
                );
            });
        });
        ui.columns(2, |columns| {
            columns[0].horizontal(|ui| {
                ui.label("级别");
                egui::ComboBox::from_id_salt(("proofread_custom_level", id))
                    .selected_text(rule.level.clone())
                    .show_ui(ui, |ui| {
                        for (label, hint) in LEVELS {
                            ui.selectable_value(&mut rule.level, label.to_string(), label)
                                .on_hover_text(hint);
                        }
                    });
            });
            columns[1].horizontal(|ui| {
                ui.label("分组");
                ui.add(
                    egui::TextEdit::singleline(&mut rule.group).desired_width(ui.available_width()),
                );
            });
        });
        if let Some(next) = condition_editor_ui(ui, id, &current) {
            self.config.proofread.custom[index].condition = next;
        }
        ui.horizontal(|ui| {
            ui.label("说明");
            ui.add(
                egui::TextEdit::singleline(&mut self.config.proofread.custom[index].note)
                    .desired_width(ui.available_width()),
            );
        });
    }

    /// 规则试验区：粘一段话，立刻看这条规则命中在哪儿。
    ///
    /// 没有这个，用户写完规则不知道对不对，也就不会写第二条。默认样本从词库里
    /// 借不到，就用条目自身的错误写法拼一句，至少能验证"能不能命中"。
    fn proofread_sample_ui(&mut self, ui: &mut egui::Ui, entry: &Entry) {
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("试一试").strong());
                ui.weak("粘一段正文，看这条规则会不会命中、命中在哪里");
            });
            ui.add(
                egui::TextEdit::multiline(&mut self.proofread_page.sample)
                    .hint_text("在这里粘贴或输入一段公文正文")
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            );

            let sample = self.proofread_page.sample.clone();
            if sample.trim().is_empty() {
                return;
            }
            // 只用当前这一条规则去扫，结果才对得上号。
            let single = proofread::Lexicon::from_entries(
                vec![Entry {
                    enabled: true,
                    ..entry.clone()
                }],
                Vec::new(),
            );
            let notes = single.check(&sample);
            if notes.is_empty() {
                ui.colored_label(theme::text_muted(), "这段文字没有命中本条规则。");
                return;
            }
            ui.colored_label(theme::success(), format!("命中 {} 处：", notes.len()));
            for note in notes {
                ui.horizontal_wrapped(|ui| {
                    ui.weak(format!("第 {} 字节：", note.span.start));
                    ui.colored_label(theme::danger(), &sample[note.span.clone()]);
                    if let Some(replacement) = &note.replacement {
                        ui.weak(format!("→ 可替换为 {replacement}"));
                    }
                });
            }
        });
    }
}

/// 仅调整管理页的显示顺序：最近自建的词条在最上方，内置词条保持原顺序。
fn proofread_visible_entries<'a>(
    lexicon: &'a proofread::Lexicon,
    page: &ProofreadPageState,
) -> Vec<&'a Entry> {
    let filter = page.filter.trim().to_lowercase();
    let matches = |entry: &Entry| {
        (page.group.is_empty() || entry.group == page.group)
            && page.level.is_none_or(|level| entry.level == level)
            && (filter.is_empty()
                || format!(
                    "{} {} {} {}",
                    entry.id, entry.wrong, entry.suggestion, entry.note
                )
                .to_lowercase()
                .contains(&filter))
    };
    let mut visible: Vec<&Entry> = lexicon
        .entries
        .iter()
        .rev()
        .filter(|entry| !entry.is_builtin() && matches(entry))
        .collect();
    visible.extend(
        lexicon
            .entries
            .iter()
            .filter(|entry| entry.is_builtin() && matches(entry)),
    );
    visible
}

/// 命中条件编辑器：下拉选形态 + 文本框填参数。返回 `Some` 表示这一帧被改过。
///
/// 正则当场试编译，错了立刻红字——不能等到校对时才发现规则从来没生效过。
fn condition_editor_ui(ui: &mut egui::Ui, id: &str, current: &str) -> Option<String> {
    let (kind, rest) = split_condition(current);
    let mut kind = kind.to_string();
    let mut rest = rest.to_string();
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.label("命中条件");
        egui::ComboBox::from_id_salt(("proofread_condition_kind", id))
            .selected_text(&kind)
            .show_ui(ui, |ui| {
                for (label, hint) in CONDITION_KINDS {
                    if ui
                        .selectable_label(kind == label, label)
                        .on_hover_text(hint)
                        .clicked()
                    {
                        kind = label.to_string();
                        changed = true;
                    }
                }
            });
        if kind != "总是" {
            let hint = if kind == "正则" {
                "Rust 正则，不支持环视 (?=…)"
            } else {
                "多个词用 | 分隔"
            };
            if ui
                .add(
                    egui::TextEdit::singleline(&mut rest)
                        .hint_text(hint)
                        .desired_width(ui.available_width().min(300.0)),
                )
                .changed()
            {
                changed = true;
            }
        }
    });

    let composed = if kind == "总是" {
        "总是".to_string()
    } else {
        format!("{kind}:{rest}")
    };

    // 试编译：合法就绿字回显最终写法，不合法就红字说明。
    match crate::proofread::Condition::parse(&composed) {
        Ok(_) => {
            ui.weak(format!("当前条件：{composed}"));
        }
        Err(error) => {
            theme::notice(
                ui,
                theme::Icon::TriangleAlert,
                theme::danger(),
                theme::danger_soft(),
                error,
            );
            // 不合法就不往外报改动，免得把坏规则写进配置。
            return None;
        }
    }

    changed.then_some(composed)
}

/// 把 `后接:目前|今天` 拆成 (`后接`, `目前|今天`)。
fn split_condition(value: &str) -> (&str, &str) {
    let value = value.trim();
    if value == "总是" || value.is_empty() {
        return ("总是", "");
    }
    match value.split_once(':').or_else(|| value.split_once('：')) {
        Some((head, rest)) => (head.trim(), rest),
        None => ("总是", ""),
    }
}

fn level_color(level: Level) -> egui::Color32 {
    match level {
        Level::MustFix => theme::danger(),
        Level::Suspect => theme::warn(),
        Level::Hint => theme::text_muted(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::import_flow::{WorkspaceGuard, drive_import_test};
    use crate::export::pipeline::archive7z::encode_archive_memory;
    use crate::models::ProofreadConfig;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[test]
    fn newest_custom_rule_is_first_in_management_list() {
        let mut config = ProofreadConfig::default();
        for id in ["USR-001", "USR-002"] {
            config.custom.push(ProofreadRule {
                id: id.into(),
                level: "疑似".into(),
                condition: "总是".into(),
                ..Default::default()
            });
        }
        let lexicon = proofread::Lexicon::resolved_shared(&config);
        let page = ProofreadPageState::default();
        let visible = proofread_visible_entries(&lexicon, &page);
        assert_eq!(visible[0].id, "USR-002");
        assert_eq!(visible[1].id, "USR-001");
        assert!(visible[2].is_builtin());
    }

    struct TestDirGuard;
    impl Drop for TestDirGuard {
        fn drop(&mut self) {
            crate::storage::set_test_config_dir(None);
        }
    }

    fn rule_with_wrong(wrong: &str) -> ProofreadRule {
        ProofreadRule {
            id: format!("USR-IMP-{wrong}"),
            wrong: wrong.into(),
            suggestion: "正确写法".into(),
            level: "必错".into(),
            condition: "总是".into(),
            group: "自定义".into(),
            enabled: true,
            ..Default::default()
        }
    }

    fn sample_xlsx_bytes(wrong: &str) -> Vec<u8> {
        let mut config = ProofreadConfig::default();
        config.custom.push(rule_with_wrong(wrong));
        crate::proofread_xlsx::to_xlsx_bytes(&config).expect("生成测试 xlsx")
    }

    fn bytes_source(label: &str, bytes: Vec<u8>) -> ImportSource {
        ImportSource::Bytes {
            label: label.into(),
            bytes: Arc::from(bytes),
        }
    }

    fn app_with_temp_config(dir: &tempfile::TempDir) -> GongwenApp {
        crate::storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        crate::app::management_samples::fixture()
    }

    #[test]
    fn proofread_import_only_replaces_config_after_disk_save_succeeds() {
        let dir = tempfile::tempdir().expect("临时目录");
        crate::storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        let _guard = TestDirGuard;

        let mut app = crate::app::management_samples::fixture();
        let before = app.config.proofread.clone();
        // 把配置目录指向一个普通文件，storage::save 必然失败。
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, b"not a dir").unwrap();
        crate::storage::set_test_config_dir(Some(blocker));

        let err = app
            .apply_proofread_xlsx_result(vec![rule_with_wrong("导入甲")], Vec::new())
            .expect_err("落盘失败应返回 Err");
        assert_eq!(
            serde_json::to_value(&app.config.proofread).unwrap(),
            serde_json::to_value(&before).unwrap(),
            "落盘失败时内存词表不得改变"
        );
        assert!(err.contains("保存未成功"), "{err}");
        assert!(!err.contains("校对词表已导入"), "{err}");

        // 恢复正常目录后落盘成功，内存配置才更新并给出成功提示。
        crate::storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        let ok = app
            .apply_proofread_xlsx_result(vec![rule_with_wrong("导入甲")], Vec::new())
            .expect("落盘成功应返回 Ok");
        assert!(
            app.config
                .proofread
                .custom
                .iter()
                .any(|r| r.wrong == "导入甲"),
            "落盘成功后内存词表应包含新规则"
        );
        assert!(ok.contains("校对词表已导入"), "{ok}");
    }

    #[test]
    fn proofread_session_imports_plain_xlsx_without_password_prompt() {
        let dir = tempfile::tempdir().expect("临时目录");
        let mut app = app_with_temp_config(&dir);
        let _guard = TestDirGuard;

        app.start_proofread_xlsx_import(
            egui::Context::default(),
            vec![bytes_source(
                "明文词表.xlsx",
                sample_xlsx_bytes("明文导入词"),
            )],
        );
        let prompted = AtomicBool::new(false);
        drive_import_test(&mut app, 15000, |_| {
            prompted.store(true, Ordering::SeqCst);
            None
        });

        assert!(!prompted.load(Ordering::SeqCst), "明文 xlsx 不应弹密码框");
        assert!(app.inbound_password.is_none());
        assert!(
            app.config
                .proofread
                .custom
                .iter()
                .any(|r| r.wrong == "明文导入词"),
            "明文 xlsx 应合并进词表，status={}",
            app.status
        );
        assert!(app.status.contains("校对词表已导入"), "{}", app.status);
    }

    #[test]
    fn proofread_session_imports_encrypted_7z_and_native_office_xlsx() {
        const PW: &str = "Proofread!2026";
        let dir = tempfile::tempdir().expect("临时目录");
        let mut app = app_with_temp_config(&dir);
        let _guard = TestDirGuard;
        let xlsx = sample_xlsx_bytes("加密导入词");

        // 1) 密码 7z 包：先试候选密码，再弹一次密码框输入正确密码。
        let archive_7z =
            encode_archive_memory(vec![("公文助手校对词表.xlsx".to_owned(), xlsx.clone())], PW)
                .expect("生成密码 7z");
        app.start_proofread_xlsx_import(
            egui::Context::default(),
            vec![bytes_source("加密词表.7z", archive_7z)],
        );
        drive_import_test(&mut app, 15000, |_| Some(PW.to_owned()));
        assert!(app.inbound_password.is_none());
        assert!(
            app.config
                .proofread
                .custom
                .iter()
                .any(|r| r.wrong == "加密导入词"),
            "密码 7z 应回导成功，status={}",
            app.status
        );
        assert!(app.status.contains("校对词表已导入"), "{}", app.status);

        // 2) 本软件原生加密导出（encode_entry 对 .xlsx 走 Office Agile）：候选/弹框密码正确即可解。
        let (_, office_enc) = crate::export::pipeline::seal::encode_entry(
            std::path::Path::new("公文助手校对词表.xlsx"),
            &xlsx,
            PW,
        )
        .expect("生成原生加密 xlsx");
        app.start_proofread_xlsx_import(
            egui::Context::default(),
            vec![bytes_source("公文助手校对词表.xlsx", office_enc)],
        );
        drive_import_test(&mut app, 15000, |_| Some(PW.to_owned()));
        assert!(app.inbound_password.is_none());
        assert!(app.status.contains("校对词表已导入"), "{}", app.status);
    }

    #[test]
    fn proofread_session_wrong_password_retries_with_notice_then_succeeds() {
        const PW: &str = "RightPw!789";
        let dir = tempfile::tempdir().expect("临时目录");
        let mut app = app_with_temp_config(&dir);
        let _guard = TestDirGuard;

        let archive_7z = encode_archive_memory(
            vec![("词表.xlsx".to_owned(), sample_xlsx_bytes("重试导入词"))],
            PW,
        )
        .unwrap();
        app.start_proofread_xlsx_import(
            egui::Context::default(),
            vec![bytes_source("加密词表.7z", archive_7z)],
        );

        let ctx = egui::Context::default();
        let wait_prompt = |app: &mut GongwenApp| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while app.inbound_password.is_none() && std::time::Instant::now() < deadline {
                app.poll_import_sessions(&ctx);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(app.inbound_password.is_some(), "应弹出密码框");
        };

        wait_prompt(&mut app);
        {
            let prompt = app.inbound_password.as_ref().unwrap();
            assert!(prompt.password.is_empty(), "首次密码框不应预填");
            assert!(prompt.notice.is_none(), "首次弹框无错误提示");
        }
        let prompt = app.inbound_password.take().unwrap();
        (prompt.on_submit)(&mut app, "wrong-password".to_owned());

        wait_prompt(&mut app);
        {
            let prompt = app.inbound_password.as_ref().unwrap();
            assert_eq!(prompt.notice.as_deref(), Some("密码不正确，请重试。"));
            assert!(prompt.password.is_empty(), "重试框不得预填错误密码");
        }
        let prompt = app.inbound_password.take().unwrap();
        (prompt.on_submit)(&mut app, PW.to_owned());

        drive_import_test(&mut app, 15000, |_| None);
        assert!(app.inbound_password.is_none(), "成功后不应残留密码框");
        assert!(
            app.config
                .proofread
                .custom
                .iter()
                .any(|r| r.wrong == "重试导入词")
        );
        assert!(app.status.contains("校对词表已导入"), "{}", app.status);
    }

    /// 打一份未加密 7z：容器本身无需密码，可单独验证「内容不符绝不弹密码框」。
    fn encode_plain_7z(entries: Vec<(String, Vec<u8>)>) -> Vec<u8> {
        use sevenz_rust2::{ArchiveEntry, ArchiveWriter};
        let mut writer = ArchiveWriter::new(std::io::Cursor::new(Vec::new())).unwrap();
        writer.set_encrypt_header(false);
        for (name, bytes) in entries {
            writer
                .push_archive_entry::<&[u8]>(ArchiveEntry::new_file(&name), Some(bytes.as_slice()))
                .unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn proofread_session_bad_archive_xlsx_count_is_business_error_without_prompt() {
        let dir = tempfile::tempdir().expect("临时目录");
        let mut app = app_with_temp_config(&dir);
        let _guard = TestDirGuard;

        let no_xlsx = encode_plain_7z(vec![("说明.txt".to_owned(), b"no workbook".to_vec())]);
        let two_xlsx = encode_plain_7z(vec![
            ("a.xlsx".to_owned(), sample_xlsx_bytes("甲")),
            ("b.xlsx".to_owned(), sample_xlsx_bytes("乙")),
        ]);

        for (label, bytes) in [("无词表.7z", no_xlsx), ("双词表.7z", two_xlsx)] {
            app.start_proofread_xlsx_import(
                egui::Context::default(),
                vec![bytes_source(label, bytes)],
            );
            let prompt_calls = Arc::new(AtomicUsize::new(0));
            let calls_clone = Arc::clone(&prompt_calls);
            drive_import_test(&mut app, 15000, move |_| {
                calls_clone.fetch_add(1, Ordering::SeqCst);
                None
            });
            assert_eq!(
                prompt_calls.load(Ordering::SeqCst),
                0,
                "包内 xlsx 数量不符属于内容错，不应弹密码框"
            );
            assert!(app.inbound_password.is_none());
            assert!(app.status.contains("失败 1 项"), "{}", app.status);
            assert!(
                app.status.contains("应恰好有一份 .xlsx"),
                "status 应含失败原因：{}",
                app.status
            );
        }
        assert!(!app.config.proofread.custom.iter().any(|r| r.wrong == "甲"));
    }

    #[test]
    fn proofread_session_workspace_slot_mismatch_drops_late_result() {
        let dir = tempfile::tempdir().expect("临时目录");
        let mut app = app_with_temp_config(&dir);
        let _guard = TestDirGuard;
        let before = serde_json::to_value(&app.config.proofread).unwrap();

        let mut wrong_guard = WorkspaceGuard::capture();
        wrong_guard.slot = match wrong_guard.slot {
            crate::storage::DataSlot::Real => crate::storage::DataSlot::Decoy,
            crate::storage::DataSlot::Decoy => crate::storage::DataSlot::Real,
        };
        let called = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&called);
        let session = ImportSession::with_guard(
            wrong_guard,
            egui::Context::default(),
            "导入校对词表",
            vec![bytes_source("明文词表.xlsx", sample_xlsx_bytes("迟到词"))],
            InboundBudget::workbook(),
            CredentialPolicy::default(),
            |payload| {
                let bytes = payload
                    .body
                    .into_raw()
                    .ok_or_else(|| ImportFailure::Business("预期原始 xlsx".into()))?;
                crate::proofread_xlsx::parse_bytes(&bytes)
                    .map_err(|e| ImportFailure::Business(format!("{e:#}")))
            },
            move |app, (rules, warnings), _| {
                flag.store(true, Ordering::SeqCst);
                app.apply_proofread_xlsx_result(rules, warnings)
            },
        );
        app.start_import_session(session);
        drive_import_test(&mut app, 15000, |_| None);

        assert!(!called.load(Ordering::SeqCst), "切槽后不得执行写入回调");
        assert_eq!(
            serde_json::to_value(&app.config.proofread).unwrap(),
            before,
            "切槽后迟到结果不得写入配置"
        );
        assert!(app.status.contains("工作区已切换或锁定"), "{}", app.status);
    }
}
