//! 知识库页：文档列表（筛选、排序、批量删除、改标题）、导入（外部文档 / 库内稿件）、
//! 建立与重建索引、检索与问答。导入只存正文，索引另点按钮建立，两步分开。从 app.rs 拆出以控制体积；通过 `GongwenApp` 上的 `pub(crate)` 字段
//! 与方法读写状态。

use crate::app::widgets::{centered_cell_text, centered_header, short_date};
use crate::app::{GongwenApp, KnowledgeMode};
use crate::knowledge::KnowledgeDocRow;
use crate::modal::{self, Dismiss};
use crate::models::TemplateKind;
use crate::qa;
use crate::theme;
use eframe::egui;
use egui_extras::{Column, TableBuilder};
use std::collections::HashSet;

/// 知识库页入口。
pub(crate) fn knowledge_ui(app: &mut GongwenApp, ui: &mut egui::Ui) {
    // 库都打不开时只报错，不显示"点右上角导入"的空状态——那会引导用户去点
    // 一个必然失败的按钮。与稿件管理页的处置一致。
    if app.knowledge_store.is_none() {
        ui.colored_label(
            theme::warn(),
            app.knowledge_error
                .clone()
                .unwrap_or_else(|| "资料库不可用。".to_string()),
        );
        return;
    }
    app.knowledge_backfill_local_index();
    if app.knowledge_dirty {
        app.refresh_knowledge();
    }
    ui.horizontal_wrapped(|ui| {
        ui.heading("资料库");
        if app.wiki.has_run() {
            let label = if app.wiki.busy() {
                "AI 工作状态 · 运行中"
            } else {
                "AI 工作状态"
            };
            if ui
                .selectable_label(app.wiki.rail_job_visible(), label)
                .clicked()
            {
                app.wiki.toggle_job();
            }
        }
    });
    crate::wiki_ui::source_rail(app, ui);
    toolbar(app, ui);
    ui.add_space(6.0);
    kind_filter_bar(app, ui);
    ui.add_space(6.0);
    index_status(app, ui);

    if let Some(error) = app.knowledge_error.clone() {
        ui.horizontal(|ui| {
            ui.colored_label(theme::warn(), error);
            if ui.small_button("知道了").clicked() {
                app.knowledge_error = None;
            }
        });
        ui.add_space(4.0);
    }
    // 换过 embedding 模型后旧文档会静默退出向量召回，必须显式提醒重建。
    if let Some(hint) = app.knowledge_embed_model_mismatch() {
        ui.colored_label(theme::warn(), hint);
        ui.add_space(4.0);
    }
    if !app.wiki.rail_job_visible()
        && let Some(error) = &app.wiki.write_error
    {
        ui.colored_label(theme::warn(), error);
    }
    wiki_new_doc_tip_strip(app, ui);

    // 文档与检索问答分两个子页签，各占满整页高度：放在一页里时列表只分到
    // 下半截，文档一多就只能在一条窄缝里滚。
    page_tabs(app, ui);
    ui.add_space(6.0);
    match app.knowledge_list.tab {
        KnowledgeTab::Docs => doc_tab(app, ui),
        KnowledgeTab::Search => search_panel(app, ui),
    }
    import_dialog(app, ui);
    delete_confirm(app, ui);
    rename_dialog(app, ui);
    local_original_window(ui.ctx());
}

/// 新资料关联提示：新入库的资料在维基检索里有命中时，给一条「按新资料更新」
/// 入口（dismiss 后不再提示；圈选整编见列表上方的「圈选整编」）。
fn wiki_new_doc_tip_strip(app: &mut GongwenApp, ui: &mut egui::Ui) {
    let Some(tip) = app.wiki_new_doc_tip.clone() else {
        return;
    };
    ui.horizontal(|ui| {
        let pages = tip
            .hits
            .iter()
            .map(|(_, title)| title.as_str())
            .collect::<Vec<_>>()
            .join("、");
        ui.weak(format!(
            "新资料《{}》可能关联维基页：{pages}",
            tip.doc_title
        ));
        if ui
            .add(theme::icon_text_button(
                theme::Icon::Sparkles,
                "按新资料更新",
            ))
            .on_hover_text("发起维基页面更新：AI 读这篇资料，对关联页出 diff 提案，审核后才写库")
            .clicked()
            && app.start_wiki_update(tip.hits.clone(), Some(tip.doc_id))
        {
            app.wiki_new_doc_tip = None;
            app.knowledge_dirty = true;
        }
        if ui.small_button("知道了").clicked() {
            app.wiki_new_doc_tip = None;
            app.knowledge_dirty = true;
        }
    });
    ui.add_space(4.0);
}

/// 在资料表上方确认圈选范围，作业开始后留在资料库查看活动。
fn wiki_circle_scope(app: &mut GongwenApp, ui: &mut egui::Ui) {
    let Some(state) = app.wiki_circle.as_mut() else {
        return;
    };
    let mut start = false;
    let mut close = false;
    ui.group(|ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong("整编范围");
            egui::ComboBox::from_id_salt("wiki_circle_category")
                .selected_text(
                    state
                        .options
                        .iter()
                        .find(|(id, _)| Some(*id) == state.category)
                        .map_or("选择分类", |(_, title)| title.as_str()),
                )
                .show_ui(ui, |ui| {
                    for (id, title) in &state.options {
                        ui.selectable_value(&mut state.category, Some(*id), title);
                    }
                });
            ui.weak(format!("已选 {} 篇", state.docs.len()))
                .on_hover_text(
                    state
                        .docs
                        .iter()
                        .map(|(_, title)| title.as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            start = ui
                .add_enabled(
                    state.category.is_some() && !app.wiki.busy(),
                    theme::icon_text_button(theme::Icon::Sparkles, "发起整编"),
                )
                .clicked();
            close = ui.button("取消").clicked();
        });
        if state.options.is_empty() {
            ui.weak("请先在知识库建立分类。");
        }
        if let Some(error) = &state.error {
            ui.colored_label(theme::warn(), error);
        }
    });
    if close {
        app.wiki_circle = None;
    } else if start {
        let category = state.category;
        let docs = state.docs.iter().map(|(id, _)| *id).collect();
        if let Some(node) = category
            && app.start_wiki_write(node, docs)
        {
            app.wiki_circle = None;
            ui.ctx().request_repaint();
        }
    }
}

/// 知识库页的子页签。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum KnowledgeTab {
    #[default]
    Docs,
    Search,
}

/// 文档列表的排序方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DocSort {
    #[default]
    UpdatedDesc,
    Title,
    ChunksDesc,
}

impl DocSort {
    const ALL: [Self; 3] = [Self::UpdatedDesc, Self::Title, Self::ChunksDesc];

    fn label(self) -> &'static str {
        match self {
            Self::UpdatedDesc => "最近更新",
            Self::Title => "标题",
            Self::ChunksDesc => "块数最多",
        }
    }
}

/// 知识库页的界面状态：子页签、文档列表的筛选 / 排序 / 勾选、改标题框。
#[derive(Debug, Default)]
pub(crate) struct KnowledgeListState {
    pub(crate) tab: KnowledgeTab,
    /// 标题 / 来源路径筛选词，只在内存里过滤列表，不走检索。
    pub(crate) filter: String,
    pub(crate) sort: DocSort,
    pub(crate) only_unindexed: bool,
    wiki_filter: Option<bool>,
    /// 勾选的文档 id。批量操作只作用于其中当前列出的那些。
    pub(crate) selected: HashSet<i64>,
    /// 正在改标题的文档：(id, 编辑中的标题)。
    pub(crate) rename: Option<(i64, String)>,
}

fn page_tabs(app: &mut GongwenApp, ui: &mut egui::Ui) {
    let count = app.knowledge_docs.len();
    ui.horizontal(|ui| {
        let tab = &mut app.knowledge_list.tab;
        ui.selectable_value(tab, KnowledgeTab::Docs, format!("文档（{count}）"));
        ui.selectable_value(tab, KnowledgeTab::Search, "检索 / 问答");
    });
}

fn toolbar(app: &mut GongwenApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.weak(format!(
            "{} 篇 · {} 个向量切块",
            app.knowledge_docs.len(),
            app.knowledge_chunk_count
        ));
        if let Some(elapsed) = app.knowledge_retrieval_elapsed {
            ui.weak(format!("· 最近一次检索 {:.1} 秒", elapsed.as_secs_f64()));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let busy = app.knowledge_busy;
            if ui
                .add_enabled(
                    !busy,
                    theme::icon_text_button(theme::Icon::FileUp, "导入文档"),
                )
                .on_hover_text(
                    "选择本机公文加入资料库：Markdown、Word（.docx/.doc）、WPS（.wps）、PDF（电子版）等；扫描版 PDF 无法导入",
                )
                .clicked()
            {
                app.knowledge_pick_documents();
            }
            // 右到左布局，先加的靠右：「建立索引」紧挨「导入文档」，顺着操作次序。
            let pending = app.knowledge_unindexed;
            let label = if pending > 0 {
                format!("建立向量索引（{pending}）")
            } else {
                "建立向量索引".to_string()
            };
            if ui
                .add_enabled(
                    !busy && pending > 0,
                    theme::icon_text_button(theme::Icon::Database, &label),
                )
                .on_hover_text("为已导入、还没建立索引的文档切块、嵌入；建好索引才能被检索与问答用到")
                .clicked()
            {
                app.knowledge_build_index();
            }
            if ui
                .add_enabled(
                    !busy && !app.knowledge_docs.is_empty(),
                    theme::icon_text_button(theme::Icon::Refresh, "重建向量索引"),
                )
                .on_hover_text("对库内全部文档重新切块、嵌入（更换 embedding 模型后用）")
                .clicked()
            {
                app.knowledge_rebuild_all();
            }
        });
    });
}

fn kind_filter_bar(app: &mut GongwenApp, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        ui.weak("文种：");
        let mut chosen: Option<Option<TemplateKind>> = None;
        let current = app.knowledge_filter_kind;
        if ui.selectable_label(current.is_none(), "全部").clicked() {
            chosen = Some(None);
        }
        for kind in TemplateKind::ALL {
            if ui
                .selectable_label(current == Some(kind), kind.label())
                .clicked()
            {
                chosen = Some(Some(kind));
            }
        }
        if let Some(kind) = chosen {
            app.knowledge_filter_kind = kind;
            app.knowledge_dirty = true;
            app.knowledge_local_results.clear();
            app.knowledge_test_results.clear();
            app.knowledge_search_warnings.clear();
        }
    });
}

fn index_status(app: &mut GongwenApp, ui: &mut egui::Ui) {
    if let Some((done, total, title)) = &app.knowledge_index_progress {
        ui.horizontal(|ui| {
            theme::spinner(ui, 14.0, theme::accent());
            let text = if title.is_empty() {
                format!("{}… {done}/{total}", app.knowledge_progress_verb)
            } else {
                format!(
                    "{}… {done}/{total}　《{title}》",
                    app.knowledge_progress_verb
                )
            };
            ui.label(text);
        });
        let fraction = if *total == 0 {
            0.0
        } else {
            *done as f32 / *total as f32
        };
        ui.add(egui::ProgressBar::new(fraction).desired_width(ui.available_width()));
    } else if let Some(result) = app.knowledge_index_result.clone() {
        // 结果摘要可关闭，否则会一直挂在页面上。
        ui.horizontal(|ui| {
            ui.weak(result);
            if ui.small_button("知道了").clicked() {
                app.knowledge_index_result = None;
            }
        });
    }
}

fn doc_tab(app: &mut GongwenApp, ui: &mut egui::Ui) {
    if app.knowledge_docs.is_empty() {
        theme::card().show(ui, |ui| {
            ui.weak("资料库还是空的。点右上角「导入文档」选本机公文（Word、PDF 电子版、Markdown 等），或到「稿件管理」勾选稿件后用工具栏的「导入到资料库」；导入后再点「建立索引」，就能检索与问答了。");
        });
        return;
    }
    ui.horizontal(|ui| {
        ui.selectable_value(&mut app.knowledge_list.wiki_filter, None, "全部");
        ui.selectable_value(&mut app.knowledge_list.wiki_filter, Some(false), "未整编");
        ui.selectable_value(
            &mut app.knowledge_list.wiki_filter,
            Some(true),
            "已用于维基",
        );
    });
    let visible = visible_docs(
        &app.knowledge_docs,
        &app.knowledge_list,
        &app.wiki_doc_status,
    );
    let visible_ids: Vec<i64> = visible.iter().map(|&i| app.knowledge_docs[i].id).collect();
    doc_list_bar(app, ui, &visible_ids);
    wiki_circle_scope(app, ui);
    ui.add_space(4.0);
    if visible.is_empty() {
        ui.add_space(8.0);
        ui.weak("没有符合筛选条件的文档。");
        return;
    }
    match doc_table(app, ui, &visible, &visible_ids) {
        Some(DocAction::Preview(id)) => app.knowledge_open_preview(id),
        Some(DocAction::Rename(id, title)) => app.knowledge_list.rename = Some((id, title)),
        Some(DocAction::Delete(id)) => app.knowledge_delete_confirm = Some(vec![id]),
        Some(DocAction::Wiki(uuid)) => {
            crate::wiki_ui::open_wiki_page(app, &uuid);
            app.open_page(crate::app::NavPage::Wiki);
        }
        None => {}
    }
}

/// 列表里一行触发的动作，表格画完再执行，免得边遍历边改。
enum DocAction {
    Wiki(String),
    Preview(i64),
    Rename(i64, String),
    Delete(i64),
}

/// 按筛选条件与排序给出可见文档在 `docs` 里的下标。每帧现算：几千篇也只是
/// 一遍子串匹配加一次排序，不值得做缓存与失效。
fn visible_docs(
    docs: &[KnowledgeDocRow],
    list: &KnowledgeListState,
    status: &crate::wiki::DocWikiStatus,
) -> Vec<usize> {
    let needle = list.filter.trim().to_lowercase();
    let mut visible: Vec<usize> = docs
        .iter()
        .enumerate()
        .filter(|(_, doc)| !list.only_unindexed || doc.embed_model.is_empty())
        .filter(|(_, doc)| {
            list.wiki_filter
                .is_none_or(|used| status.contains_key(&doc.id) == used)
        })
        .filter(|(_, doc)| {
            needle.is_empty()
                || doc.title.to_lowercase().contains(&needle)
                || doc.source_path.to_lowercase().contains(&needle)
        })
        .map(|(index, _)| index)
        .collect();
    match list.sort {
        // 库里取出来就是按更新时间倒序。
        DocSort::UpdatedDesc => {}
        DocSort::Title => visible.sort_by(|&a, &b| docs[a].title.cmp(&docs[b].title)),
        DocSort::ChunksDesc => {
            visible.sort_by(|&a, &b| docs[b].chunk_count.cmp(&docs[a].chunk_count))
        }
    }
    visible
}

/// 列表上方一行：筛选框、排序、只看未索引；勾选了文档时右侧出批量操作。
fn doc_list_bar(app: &mut GongwenApp, ui: &mut egui::Ui, visible_ids: &[i64]) {
    let total = app.knowledge_docs.len();
    let selected: Vec<i64> = visible_ids
        .iter()
        .copied()
        .filter(|id| app.knowledge_list.selected.contains(id))
        .collect();
    ui.horizontal(|ui| {
        let list = &mut app.knowledge_list;
        ui.add(
            egui::TextEdit::singleline(&mut list.filter)
                .hint_text("按标题或文件路径筛选")
                .desired_width(240.0),
        );
        if !list.filter.is_empty()
            && theme::icon_button(ui, theme::Icon::SearchClear, "清除筛选").clicked()
        {
            list.filter.clear();
        }
        egui::ComboBox::from_id_salt("knowledge_doc_sort")
            .selected_text(format!("排序：{}", list.sort.label()))
            .show_ui(ui, |ui| {
                for sort in DocSort::ALL {
                    ui.selectable_value(&mut list.sort, sort, sort.label());
                }
            });
        ui.checkbox(&mut list.only_unindexed, "只看未索引")
            .on_hover_text("只列出还没建索引、或改过标题待重建索引的文档");
        if visible_ids.len() != total {
            ui.weak(format!("{} / {total} 篇", visible_ids.len()));
        }
        if selected.is_empty() {
            return;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(
                    !app.wiki.busy(),
                    theme::icon_text_button(
                        theme::Icon::Sparkles,
                        &format!("圈选整编（{}）", selected.len()),
                    ),
                )
                .on_hover_text("把勾选的资料交给维基：选一个分类，AI 优先读这些资料整编页面")
                .clicked()
            {
                let docs = selected
                    .iter()
                    .filter_map(|id| {
                        app.knowledge_docs
                            .iter()
                            .find(|doc| doc.id == *id)
                            .map(|doc| (doc.id, doc.title.clone()))
                    })
                    .collect();
                app.open_wiki_source_scope(docs);
            }
            if ui
                .add(theme::warning_icon_button(
                    theme::Icon::Trash,
                    &format!("删除所选（{}）", selected.len()),
                ))
                .clicked()
            {
                app.knowledge_delete_confirm = Some(selected.clone());
            }
            if ui.button("取消选择").clicked() {
                for id in &selected {
                    app.knowledge_list.selected.remove(id);
                }
            }
        });
    });
}

/// 文档表格：一篇一行，只画可视区里的行（`TableBuilder` 按固定行高虚拟滚动），
/// 上千篇也不卡。标题列吃剩余宽度并截断，右侧状态与操作列宽度固定，标题再长
/// 也挤不掉按钮——旧的卡片列表里超长标题会把「删除」挤出卡片，还把整个滚动区
/// 撑宽，连带后面所有卡片的按钮都跑到可视区外。
fn doc_table(
    app: &mut GongwenApp,
    ui: &mut egui::Ui,
    visible: &[usize],
    visible_ids: &[i64],
) -> Option<DocAction> {
    const ROW_HEIGHT: f32 = 28.0;
    let busy = app.knowledge_busy;
    let docs = &app.knowledge_docs;
    let wiki_status = &app.wiki_doc_status;
    let associations = &app.wiki.source_pages;
    let tip = app.wiki_new_doc_tip.as_ref();
    let has_rail = app.wiki.rail_job_visible();
    let selected = &mut app.knowledge_list.selected;
    let mut action = None;
    TableBuilder::new(ui)
        .id_salt("knowledge_doc_table")
        .striped(!theme::smartisan::active())
        .auto_shrink([false, false])
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::auto().at_least(28.0)) // 勾选
        .column(Column::exact(70.0)) // 文种
        .column(Column::remainder().at_least(105.0).clip(true)) // 标题
        .column(Column::exact(if has_rail { 0.0 } else { 72.0 }).clip(true)) // 索引
        .column(Column::exact(76.0)) // 维基：未整编 / 已用于维基
        .column(Column::initial(if has_rail { 100.0 } else { 160.0 }).clip(true)) // 关联条目
        .column(Column::exact(if has_rail { 0.0 } else { 86.0 }).clip(true)) // 更新
        .column(Column::exact(72.0)) // 操作
        .header(ROW_HEIGHT, |mut header| {
            let mut all_selected =
                !visible_ids.is_empty() && visible_ids.iter().all(|id| selected.contains(id));
            header.col(|ui| {
                theme::smartisan::ledger_header(ui);
                if ui
                    .checkbox(&mut all_selected, "")
                    .on_hover_text(if all_selected {
                        "取消选择当前列出的全部文档"
                    } else {
                        "选择当前列出的全部文档"
                    })
                    .changed()
                {
                    for id in visible_ids {
                        if all_selected {
                            selected.insert(*id);
                        } else {
                            selected.remove(id);
                        }
                    }
                }
            });
            header.col(|ui| {
                theme::smartisan::ledger_header(ui);
                centered_header(ui, "文种");
            });
            header.col(|ui| {
                theme::smartisan::ledger_header(ui);
                ui.strong("标题");
            });
            header.col(|ui| {
                theme::smartisan::ledger_header(ui);
                centered_header(ui, "块数");
            });
            header.col(|ui| {
                theme::smartisan::ledger_header(ui);
                centered_header(ui, "维基状态");
            });
            header.col(|ui| {
                theme::smartisan::ledger_header(ui);
                centered_header(ui, "关联条目");
            });
            header.col(|ui| {
                theme::smartisan::ledger_header(ui);
                centered_header(ui, "更新");
            });
            header.col(|ui| {
                theme::smartisan::ledger_header(ui);
                centered_header(ui, "操作");
            });
        })
        .body(|mut body| {
            let ledger_painter = body.ui_mut().painter().clone();
            body.rows(ROW_HEIGHT, visible.len(), |mut row| {
                let doc = &docs[visible[row.index()]];
                let mut checked = selected.contains(&doc.id);
                row.set_selected(checked);
                row.col(|ui| {
                    if ui.checkbox(&mut checked, "").changed() {
                        if checked {
                            selected.insert(doc.id);
                        } else {
                            selected.remove(&doc.id);
                        }
                    }
                });
                row.col(|ui| {
                    centered_cell_text(ui, doc.kind.label());
                });
                row.col(|ui| {
                    // 标题左对齐、单行截断；点一下预览全文。
                    let title = egui::Label::new(egui::RichText::new(&doc.title).strong())
                        .truncate()
                        .sense(egui::Sense::click());
                    if ui
                        .add(title)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_ui(|ui| doc_tooltip(ui, doc))
                        .clicked()
                    {
                        action = Some(DocAction::Preview(doc.id));
                    }
                });
                row.col(|ui| {
                    if !doc.embed_model.is_empty() {
                        centered_cell_text(ui, doc.chunk_count.to_string());
                    } else if doc.chunk_count > 0 {
                        centered_cell_text(ui, egui::RichText::new("待重建").color(theme::warn()))
                            .on_hover_text("向量索引待重建；本地全文索引会自动更新");
                    } else {
                        centered_cell_text(ui, egui::RichText::new("未建向量"))
                            .on_hover_text("全文索引自动建立；语义检索与问答需另建向量索引");
                    }
                });
                row.col(|ui| {
                    // 「已用于维基」由 wiki_doc_refs（各页当前版本）派生；0/无记录 = 未整编。
                    match wiki_status.get(&doc.id) {
                        Some(count) if *count > 0 => {
                            centered_cell_text(
                                ui,
                                egui::RichText::new(format!("已用 {count} 页"))
                                    .color(theme::text()),
                            )
                            .on_hover_text("已被维基页面引用的资料");
                        }
                        _ => {
                            centered_cell_text(
                                ui,
                                egui::RichText::new("未整编").color(theme::text_muted()),
                            )
                            .on_hover_text("还没被维基页面引用；可勾选后用「圈选整编」交给知识库");
                        }
                    }
                });
                row.col(|ui| {
                    let related = associations.get(&doc.id);
                    let suggested = tip.filter(|tip| tip.doc_id == doc.id).map(|tip| &tip.hits);
                    if let Some(pages) = related.or(suggested) {
                        let label = if related.is_some() {
                            format!("{} 个条目", pages.len())
                        } else {
                            format!("{} 个可能关联", pages.len())
                        };
                        ui.menu_button(label, |ui| {
                            for (uuid, title) in pages {
                                if ui.link(title).clicked() {
                                    action = Some(DocAction::Wiki(uuid.clone()));
                                    ui.close();
                                }
                            }
                        });
                    } else {
                        ui.weak("—");
                    }
                });
                row.col(|ui| {
                    centered_cell_text(ui, short_date(&doc.updated_at));
                });
                row.col(|ui| {
                    // 索引任务会回写同一篇的 embed_model，与改名交错会把「待重建」冲掉。
                    if theme::icon_button_enabled(ui, !busy, theme::Icon::Edit, "改标题").clicked()
                    {
                        action = Some(DocAction::Rename(doc.id, doc.title.clone()));
                    }
                    if theme::danger_icon_button(ui, theme::Icon::Trash, "删除").clicked() {
                        action = Some(DocAction::Delete(doc.id));
                    }
                });
                theme::smartisan::index_row(&ledger_painter, row.response().rect, checked);
            });
        });
    action
}

/// 标题悬停：完整标题与出处、嵌入模型这些不常看的信息，省得每篇多占一行。
fn doc_tooltip(ui: &mut egui::Ui, doc: &KnowledgeDocRow) {
    ui.label(egui::RichText::new(&doc.title).strong());
    // 外部文件给完整路径，稿件给稿件编号。
    let origin = match (doc.source.as_str(), doc.source_manuscript_id) {
        ("manuscript", Some(id)) => format!("稿件库 · 稿件 #{id}"),
        ("manuscript", None) => "稿件库".to_string(),
        _ if doc.source_path.is_empty() => "外部文件".to_string(),
        _ => format!("外部文件 · {}", doc.source_path),
    };
    ui.weak(format!("来源：{origin}"));
    ui.weak(format!(
        "嵌入模型：{}",
        if doc.embed_model.is_empty() {
            "—"
        } else {
            &doc.embed_model
        }
    ));
    ui.weak("点击预览全文");
}

/// 输入区：模式切换（检索 / 问答）共用一个输入框，hint、按钮文字与回车行为
/// 随模式变化；发送后按模式分流到片段列表或问答对话区。两种模式的结果
/// 各自保留，来回切换互不清空。
fn search_panel(app: &mut GongwenApp, ui: &mut egui::Ui) {
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("检索 / 问答").strong())
                .on_hover_ui(|ui| match app.knowledge_mode {
                    KnowledgeMode::Search => {
                        ui.label("全文检索完全在本机运行，不需要模型服务；「语义检索」仍使用原有 embedding / RAG 服务。");
                    }
                    KnowledgeMode::Qa => {
                        ui.label("向资料库提问，答案基于库内片段生成并标注出处，可连续追问。");
                    }
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                mode_switch(app, ui);
            });
        });
        ui.add_space(6.0);
        let (hint, button_label, icon) = match app.knowledge_mode {
            KnowledgeMode::Search => (
                "例如：关于开展安全生产检查的通知",
                "全文检索",
                theme::Icon::Search,
            ),
            KnowledgeMode::Qa => (
                "向资料库提问，例如：安全检查多久开展一次？",
                "提问",
                theme::Icon::Send,
            ),
        };
        ui.horizontal(|ui| {
            let response = ui.add(
                egui::TextEdit::singleline(&mut app.knowledge_test_query)
                    .hint_text(hint)
                    .desired_width((ui.available_width() - 250.0).max(100.0)),
            );
            if response.changed() {
                app.knowledge_local_results.clear();
                app.knowledge_test_results.clear();
                app.knowledge_search_warnings.clear();
            }
            // 回车也能触发。
            let enter =
                response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let submit = ui
                .add_enabled(
                    !app.knowledge_busy,
                    theme::icon_text_button(icon, button_label),
                )
                .clicked()
                || (enter && !app.knowledge_busy);
            if submit {
                match app.knowledge_mode {
                    KnowledgeMode::Search => app.knowledge_local_search(),
                    KnowledgeMode::Qa => app.knowledge_ask(),
                }
            }
            if app.knowledge_mode == KnowledgeMode::Search
                && ui
                    .add_enabled(
                        !app.knowledge_busy,
                        theme::icon_text_button(theme::Icon::Sparkles, "语义检索（需模型）"),
                    )
                    .clicked()
            {
                app.knowledge_test_search();
            }
        });
        // 文种筛选条同时在约束本次操作，不说明的话容易变成“明明导入了却没结果”。
        if let Some(kind) = app.knowledge_filter_kind {
            let verb = match app.knowledge_mode {
                KnowledgeMode::Search => "检索",
                KnowledgeMode::Qa => "问答",
            };
            ui.weak(format!(
                "当前只在「{}」范围内{verb}，改上方的文种筛选可放开。",
                kind.label()
            ));
        }
        if app.knowledge_mode == KnowledgeMode::Search {
            ui.weak("导入及打开资料库时自动建立全文索引；空格分隔多个关键词，双引号查连续原文。语义检索需模型。");
        }
        ui.add_space(6.0);

        match app.knowledge_mode {
            KnowledgeMode::Search => search_results(app, ui),
            KnowledgeMode::Qa => qa_chat(app, ui),
        }
    });
}

/// 模式分段控件：检索 / 问答。切换只改输入区行为，不动对方的结果状态。
fn mode_switch(app: &mut GongwenApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.selectable_value(&mut app.knowledge_mode, KnowledgeMode::Search, "检索")
            .on_hover_text("按相关度列出命中的资料库片段");
        ui.selectable_value(&mut app.knowledge_mode, KnowledgeMode::Qa, "问答")
            .on_hover_text("基于资料库片段生成答案并标注出处，可连续追问");
    });
}

/// 检索模式的结果区：busy 提示、降级告警、相关片段列表。
fn search_results(app: &mut GongwenApp, ui: &mut egui::Ui) {
    // 索引任务也在占用 busy，此时不显示检索 spinner。
    if app.knowledge_busy && app.knowledge_index_progress.is_none() {
        ui.horizontal(|ui| {
            theme::spinner(ui, 14.0, theme::accent());
            ui.weak("正在检索…");
        });
        return;
    }
    // 降级告警：embedding 连不上、rerank 端点不对等，以前只写进服务端日志。
    for warning in &app.knowledge_search_warnings {
        ui.colored_label(theme::warn(), warning);
    }
    if !app.knowledge_local_results.is_empty() {
        ui.weak(format!(
            "本地全文命中 {} 篇",
            app.knowledge_local_results.len()
        ));
        let hits = app.knowledge_local_results.clone();
        let max_height = (ui.available_height() - 16.0).max(140.0);
        egui::ScrollArea::vertical()
            .id_salt("knowledge_local_search_results")
            .max_height(max_height)
            .show(ui, |ui| {
                for hit in &hits {
                    theme::card().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(&hit.title).strong());
                            theme::chip(
                                ui,
                                hit.kind.label(),
                                theme::accent(),
                                theme::surface_sunk(),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add(theme::icon_text_button(theme::Icon::Copy, "复制片段"))
                                        .clicked()
                                    {
                                        ui.ctx().copy_text(hit.excerpt.clone());
                                    }
                                    if ui
                                        .add(theme::icon_text_button(
                                            theme::Icon::FileText,
                                            "查看原文",
                                        ))
                                        .clicked()
                                    {
                                        match app
                                            .knowledge_store
                                            .as_mut()
                                            .map(|store| store.get_doc_content(hit.doc_id))
                                        {
                                            Some(Ok(Some((title, content)))) => {
                                                let start = hit.source_offset
                                                    + hit
                                                        .highlights
                                                        .first()
                                                        .map_or(0, |range| range.start);
                                                let end = hit.source_offset
                                                    + hit
                                                        .highlights
                                                        .first()
                                                        .map_or(0, |range| range.end);
                                                ui.ctx().data_mut(|data| {
                                                    data.insert_temp(
                                                        egui::Id::unique(
                                                            "knowledge_local_original",
                                                        ),
                                                        LocalOriginal {
                                                            doc_id: hit.doc_id,
                                                            title,
                                                            content: content.into(),
                                                            selection: start..end,
                                                            jump: true,
                                                        },
                                                    )
                                                });
                                            }
                                            _ => {
                                                app.knowledge_error = Some(
                                                    "原文已移除或读取失败，请重新检索。".into(),
                                                )
                                            }
                                        }
                                    }
                                    if ui
                                        .add(theme::icon_text_button(theme::Icon::Eye, "版式预览"))
                                        .clicked()
                                    {
                                        app.knowledge_open_preview(hit.doc_id);
                                    }
                                },
                            );
                        });
                        highlighted_excerpt(ui, &hit.excerpt, &hit.highlights);
                    });
                    ui.add_space(4.0);
                }
            });
        return;
    }
    if app.knowledge_test_results.is_empty() {
        if !app.knowledge_test_query.trim().is_empty() {
            ui.weak("输入关键词后点击「全文检索」或按回车。无匹配时可缩短关键词或放开文种筛选；本地全文检索无需建立向量索引。");
        }
        return;
    }

    // 检索问答独占一个子页签，结果区吃满剩余高度；减去的是外层卡片的下内边距。
    let results = app.knowledge_test_results.clone();
    let max_height = (ui.available_height() - 16.0).max(140.0);
    egui::ScrollArea::vertical()
        .id_salt("knowledge_search_results")
        .max_height(max_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (i, chunk) in results.iter().enumerate() {
                result_card(app, ui, i, chunk);
                ui.add_space(4.0);
            }
        });
}

/// 原文只读查看：定位摘要对应范围，允许选择复制，不回写知识库正文。
#[derive(Clone)]
struct LocalOriginal {
    doc_id: i64,
    title: String,
    content: std::sync::Arc<str>,
    selection: std::ops::Range<usize>,
    jump: bool,
}

fn local_original_window(ctx: &egui::Context) {
    let key = egui::Id::unique("knowledge_local_original");
    let Some(mut original) = ctx.data_mut(|data| data.get_temp::<LocalOriginal>(key)) else {
        return;
    };
    let mut open = true;
    egui::Window::new(format!("原文 · {}", original.title))
        .id(key)
        .open(&mut open)
        .default_size([760.0, 620.0])
        .show(ctx, |ui| {
            if ui
                .add(theme::icon_text_button(
                    theme::Icon::TextSearch,
                    "回到命中处",
                ))
                .clicked()
            {
                original.jump = true;
            }
            let text_id = key.with(original.doc_id);
            let valid = original.selection.start <= original.selection.end
                && original.content.is_char_boundary(original.selection.start)
                && original.content.is_char_boundary(original.selection.end);
            let (start, end) = if valid {
                (original.selection.start, original.selection.end)
            } else {
                (0, 0)
            };
            let cursor = egui::text::CCursor::new(original.content[..start].chars().count());
            if original.jump {
                let mut state = egui::TextEdit::load_state(ctx, text_id).unwrap_or_default();
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::two(
                        cursor,
                        egui::text::CCursor::new(original.content[..end].chars().count()),
                    )));
                state.store(ctx, text_id);
            }
            egui::ScrollArea::vertical()
                .id_salt(text_id.with("scroll"))
                .show(ui, |ui| {
                    // &str 是只读 TextBuffer，仍可选择、复制；不接受键入修改。
                    let mut text = original.content.as_ref();
                    let output = egui::TextEdit::multiline(&mut text)
                        .id(text_id)
                        .desired_width(f32::INFINITY)
                        .show(ui);
                    if original.jump {
                        let rect = output
                            .galley
                            .pos_from_cursor(cursor)
                            .translate(output.galley_pos.to_vec2());
                        ui.scroll_to_rect(rect, Some(egui::Align::Center));
                    }
                });
            original.jump = false;
        });
    ctx.data_mut(|data| {
        if open {
            data.insert_temp(key, original);
        } else {
            data.remove::<LocalOriginal>(key);
        }
    });
}

/// 将原文 UTF-8 字节范围分段显示，命中范围加底色。
fn highlighted_excerpt(ui: &mut egui::Ui, text: &str, ranges: &[std::ops::Range<usize>]) {
    let mut job = egui::text::LayoutJob::default();
    let base = egui::TextFormat {
        font_id: egui::TextStyle::Body.resolve(ui.style()),
        color: ui.visuals().text_color(),
        ..Default::default()
    };
    let mut cursor = 0;
    for range in ranges {
        if range.start < cursor
            || range.end > text.len()
            || !text.is_char_boundary(range.start)
            || !text.is_char_boundary(range.end)
        {
            continue;
        }
        job.append(&text[cursor..range.start], 0.0, base.clone());
        let mut format = base.clone();
        format.background = theme::accent().gamma_multiply(0.35);
        job.append(&text[range.start..range.end], 0.0, format);
        cursor = range.end;
    }
    job.append(&text[cursor..], 0.0, base);
    ui.label(job);
}

/// 问答模式：多轮对话历史（问题 + 答案卡片），等待时展示待生成的问题。
fn qa_chat(app: &mut GongwenApp, ui: &mut egui::Ui) {
    let has_content = !app.knowledge_qa_history.is_empty() || app.knowledge_qa_pending.is_some();
    if has_content {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("对话").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(theme::warning_icon_button(theme::Icon::Trash, "清空对话"))
                    .on_hover_text("清除全部问答历史，不影响资料库文档")
                    .clicked()
                {
                    app.knowledge_qa_history.clear();
                    app.knowledge_qa_pending = None;
                }
            });
        });
        ui.add_space(4.0);
    }
    // 正在生成：先展示问题本身，答案回来后才入历史。
    if let Some(question) = app.knowledge_qa_pending.clone() {
        qa_question_row(ui, &question);
        ui.horizontal(|ui| {
            theme::spinner(ui, 14.0, theme::accent());
            ui.weak("正在生成答案…");
        });
        ui.add_space(6.0);
    }
    if app.knowledge_qa_history.is_empty() {
        if app.knowledge_qa_pending.is_none() {
            ui.weak("向资料库提问，答案会基于库内文档生成并标注出处。");
        }
        return;
    }
    // 与检索结果区同样吃满剩余高度。
    let history = app.knowledge_qa_history.clone();
    let max_height = (ui.available_height() - 16.0).max(140.0);
    egui::ScrollArea::vertical()
        .id_salt("knowledge_qa_history")
        .max_height(max_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (i, turn) in history.iter().enumerate() {
                qa_question_row(ui, &turn.question);
                qa_answer_card(app, ui, i, turn);
                ui.add_space(6.0);
            }
        });
}

/// 用户问题行：左侧「问」徽章 + 问题文本。
fn qa_question_row(ui: &mut egui::Ui, question: &str) {
    ui.horizontal(|ui| {
        theme::chip(ui, "问", theme::accent(), theme::surface_sunk());
        ui.label(egui::RichText::new(question).strong());
    });
    ui.add_space(2.0);
}

/// 单轮答案卡片：降级告警、答案正文、复制按钮、可折叠的参考片段。
fn qa_answer_card(app: &mut GongwenApp, ui: &mut egui::Ui, index: usize, turn: &qa::QaTurn) {
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        for warning in &turn.warnings {
            ui.colored_label(theme::warn(), warning);
        }
        ui.label(
            egui::RichText::new(if turn.answer.trim().is_empty() {
                "（模型未返回内容）"
            } else {
                turn.answer.as_str()
            })
            .color(theme::text_soft()),
        );
        ui.add_space(4.0);
        if !turn.wiki_pages.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.weak("供本轮参考的维基页");
                for (uuid, title) in &turn.wiki_pages {
                    if ui.link(format!("《{title}》")).clicked() {
                        crate::wiki_ui::open_wiki_page(app, uuid);
                        app.open_page(crate::app::NavPage::Wiki);
                    }
                }
            });
            ui.add_space(4.0);
        }
        ui.horizontal(|ui| {
            if theme::icon_button(ui, theme::Icon::Copy, "复制答案").clicked() {
                ui.ctx().copy_text(turn.answer.clone());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if turn.has_references() {
                    egui::CollapsingHeader::new(format!("参考片段 {} 条", turn.references.len()))
                        .id_salt(("knowledge_qa_refs", index))
                        .show(ui, |ui| {
                            for chunk in &turn.references {
                                qa_ref_row(app, ui, chunk);
                                ui.add_space(3.0);
                            }
                        });
                }
            });
        });
    });
}

/// 折叠区里的一条引用：出处行 + 片段摘录，可预览整篇文档。
fn qa_ref_row(app: &mut GongwenApp, ui: &mut egui::Ui, chunk: &crate::rag::RetrievedChunk) {
    ui.horizontal(|ui| {
        // 与文档列表同理：先排右侧按钮，出处占剩余宽度并截断。
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::icon_button(ui, theme::Icon::Eye, "预览该文档").clicked() {
                app.knowledge_open_preview(chunk.doc_id);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                theme::chip(
                    ui,
                    chunk.kind.label(),
                    theme::accent(),
                    theme::surface_sunk(),
                );
                chunk_origin(ui, chunk);
            });
        });
    });
    ui.label(egui::RichText::new(truncate_chars(&chunk.text, 120)).color(theme::text_soft()));
}

/// 单条检索结果：左侧排名徽章，标题行出处，正文截断，底部各档相似度。
fn result_card(
    app: &mut GongwenApp,
    ui: &mut egui::Ui,
    index: usize,
    chunk: &crate::rag::RetrievedChunk,
) {
    // 最终展示分：rerank 优先，其次向量余弦。两者都没有时说明本次是纯关键词
    // 召回——此时显示 RRF 融合分（0.0164 这种数量级）对用户毫无意义，
    // 直接标成「关键词命中」并给出 bm25 归一化分。
    let (label, score) = if let Some(rerank) = chunk.rerank_score {
        ("重排相关度", rerank)
    } else if chunk.vector_score > 0.0 {
        ("语义相似度", chunk.vector_score)
    } else {
        ("关键词匹配", chunk.bm25_score)
    };
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            // 先排右侧按钮与分数，出处占剩余宽度并截断（理由见 doc_list）。
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // 预览整篇文档（公文版式）。
                if theme::icon_button(ui, theme::Icon::Eye, "预览该文档").clicked() {
                    app.knowledge_open_preview(chunk.doc_id);
                }
                ui.label(
                    egui::RichText::new(format!("{label} {:.3}", score))
                        .strong()
                        .color(theme::accent()),
                );
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    // 排名徽章。
                    let (bg, fg) = if index == 0 {
                        (theme::accent(), theme::accent_text())
                    } else {
                        (theme::surface_sunk(), theme::text_soft())
                    };
                    theme::chip(ui, &format!("#{}", index + 1), fg, bg);
                    theme::chip(
                        ui,
                        chunk.kind.label(),
                        theme::accent(),
                        theme::surface_sunk(),
                    );
                    chunk_origin(ui, chunk);
                });
            });
        });
        ui.label(egui::RichText::new(truncate_chars(&chunk.text, 220)).color(theme::text_soft()));
        ui.weak(format!(
            "向量 {:.3} · 关键词 {:.3} · 融合 {:.4}{}",
            chunk.vector_score,
            chunk.bm25_score,
            chunk.fused_score,
            chunk
                .rerank_score
                .map(|s| format!(" · rerank {s:.3}"))
                .unwrap_or_default()
        ));
    });
}

fn import_dialog(app: &mut GongwenApp, ui: &mut egui::Ui) {
    let Some(draft) = app.knowledge_import.as_mut() else {
        return;
    };
    // 有下拉的表单：点遮罩常常只是想收起下拉，只认 Esc 与「取消」。
    let dialog = modal::dialog(
        ui.ctx(),
        egui::Id::unique("knowledge_import"),
        "导入文档到资料库",
        420.0,
        Dismiss::EscOnly,
        |ui| {
            ui.label(format!("已选 {} 个文件：", draft.paths.len()));
            for path in draft.paths.iter().take(6) {
                ui.weak(format!("· {}", path.display()));
            }
            if draft.paths.len() > 6 {
                ui.weak(format!("… 等共 {} 个", draft.paths.len()));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("归入文种：");
                egui::ComboBox::from_id_salt("knowledge_import_kind")
                    .selected_text(draft.kind.label())
                    .show_ui(ui, |ui| {
                        for kind in TemplateKind::ALL {
                            ui.selectable_value(&mut draft.kind, kind, kind.label());
                        }
                    });
            });
            ui.add_space(10.0);
            let mut start = false;
            ui.horizontal(|ui| {
                if theme::primary_icon_button(ui, theme::Icon::FileUp, "开始导入").clicked() {
                    start = true;
                }
                if ui.button("取消").clicked() {
                    ui.close();
                }
            });
            start
        },
    );
    if dialog.inner {
        app.knowledge_confirm_import(&ui.ctx().clone());
    } else if dialog.dismissed {
        app.knowledge_import = None;
    }
}

fn delete_confirm(app: &mut GongwenApp, ui: &mut egui::Ui) {
    let Some(ids) = app.knowledge_delete_confirm.clone() else {
        return;
    };
    let message = match ids.as_slice() {
        [id] => {
            let title = app
                .knowledge_docs
                .iter()
                .find(|doc| doc.id == *id)
                .map_or("这篇文档", |doc| doc.title.as_str());
            format!("确定把《{}》从资料库删除吗？", truncate_chars(title, 40))
        }
        _ => format!("确定把所选的 {} 篇文档从资料库删除吗？", ids.len()),
    };
    let dialog = modal::dialog(
        ui.ctx(),
        egui::Id::unique("knowledge_delete_confirm"),
        "删除资料库文档",
        380.0,
        Dismiss::EscOrBackdrop,
        |ui| {
            ui.label(message);
            ui.weak("切块与索引一并清除，不影响稿件库原件与本机文件。");
            ui.add_space(10.0);
            let mut confirm = false;
            ui.horizontal(|ui| {
                if ui
                    .add(theme::warning_icon_button(theme::Icon::Trash, "删除"))
                    .clicked()
                {
                    confirm = true;
                }
                if ui.button("取消").clicked() {
                    ui.close();
                }
            });
            confirm
        },
    );
    if dialog.inner {
        app.knowledge_delete(&ids);
    } else if dialog.dismissed {
        app.knowledge_delete_confirm = None;
    }
}

fn rename_dialog(app: &mut GongwenApp, ui: &mut egui::Ui) {
    let Some((id, title)) = app.knowledge_list.rename.as_mut() else {
        return;
    };
    let id = *id;
    let dialog = modal::dialog(
        ui.ctx(),
        egui::Id::unique("knowledge_rename"),
        "修改文档标题",
        460.0,
        Dismiss::EscOrBackdrop,
        |ui| {
            let response = ui.add(
                egui::TextEdit::singleline(title)
                    .hint_text("文档标题")
                    .desired_width(ui.available_width()),
            );
            // 打开即可输入；失焦那一帧不抢回来，免得按回车后又被拉回输入框。
            if !response.has_focus() && !response.lost_focus() {
                response.request_focus();
            }
            let enter =
                response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            ui.add_space(4.0);
            ui.weak("标题参与检索：改完这篇转为「待重建」，点「建立索引」后检索才用上新标题。");
            ui.add_space(10.0);
            let valid = !title.trim().is_empty();
            let mut save = enter && valid;
            ui.horizontal(|ui| {
                if theme::primary_icon_button_enabled(ui, valid, theme::Icon::Save, "保存")
                    .clicked()
                {
                    save = true;
                }
                if ui.button("取消").clicked() {
                    ui.close();
                }
            });
            save.then(|| title.clone())
        },
    );
    if let Some(title) = dialog.inner {
        app.knowledge_rename(id, &title);
    } else if dialog.dismissed {
        app.knowledge_list.rename = None;
    }
}

/// 片段出处「标题 · 小节」：合成一行截断，悬停看全文。
fn chunk_origin(ui: &mut egui::Ui, chunk: &crate::rag::RetrievedChunk) {
    let section = chunk.section.trim();
    let mut job = egui::text::LayoutJob::default();
    let style = ui.style();
    egui::RichText::new(&chunk.doc_title).strong().append_to(
        &mut job,
        style,
        egui::FontSelection::Default,
        egui::Align::Center,
    );
    if !section.is_empty() {
        egui::RichText::new(format!(" · {section}"))
            .color(ui.visuals().weak_text_color())
            .append_to(
                &mut job,
                style,
                egui::FontSelection::Default,
                egui::Align::Center,
            );
    }
    let full = if section.is_empty() {
        chunk.doc_title.clone()
    } else {
        format!("{} · {section}", chunk.doc_title)
    };
    ui.add(egui::Label::new(job).truncate()).on_hover_text(full);
}

fn truncate_chars(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let truncated: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}
