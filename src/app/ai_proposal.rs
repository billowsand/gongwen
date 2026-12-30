//! AI 修改提案：审阅窗与装入 / 接受 / 放弃。
//!
//! 所有 AI 产物（侧栏的每个技能）都先装成提案，用户在侧栏结果卡或审阅窗里接受才落入正文
//! ——这是正文被 AI 产物改写的唯一入口（红线 1）。原来的「AI 起草工作台」已由侧栏技能取代，
//! 只留下这一部分。

use crate::app::GongwenApp;
use crate::diff::{DiffBlock, ManuscriptDiff};
use crate::diff_view::{DiffViewConfig, HunkExclude, manuscript_diff_ui};
use crate::draft_page::DraftSession;
use crate::theme;
use eframe::egui;
use std::collections::BTreeSet;

/// 提案正文里 `text`（缺口所在句，找不到就退一步找它的前半句）落在第几处改动。
fn change_containing(report: &ManuscriptDiff, markdown: &str, text: &str) -> Option<usize> {
    let head: String = text.chars().take(12).collect();
    let pos = markdown
        .find(text)
        .or_else(|| (!head.is_empty()).then(|| markdown.find(&head)).flatten())?;
    report
        .body
        .blocks
        .iter()
        .filter_map(|block| match block {
            DiffBlock::Changed(change) => Some(change),
            DiffBlock::Unchanged(_) => None,
        })
        .position(|change| {
            change
                .new_range
                .as_ref()
                .is_some_and(|range| range.contains(&pos))
        })
}

/// 下一轮 Pi 的写作基准：有未采纳且仍对当前正文有效的提案时，用**排除块之后**
/// 的候选稿；否则用当前正式正文。旧候选里的无来源事实不会因此变成事实来源——
/// 交付闸门只拿正式正文、用户材料与工具证据比对。
pub(crate) fn pi_base(doc: &DraftSession) -> String {
    let normalize = crate::export::normalize_ordered_list_punctuation;
    let Some(proposal) = doc.ai_proposal.as_ref() else {
        return doc.generated_markdown.clone();
    };
    if normalize(&proposal.before) != normalize(&doc.generated_markdown) {
        return doc.generated_markdown.clone();
    }
    merged_markdown(
        &proposal.before,
        &proposal.result.markdown,
        &proposal.excluded,
    )
}

impl GongwenApp {
    pub(crate) fn ai_proposal_window(&mut self, ctx: &egui::Context) {
        if self.docs.is_empty() || !self.showing_doc() {
            return;
        }
        let index = self.active_doc;
        let Some(mut proposal) = self.docs[index].ai_proposal.take() else {
            theme::reset_window_anim(ctx, egui::Id::unique("ai_proposal_anim"));
            return;
        };
        if !proposal.open {
            self.docs[index].ai_proposal = Some(proposal);
            return;
        }
        let mut keep = true;
        let mut accept = false;
        let mut discard = false;
        let mut toggled = None;
        // 事实表跟排除联动：被排除的块带来的变化不再显示、不再要求确认。
        // diff / 变更块 / 排除合并 / 事实表统一走提案缓存，未改输入时跨帧复用。
        proposal.ensure_compare_cache(&self.docs[index].draft, &self.config.vocabulary);
        let cache = proposal.diff_cache.as_ref().expect("提案对照缓存已就绪");
        let report = &cache.report;
        let hunks = &cache.hunks;
        let facts = &cache.facts;
        let merged = &cache.merged;
        // 勾选「我已逐项核对」之后清单变了（排除或恢复了改动），勾选作废，按新清单重新核对。
        if proposal.fact_changes_confirmed && &proposal.confirmed_facts != facts {
            proposal.fact_changes_confirmed = false;
        }
        if let Some(text) = proposal.locate.take()
            && let Some(index) = change_containing(report, &proposal.result.markdown, &text)
        {
            proposal.view.set_focus(index, true);
        }
        let win = egui::Window::new("审阅 AI 修改提案")
            .open(&mut keep)
            .collapsible(false)
            .resizable(true)
            .default_width(1020.0)
            .default_height(720.0)
            .min_width(760.0)
            .min_height(560.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading(&proposal.label);
                    theme::chip(
                        ui,
                        &format!("{} 处正文变化", report.body.changed_count),
                        theme::accent(),
                        theme::accent_soft(),
                    );
                });
                ui.weak("左侧为当前审校稿，右侧为 AI 提案；接受前不会覆盖正文或自动导出。 ");
                if let Some(turn) = self.docs[index]
                    .ai_panel
                    .turns
                    .iter()
                    .rev()
                    .find(|turn| matches!(turn.state, crate::ai_panel::TurnState::Proposed(_)))
                    && !turn.provenance.is_empty()
                {
                    ui.weak(&turn.provenance);
                }
                if !facts.is_empty() {
                    ui.add_space(8.0);
                    theme::card().fill(theme::danger_soft()).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            theme::chip(ui, "关键事实变化", theme::danger(), theme::danger_soft());
                            ui.label(format!(
                                "检测到 {} 项单位、人员、日期、数字或文件依据变化。",
                                facts.len()
                            ));
                        });
                        egui::Grid::new("ai_fact_changes")
                            .striped(true)
                            .num_columns(3)
                            .show(ui, |ui| {
                                ui.strong("类型");
                                ui.strong("变化");
                                ui.strong("内容");
                                ui.end_row();
                                for change in facts {
                                    ui.label(change.kind.label());
                                    ui.colored_label(
                                        if change.change == crate::ai_guard::FactChangeKind::Added {
                                            theme::success()
                                        } else {
                                            theme::danger()
                                        },
                                        change.change.label(),
                                    );
                                    ui.label(&change.value);
                                    ui.end_row();
                                }
                            });
                        // 勾选绑定当前这张清单：清单随排除变化时，帧首逻辑把旧勾选作废。
                        let mut checked = proposal.fact_changes_confirmed;
                        if ui
                            .checkbox(&mut checked, "我已逐项核对，上述事实变化符合本次修改要求")
                            .changed()
                        {
                            proposal.fact_changes_confirmed = checked;
                            proposal.confirmed_facts =
                                if checked { facts.to_vec() } else { Vec::new() };
                        }
                    });
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let nothing_to_accept = merged == &proposal.before;
                    let can_accept =
                        (facts.is_empty() || proposal.fact_changes_confirmed) && !nothing_to_accept;
                    let label = if proposal.excluded.is_empty() {
                        "接受提案".to_string()
                    } else {
                        format!("接受其余 {} 处", hunks.len() - proposal.excluded.len())
                    };
                    if theme::primary_icon_button_enabled(
                        ui,
                        can_accept,
                        theme::Icon::Check,
                        &label,
                    )
                    .on_disabled_hover_text(if nothing_to_accept {
                        "全部改动都被排除，没有可接受的内容"
                    } else {
                        "请先确认关键事实变化"
                    })
                    .clicked()
                    {
                        accept = true;
                    }
                    if ui
                        .add(theme::secondary_icon_button(theme::Icon::Trash, "放弃提案"))
                        .clicked()
                    {
                        discard = true;
                    }
                    let later_button = ui.add(egui::Button::new("稍后处理").frame(false));
                    if later_button.clicked() {
                        proposal.open = false;
                    }
                });
                ui.separator();
                toggled = manuscript_diff_ui(
                    ui,
                    report,
                    &mut proposal.view,
                    &DiffViewConfig {
                        old_label: "当前审校稿",
                        new_label: "AI 修改提案",
                        exclude: Some(HunkExclude {
                            hunks,
                            excluded: &proposal.excluded,
                        }),
                    },
                );
            });
        if let Some(window) = win {
            theme::window_enter_anim(ctx, egui::Id::unique("ai_proposal_anim"), &window.response);
        }
        if !keep {
            proposal.open = false;
        }
        // 「不要这处 / 恢复这处」：切换该 hunk 的排除状态。
        if let Some(hunk) = toggled
            && !proposal.excluded.remove(&hunk)
        {
            proposal.excluded.insert(hunk);
        }
        self.docs[index].ai_proposal = Some(proposal);
        if accept {
            Self::accept_ai_proposal(&mut self.docs[index], &self.config, &mut self.status);
        } else if discard {
            Self::discard_ai_proposal(&mut self.docs[index], &mut self.status);
        }
    }

    /// 把一份 AI 产物装成待审提案：对照 `before` 比关键事实，算好结果卡上的摘要。
    /// 侧栏开着时结果卡就地给出采用 / 对照 / 放弃，不再自动弹审阅窗。
    pub(crate) fn install_ai_proposal(
        doc: &mut DraftSession,
        before: String,
        result: crate::models::GeneratedDraft,
        label: String,
        vocabulary: &[crate::models::VocabularyEntry],
    ) -> crate::ai_panel::ProposalSummary {
        let fact_changes =
            crate::ai_guard::compare_key_facts(&before, &result.markdown, vocabulary);
        let summary = crate::ai_panel::ProposalSummary {
            chars: result.markdown.chars().count(),
            was_empty: before.trim().is_empty(),
            fact_changes: fact_changes.len(),
            warnings: result.warnings.len(),
            truncated: result
                .warnings
                .iter()
                .any(|note| note.message.starts_with(crate::ai_panel::TRUNCATED_NOTE)),
        };
        doc.ai_panel.replace_content(result.markdown.clone());
        // 回答核实题、撤回概括等动作可能在已完成的提案上继续修订。
        // 同步这轮的全文，采纳后从历史入口查看时也应看到最终版本。
        if !doc.ai_panel.running()
            && let Some(turn) = doc
                .ai_panel
                .turns
                .iter_mut()
                .rev()
                .find(|turn| matches!(turn.state, crate::ai_panel::TurnState::Proposed(_)))
        {
            turn.content = result.markdown.clone();
            turn.is_workspace = true;
            turn.stream_suffix.clear();
        }
        doc.ai_proposal = Some(crate::draft_page::AiProposal {
            diff_cache: None,
            before,
            result,
            label,
            fact_changes,
            fact_changes_confirmed: false,
            confirmed_facts: Vec::new(),
            excluded: std::collections::BTreeSet::new(),
            view: crate::diff_view::DiffViewState::default(),
            open: !doc.ai_panel.open,
            locate: None,
        });
        summary
    }

    /// 接受 AI 提案：落入正文，并把侧栏里对应的结果卡标为已写入。
    ///
    /// 这是正文被 AI 产物改写的唯一入口（红线 1），审阅窗与侧栏结果卡共用。
    /// 关键事实变化没勾确认、或提案丢了正文里的公文引用时拒绝，提案原样留着。
    /// `proposal.excluded` 非空时只接受其余变更块：合并出的新正文按红线 3 重新过闸门
    /// （公文引用保全、要素校验与版式估算重算、事实变化不得超出提案已确认的清单）。
    pub(crate) fn accept_ai_proposal(
        doc: &mut DraftSession,
        config: &crate::models::AppConfig,
        status: &mut String,
    ) -> bool {
        let Some(proposal) = doc.ai_proposal.take() else {
            return false;
        };
        let merged = (!proposal.excluded.is_empty()).then(|| {
            merged_markdown(
                &proposal.before,
                &proposal.result.markdown,
                &proposal.excluded,
            )
        });
        // 事实变化以合并后的正文为准：被排除的块带来的变化不再显示、不再要求确认。
        let facts = match &merged {
            Some(text) => {
                crate::ai_guard::compare_key_facts(&proposal.before, text, &config.vocabulary)
            }
            None => proposal.fact_changes.clone(),
        };
        if !facts.is_empty() && !confirmation_covers(&proposal, &facts) {
            *status = if proposal.fact_changes_confirmed {
                "勾选之后又恢复了被排除的改动，关键事实变化清单变了，请重新核对并勾选。"
            } else {
                "请先逐项核对关键事实变化，再接受提案。"
            }
            .into();
            doc.ai_proposal = Some(proposal);
            return false;
        }
        // 提案是对着 `before` 生成的。AI 跑着、提案搁着的时候正文都能继续改，
        // 之后再采用会把这些改动整篇冲掉。自动保存会规整有序列表标点，比较前两边一起规整。
        let normalize = crate::export::normalize_ordered_list_punctuation;
        if normalize(&proposal.before) != normalize(&doc.generated_markdown) {
            *status = "提案生成后正文又改过，直接采用会覆盖这些改动。请让 AI 按当前正文重做，或放弃提案。".into();
            doc.ai_proposal = Some(proposal);
            return false;
        }
        let after = merged.as_deref().unwrap_or(&proposal.result.markdown);
        if let Err(error) =
            crate::document_reference::ensure_preserved(&doc.generated_markdown, after)
        {
            *status = error.to_string();
            doc.ai_proposal = Some(proposal);
            return false;
        }
        let Some(text) = merged else {
            // 没排除任何块：整篇接受，与原路径逐字节一致。
            let label = proposal.label.clone();
            GongwenApp::take_generated(doc, proposal.result);
            doc.ai_panel.resolve_proposal(true, 0);
            *status = format!("已接受“{label}”修改提案。");
            return true;
        };
        let excluded = proposal.excluded.len();
        if text == proposal.before {
            *status = "所有改动都被排除，没有可接受的内容。".into();
            doc.ai_proposal = Some(proposal);
            return false;
        }
        // 排除组合造出了已确认清单之外的事实变化（罕见但可能）：落地就绕过了用户确认，拦回。
        if let Some(extra) = first_new_fact(&facts, &proposal.fact_changes) {
            *status = format!(
                "排除部分改动后出现了清单之外的关键事实变化（{}·{}·{}），请恢复部分排除，或让 AI 按当前正文重做。",
                extra.kind.label(),
                extra.change.label(),
                extra.value
            );
            doc.ai_proposal = Some(proposal);
            return false;
        }
        // 合并出来的是没过闸门的新文本（红线 3）：要素校验、版式估算按它重算，
        // 不沿用提案的 warnings。截断标记是生成时的属性，沿用提案的。
        let truncated = proposal
            .result
            .warnings
            .iter()
            .any(|note| note.message.starts_with(crate::ai_panel::TRUNCATED_NOTE));
        let result = crate::draft_page::reviewed_draft(&doc.draft, config, &text, truncated);
        let label = proposal.label.clone();
        GongwenApp::take_generated(doc, result);
        doc.ai_panel.resolve_proposal(true, excluded);
        *status = format!("已接受“{label}”修改提案（排除 {excluded} 处）。");
        true
    }

    /// 放弃 AI 提案，正文不变。
    pub(crate) fn discard_ai_proposal(doc: &mut DraftSession, status: &mut String) {
        if let Some(proposal) = doc.ai_proposal.take() {
            doc.ai_panel.resolve_proposal(false, 0);
            *status = format!("已放弃“{}”修改提案，当前审校稿未改变。", proposal.label);
        }
    }
}

/// 按用户排除的变更块合并提案正文：`excluded` 里的块（`diff_hunks::hunks` 的序号）
/// 还原回 `before` 的写法，其余保留提案。只复用 `diff_hunks::hunks` / `revert`，不另写
/// 合并算法；从后往前还原，前面块的行号不受后面块的还原影响（版本变更第 ③ 期的不变式）。
fn merged_markdown(before: &str, proposal: &str, excluded: &BTreeSet<usize>) -> String {
    let hunks =
        crate::draft_page::diff_hunks::hunks(&crate::diff::body_diff(before, proposal), proposal);
    crate::draft_page::diff_hunks::merge_excluding(before, proposal, &hunks, excluded)
}

/// 用户的勾选覆盖得了这份事实变化没有：勾了，且勾选时核对的清单包含其中每一项。
///
/// 只看勾选不够：排除一块后勾选（核对的是变短的清单），再在左侧 AI 工作稿里把那块恢复，
/// 审阅窗帧首的「清单变了就作废勾选」不会跑，恢复回来的事实变化就没人核对过。
/// 勾选时没记清单的（直接置位，只有测试这么做）按核对了提案的完整清单算。
fn confirmation_covers(
    proposal: &crate::draft_page::AiProposal,
    facts: &[crate::ai_guard::FactChange],
) -> bool {
    if !proposal.fact_changes_confirmed {
        return false;
    }
    let checked = if proposal.confirmed_facts.is_empty() {
        &proposal.fact_changes
    } else {
        &proposal.confirmed_facts
    };
    facts.iter().all(|fact| checked.contains(fact))
}

/// `merged` 的事实变化里第一项不在提案已确认清单里的（按类型 + 变化方向 + 值比较）。
/// 排除组合造出新事实变化（罕见）时用它拦下落地。
fn first_new_fact<'a>(
    merged: &'a [crate::ai_guard::FactChange],
    confirmed: &[crate::ai_guard::FactChange],
) -> Option<&'a crate::ai_guard::FactChange> {
    merged.iter().find(|fact| !confirmed.contains(fact))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_guard::{FactChange, FactChangeKind, FactKind};

    fn excluded(list: &[usize]) -> BTreeSet<usize> {
        list.iter().copied().collect()
    }

    // 三块变更之间隔着真正未改动的句子：只隔空行会按 `diff_hunks` 的规则并成一块。
    const BEFORE: &str =
        "第一段原样。\n\n中间甲不变。\n\n第二段原样。\n\n中间乙不变。\n\n第三段原样。";
    const PROPOSAL: &str = "第一段改。\n\n中间甲不变。\n\n第二段改。\n\n中间乙不变。\n\n第三段改。";

    #[test]
    fn merging_excludes_only_the_middle_hunk() {
        let merged = merged_markdown(BEFORE, PROPOSAL, &excluded(&[1]));
        assert_eq!(
            merged,
            "第一段改。\n\n中间甲不变。\n\n第二段原样。\n\n中间乙不变。\n\n第三段改。"
        );
    }

    #[test]
    fn merging_excludes_the_first_hunk() {
        let merged = merged_markdown(BEFORE, PROPOSAL, &excluded(&[0]));
        assert_eq!(
            merged,
            "第一段原样。\n\n中间甲不变。\n\n第二段改。\n\n中间乙不变。\n\n第三段改。"
        );
    }

    #[test]
    fn merging_excludes_the_last_hunk_with_a_trailing_newline() {
        // 末块连带文末多出的换行一起还原。
        let before = "开头原样。\n\n中间不变。\n\n结尾原样。";
        let proposal = "开头原样。\n\n中间不变。\n\n结尾改。\n";
        assert_eq!(merged_markdown(before, proposal, &excluded(&[0])), before);
    }

    #[test]
    fn excluding_every_hunk_restores_the_before_text() {
        assert_eq!(
            merged_markdown(BEFORE, PROPOSAL, &excluded(&[0, 1, 2])),
            BEFORE
        );
    }

    #[test]
    fn excluding_unknown_hunks_keeps_the_proposal() {
        assert_eq!(merged_markdown(BEFORE, PROPOSAL, &excluded(&[9])), PROPOSAL);
    }

    #[test]
    fn proposal_compare_cache_reuses_report_until_proposal_changes() {
        let draft = crate::models::DraftInput::default();
        let vocab: Vec<crate::models::VocabularyEntry> = Vec::new();
        let mut proposal = crate::draft_page::AiProposal {
            diff_cache: None,
            before: BEFORE.into(),
            result: crate::models::GeneratedDraft {
                markdown: PROPOSAL.into(),
                title: String::new(),
                warnings: Vec::new(),
                proof_warnings: Vec::new(),
                proof_measured: false,
                files: Vec::new(),
            },
            label: "起草".into(),
            fact_changes: Vec::new(),
            fact_changes_confirmed: false,
            confirmed_facts: Vec::new(),
            excluded: Default::default(),
            view: Default::default(),
            open: true,
            locate: None,
        };
        proposal.ensure_compare_cache(&draft, &vocab);
        let report_ptr = &proposal.diff_cache.as_ref().unwrap().report as *const _;
        assert_eq!(proposal.diff_cache.as_ref().unwrap().merged, PROPOSAL);

        proposal.excluded = excluded(&[0]);
        proposal.ensure_compare_cache(&draft, &vocab);
        let cache = proposal.diff_cache.as_ref().unwrap();
        assert_eq!(
            &cache.report as *const _, report_ptr,
            "只改排除集不应重算正文 diff"
        );
        assert_eq!(
            cache.merged,
            merged_markdown(BEFORE, PROPOSAL, &excluded(&[0]))
        );

        proposal.result.markdown = format!("{PROPOSAL}\n\n新增一段。");
        proposal.ensure_compare_cache(&draft, &vocab);
        let cache = proposal.diff_cache.as_ref().unwrap();
        assert!(
            cache.merged.contains("新增一段。"),
            "提案正文变了必须重算合并结果"
        );
    }

    #[test]
    fn pi_follow_up_starts_from_the_unaccepted_candidate_but_keeps_the_real_body() {
        let config = crate::models::AppConfig::default();
        let mut doc = crate::draft_page::DraftSession::blank(1, &config);
        let before = "第一段原样。\n\n中间甲不变。\n\n第二段原样。\n\n中间乙不变。\n\n第三段原样。";
        let proposal = "第一段改。\n\n中间甲不变。\n\n第二段改。\n\n中间乙不变。\n\n第三段改。";
        doc.generated_markdown = before.into();
        assert_eq!(pi_base(&doc), before, "没有提案时以正式正文为基准");
        doc.ai_proposal = Some(crate::draft_page::AiProposal {
            diff_cache: None,
            before: before.into(),
            result: crate::models::GeneratedDraft {
                markdown: proposal.into(),
                title: String::new(),
                warnings: Vec::new(),
                proof_warnings: Vec::new(),
                proof_measured: false,
                files: Vec::new(),
            },
            label: "Pi".into(),
            fact_changes: Vec::new(),
            fact_changes_confirmed: false,
            confirmed_facts: Vec::new(),
            excluded: [1].into_iter().collect(),
            view: crate::diff_view::DiffViewState::default(),
            open: false,
            locate: None,
        });
        assert_eq!(
            pi_base(&doc),
            "第一段改。\n\n中间甲不变。\n\n第二段原样。\n\n中间乙不变。\n\n第三段改。",
            "未采纳时下一轮以排除块之后的候选稿为基准"
        );
        // 部分采纳 / 正文被改动后，提案过期，下一轮回到真实正文。
        doc.generated_markdown = "用户自己改过的正文。".into();
        assert_eq!(pi_base(&doc), "用户自己改过的正文。");
    }

    #[test]
    fn first_new_fact_flags_only_changes_outside_the_confirmed_list() {
        let confirmed = vec![FactChange {
            kind: FactKind::DateTime,
            value: "2025年10月1日".into(),
            change: FactChangeKind::Removed,
        }];
        let merged = vec![
            confirmed[0].clone(),
            FactChange {
                kind: FactKind::Unit,
                value: "某某局".into(),
                change: FactChangeKind::Added,
            },
        ];
        assert_eq!(first_new_fact(&merged, &confirmed), Some(&merged[1]));
        assert_eq!(first_new_fact(&merged[..1], &confirmed), None);
        // 同值不同方向也算清单之外。
        let opposite = vec![FactChange {
            change: FactChangeKind::Added,
            ..confirmed[0].clone()
        }];
        assert_eq!(first_new_fact(&opposite, &confirmed), Some(&opposite[0]));
    }
}
