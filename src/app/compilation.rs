//! 文件汇编：把勾选的稿件按列表顺序编译、合并成一份内存 PDF，打开后可打印。
//!
//! 批次计划走 `platform::render::BatchPlan`，逐项渲染成 `Artifact` 后再合并；
//! 后台任务统一交给 `TaskCenter`（带 `WorkspaceGuard`）。目前批次不启用目录与
//! 连续页码，计划里显式请求时直接拒绝，避免静默忽略。

use crate::app::GongwenApp;
use crate::manuscript::ManuscriptStore;
use crate::platform::render::{
    Artifact, BatchPlan, OutputFormat, Protection, RenderOptions, RenderPlan, SourceRef,
};
use crate::units::UnitDisplay;
use crate::visual_diff::ElementMarks;
use anyhow::{Context, Result, bail};
use eframe::egui;

/// 汇编成品在界面上的显示名。
pub(crate) const COMPILATION_TITLE: &str = "文件汇编";

impl GongwenApp {
    pub(crate) fn start_file_compilation(&mut self, ctx: &egui::Context) {
        let ids = self
            .manuscript_rows
            .iter()
            .filter(|row| self.manuscript_selected.contains(&row.id))
            .map(|row| row.id)
            .collect::<Vec<_>>();
        if ids.len() < 2 {
            self.status = "至少勾选两篇稿件再合并。".into();
            return;
        }
        let db_path = match crate::storage::manuscript_db_path() {
            Ok(path) => path,
            Err(error) => {
                self.status = format!("无法定位稿件库：{error:#}");
                return;
            }
        };
        let vocabulary = self.config.vocabulary.clone();
        let fonts = self.config.fonts.clone();
        let numbering = self.config.numbering;
        let plan = BatchPlan::manuscripts(ids, RenderOptions::default(), Protection::Plain);
        let count = plan.items.len();
        self.status = format!("正在编译并合并 {count} 篇稿件…");
        self.spawn_guarded_task(
            ctx,
            move || build_compilation(&db_path, &plan, &vocabulary, &fonts, numbering),
            move |app, result| match result {
                Ok((artifact, sensitivity)) => {
                    app.open_pdf_memory(
                        -(app.next_pdf_key as i64) - 1,
                        COMPILATION_TITLE.into(),
                        artifact.bytes,
                        sensitivity,
                    );
                }
                Err(error) => app.status = format!("合并失败：{error:#}"),
            },
            |app, _| {
                app.status = "工作区已切换或锁定，已放弃文件汇编结果。".into();
            },
        );
    }
}

fn build_compilation(
    db_path: &std::path::Path,
    plan: &BatchPlan,
    vocabulary: &[crate::models::VocabularyEntry],
    fonts: &crate::models::FontConfig,
    numbering: crate::models::NumberingConfig,
) -> Result<(Artifact, crate::export::pipeline::policy::Sensitivity)> {
    let ids = plan.manuscript_ids();
    if ids.len() < 2 {
        bail!("至少需要两篇稿件");
    }
    if ids.len() != plan.items.len() {
        bail!("文件汇编批次只接受稿件来源");
    }
    if plan.with_toc || plan.items.iter().any(|item| item.options.with_toc) {
        bail!("文件汇编暂未启用目录");
    }
    if plan.items.iter().any(|item| item.options.page_numbers) {
        bail!("文件汇编暂未启用连续页码");
    }
    let store = ManuscriptStore::open(db_path)?;
    let display = UnitDisplay::new(vocabulary);
    let (fonts, _warnings) = crate::system_fonts::resolve(fonts);
    let mut artifacts = Vec::with_capacity(plan.items.len());
    let mut markings = Vec::with_capacity(plan.items.len());
    for item in &plan.items {
        let (artifact, marking) = render_item(&store, item, &display, &fonts, &numbering)?;
        markings.push(marking);
        artifacts.push(artifact);
    }
    let parts = artifacts
        .into_iter()
        .map(|artifact| artifact.bytes)
        .collect::<Vec<_>>();
    let sensitivity = crate::export::pipeline::policy::Sensitivity::from_markings(
        markings.iter().map(String::as_str),
    );
    let merged = crate::manuscript_io::send_package::merge_pdfs(&parts)?;
    Ok((
        Artifact {
            bytes: merged.bytes,
            file_name: format!("{COMPILATION_TITLE}.pdf"),
            pages: Some(merged.total_pages as u32),
        },
        sensitivity,
    ))
}

fn render_item(
    store: &ManuscriptStore,
    item: &RenderPlan,
    display: &UnitDisplay,
    fonts: &crate::models::FontConfig,
    numbering: &crate::models::NumberingConfig,
) -> Result<(Artifact, String)> {
    let id = match &item.source {
        SourceRef::Manuscript(id) => *id,
        _ => bail!("文件汇编批次只接受稿件来源"),
    };
    if item.format != OutputFormat::Pdf {
        bail!("文件汇编只支持 PDF 输出");
    }
    let record = store
        .get_for_editor(id)?
        .with_context(|| format!("稿件 {id} 不存在"))?;
    let marking = record.snapshot.security_marking().0.to_owned();
    let outcome = crate::export::compile_pdf(
        &record.snapshot,
        &record.content_markdown,
        display,
        fonts,
        numbering,
        &ElementMarks::default(),
    )
    .with_context(|| format!("《{}》编译失败", record.title))?;
    Ok((
        Artifact {
            bytes: outcome.pdf,
            file_name: format!("{}.pdf", record.title),
            pages: Some(outcome.pages as u32),
        },
        marking,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::render::Protection;

    #[test]
    fn compilation_plan_preserves_order_and_pdf_options() {
        let plan =
            BatchPlan::manuscripts(vec![7, 3, 9], RenderOptions::default(), Protection::Plain);
        assert_eq!(plan.manuscript_ids(), vec![7, 3, 9]);
        assert!(!plan.with_toc);
        for item in &plan.items {
            assert_eq!(item.format, OutputFormat::Pdf);
            assert_eq!(item.options.copies, 1);
            assert!(!item.options.with_toc);
            assert!(!item.options.page_numbers);
        }
    }
}
