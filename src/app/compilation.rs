//! 文件汇编：把勾选的稿件按列表顺序编译、合并成一份内存 PDF，打开后可打印。
//!
//! 后台任务统一交给 `spawn_guarded_task`（带 `WorkspaceGuard`），成品字节直接进
//! 内存预览，不写明文临时文件。

use crate::app::GongwenApp;
use crate::manuscript::ManuscriptStore;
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
        let count = ids.len();
        self.status = format!("正在编译并合并 {count} 篇稿件…");
        self.spawn_guarded_task(
            ctx,
            move || build_compilation(&db_path, &ids, &vocabulary, &fonts, numbering),
            move |app, result| match result {
                Ok((pdf_bytes, sensitivity)) => {
                    app.open_pdf_memory(
                        -(app.next_pdf_key as i64) - 1,
                        COMPILATION_TITLE.into(),
                        pdf_bytes,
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

/// 按给定稿件顺序逐篇排版再合并成一份 PDF；返回合并字节与各篇密级集合算出的敏感性。
fn build_compilation(
    db_path: &std::path::Path,
    ids: &[i64],
    vocabulary: &[crate::models::VocabularyEntry],
    fonts: &crate::models::FontConfig,
    numbering: crate::models::NumberingConfig,
) -> Result<(Vec<u8>, crate::export::pipeline::policy::Sensitivity)> {
    if ids.len() < 2 {
        bail!("至少需要两篇稿件");
    }
    let store = ManuscriptStore::open(db_path)?;
    let display = UnitDisplay::new(vocabulary);
    let (fonts, _warnings) = crate::system_fonts::resolve(fonts);
    let mut parts = Vec::with_capacity(ids.len());
    let mut markings = Vec::with_capacity(ids.len());
    for id in ids {
        let record = store
            .get_for_editor(*id)?
            .with_context(|| format!("稿件 {id} 不存在"))?;
        let marking = record.snapshot.security_marking().0.to_owned();
        let outcome = crate::export::compile_pdf(
            &record.snapshot,
            &record.content_markdown,
            &display,
            &fonts,
            &numbering,
            &ElementMarks::default(),
        )
        .with_context(|| format!("《{}》编译失败", record.title))?;
        parts.push(outcome.pdf);
        markings.push(marking);
    }
    let sensitivity = crate::export::pipeline::policy::Sensitivity::from_markings(
        markings.iter().map(String::as_str),
    );
    let merged = crate::manuscript_io::send_package::merge_pdfs(&parts)?;
    Ok((merged.bytes, sensitivity))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compilation_requires_two_ids_before_touching_database() {
        let err = build_compilation(
            std::path::Path::new("/nonexistent/gongwen-compilation-test/manuscripts.db"),
            &[7],
            &[],
            &crate::models::FontConfig::default(),
            crate::models::NumberingConfig::default(),
        )
        .expect_err("一篇稿件不能汇编");
        assert!(err.to_string().contains("至少需要两篇稿件"), "{err:#}");
    }
}
