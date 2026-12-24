//! 花脸稿：两版正文经视觉 diff 引擎比较，标注层序列化成带哨兵的 Markdown，
//! 交给现有导出器出 PDF / Word。
//!
//! 花脸稿是送签用的纸：**删掉的字留在原位画红色直删除线，新增的字就地套
//! 蓝色方框**（docs/version-diff-redesign.md 需求结论第 10 条），领导一眼
//! 就能看出这一稿动了哪儿。它和屏幕上的版本对照是两回事——对照是左右分栏，
//! 各看各的；花脸稿只有一张纸，增删必须交织在同一段里。
//!
//! 实现上不走「往源码里插哨兵」的老路：哨兵在**解析后**由视觉模型重新生成
//! 的标注稿里注入（见 `visual_diff`），标题、表格、公式都能安全携带标记，
//! 一切就地标注，不再附「花脸稿说明」页。PDF 由 Typst 模板按片段上的标注直接
//! 画；研究报告的 Word 由 mdx 转换器生成，哨兵原样穿过转换，产物落地后由
//! `visual_diff::postprocess` 换成删除线 / 边框。

use crate::export;
use crate::models::{DraftInput, FontConfig, NumberingConfig};
use crate::units::UnitDisplay;
use crate::visual_diff;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// 一份生成好的花脸稿。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RedlineDoc {
    /// 带哨兵的 Markdown，直接交给 `export` 的导出器。
    pub markdown: String,
    /// 标注稿里每个块的来历，版本对照据此在预览与代码 diff 之间互跳。
    pub(crate) spans: Vec<visual_diff::MarkedSpan>,
    /// 公文要素的就地标注（版头 / 版记）：旧值删除线、新值加框，整字段替换。
    /// 正文没动、只改要素时 `markdown` 不带哨兵，标注全在这里。
    pub(crate) elements: visual_diff::ElementMarks,
}

impl RedlineDoc {
    /// 有没有任何改动。两版完全一致时花脸稿没有意义，调用方据此提示用户。
    /// 要素改动也算——正文一字未动、只改密级或日期的稿子同样要能出花脸稿。
    pub fn is_empty(&self) -> bool {
        !self
            .markdown
            .chars()
            .any(crate::export::is_redline_sentinel)
            && self.elements.is_empty()
    }
}

/// 生成花脸稿。`old` 是旧版正文，`new` 是新版正文，方向与版本对照一致。
///
/// 标注层附着在新版视觉块上：词级比较 + 归并、段落移动、编号顺移不标、
/// 表格逐格、公式整体（见 `visual_diff` 模块头注释的规则清单）。公文要素
/// 不在正文里，这个入口不带要素对照（要素标注见 [`build_with_inputs`]）。
#[allow(dead_code)] // 不带要素对照的兼容入口，测试使用。
pub fn build(old: &str, new: &str) -> RedlineDoc {
    build_with_elements(old, new, visual_diff::ElementMarks::default())
}

/// 生成花脸稿：正文走视觉 diff，公文要素按新旧两版 `DraftInput` 就地标注
/// （方案需求第 9 条）。要素的显示值与三处渲染同源（`export::element_display`），
/// 预览版留白两侧一致时不产生标注。
pub fn build_with_inputs(
    old: &str,
    new: &str,
    old_input: &DraftInput,
    new_input: &DraftInput,
    display: &UnitDisplay,
) -> RedlineDoc {
    let elements = visual_diff::element_marks(old_input, new_input, display);
    build_with_elements(old, new, elements)
}

fn build_with_elements(old: &str, new: &str, elements: visual_diff::ElementMarks) -> RedlineDoc {
    let overlay = visual_diff::diff_documents(
        &visual_diff::DocumentModel::from_markdown(old),
        &visual_diff::DocumentModel::from_markdown(new),
    );
    let (markdown, spans) = visual_diff::to_marked_markdown_with_spans(&overlay);
    RedlineDoc {
        markdown,
        spans,
        elements,
    }
}

/// 要导出哪些格式。至少选一个，调用方保证。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RedlineFormats {
    pub pdf: bool,
    pub docx: bool,
}

/// 在内存中生成花脸稿逻辑文件 `(相对路径名, 明文字节)`，由统一导出会话负责封装与落盘。
///
/// 复用定稿那条导出链路：同一个 `.cls`、同一套字体和版心，所以花脸稿看起来就是
/// 这份公文本身，只是多了增删标记。唯一的不同是文件名带 `-花脸稿`，且落在自己的
/// 相对子路径里，不会和定稿混在一起被误发。研究报告的 Word 走 mdx 转换器，标记在产物
/// 生成后注入；PDF 由 Typst 模板直接画删除线与新增框。
pub fn render_files(
    input: &DraftInput,
    doc: &RedlineDoc,
    formats: RedlineFormats,
    display: &UnitDisplay,
    fonts: &FontConfig,
    numbering: &NumberingConfig,
) -> Result<Vec<(String, Vec<u8>)>> {
    if crate::storage::writes_blocked() {
        anyhow::bail!("工作区正在锁定或切换，已取消导出");
    }
    let root = Path::new("redline-memory-export");
    let (result, mut outputs) = mdx::memory_files::capture_outputs(|| {
        write_files(root, input, doc, formats, display, fonts, numbering)
    });
    let paths = result?;
    let mut entries = Vec::with_capacity(paths.len());
    for path in paths {
        let rel = path.strip_prefix(root).unwrap_or(&path);
        let name = rel.to_string_lossy().replace('\\', "/");
        let bytes = outputs
            .remove(&path)
            .with_context(|| format!("内存中缺少花脸稿产物：{name}"))?;
        entries.push((name, bytes));
    }
    Ok(entries)
}

fn write_files(
    output_dir: &Path,
    input: &DraftInput,
    doc: &RedlineDoc,
    formats: RedlineFormats,
    display: &UnitDisplay,
    fonts: &FontConfig,
    numbering: &NumberingConfig,
) -> Result<Vec<PathBuf>> {
    let markdown = &doc.markdown;
    // 标题取自正文 H1，哨兵已在生成时避开标题语法位置，这里再兜一层底：
    // 文件名里绝不能出现私用区字符。
    let title = export::strip_redline(&export::document_title(input, markdown));
    let stem = format!("{}-花脸稿", export::safe_filename(&title));
    let dir = output_dir.join(&stem);
    if !mdx::memory_files::output_is_captured() {
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("无法创建花脸稿目录：{}", dir.display()))?;
    }

    let mut files = Vec::new();
    if formats.docx {
        let path = dir.join(format!("{stem}.docx"));
        if input.kind.is_research() {
            export::write_docx_research(&path, input, markdown, numbering)?;
            visual_diff::redline_research_docx(&path)?;
        } else {
            export::write_docx_with_numbering(
                &path,
                input,
                markdown,
                display,
                fonts,
                numbering,
                &doc.elements,
            )?;
        }
        files.push(path);
    }
    if formats.pdf {
        let pdf = export::write_pdf_for_kind(
            &dir,
            &stem,
            input,
            markdown,
            display,
            fonts,
            numbering,
            &doc.elements,
        )
        .with_context(|| "花脸稿 PDF 排版失败".to_string())?;
        files.push(pdf);
    }
    Ok(files)
}

/// 花脸稿打印预览在缓存目录下的根目录名。
const REDLINE_PREVIEW_ROOT: &str = "redline-preview";

/// 花脸稿打印预览目录：缓存目录 + 按数据槽位分开（`real` / `decoy`）。
///
/// 槽位 → 预览子目录名。
#[cfg(test)]
fn preview_slot_name(slot: crate::storage::DataSlot) -> &'static str {
    match slot {
        crate::storage::DataSlot::Real => "real",
        crate::storage::DataSlot::Decoy => "decoy",
    }
}

/// 清掉本次应用管理的全部花脸稿打印预览（两个槽位一起清，含《份号清单.txt》）。
///
/// 预览 PDF 是没有加密的正文，锁定、退出、启动时都该清干净。只删缓存目录下这个
/// 固定根目录，不碰缓存里的其他东西；失败只忽略，不该影响锁定流程。
pub(crate) fn purge_redline_previews() {
    let Ok(cache) = crate::storage::cache_dir() else {
        return;
    };
    purge_redline_previews_in(&cache.join(REDLINE_PREVIEW_ROOT));
}

/// [`purge_redline_previews`] 的可测试入口：显式指定预览根目录。
fn purge_redline_previews_in(root: &Path) {
    let _ = std::fs::remove_dir_all(root);
}

/// 预览文件一律原子写（Unix 0600）：预览目录在缓存里，不能默认 0644 摊着。
#[cfg(test)]
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    crate::storage::atomic_write(path, |file| {
        use std::io::Write as _;
        file.write_all(bytes)?;
        Ok(())
    })
    .with_context(|| format!("无法写入花脸稿打印预览：{}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::strip_redline;
    use crate::export::{REDLINE_ADD_CLOSE, REDLINE_ADD_OPEN, REDLINE_DEL_CLOSE, REDLINE_DEL_OPEN};

    /// 把哨兵换成好读的记号，断言起来直观：删除 ~…~、新增 […]。
    fn readable(text: &str) -> String {
        text.chars()
            .map(|ch| match ch {
                REDLINE_DEL_OPEN | REDLINE_DEL_CLOSE => "~".to_string(),
                REDLINE_ADD_OPEN => "[".to_string(),
                REDLINE_ADD_CLOSE => "]".to_string(),
                other => other.to_string(),
            })
            .collect()
    }

    #[test]
    fn an_unchanged_document_produces_no_marks() {
        let text = "第一段。\n\n第二段。";
        let doc = build(text, text);
        assert!(doc.is_empty());
        assert_eq!(doc.markdown, text);
    }

    /// 打印预览件：原子写（Unix 0600）、按槽位分目录，清理由
    /// [`purge_redline_previews`] 负责（两个槽位的目录一起清，含《份号清单.txt》）。
    #[test]
    fn redline_previews_are_private_and_purged() {
        // 真实槽与诱饵槽各一个子目录名，互不混放。
        assert_ne!(
            preview_slot_name(crate::storage::DataSlot::Real),
            preview_slot_name(crate::storage::DataSlot::Decoy)
        );

        let root = tempfile::tempdir().expect("临时目录");
        let preview_root = root.path().join(REDLINE_PREVIEW_ROOT);
        let real = preview_root.join("real").join("关于××的请示-花脸稿");
        std::fs::create_dir_all(&real).expect("建预览目录");
        let pdf = real.join("关于××的请示-花脸稿.pdf");
        write_private(&pdf, b"%PDF-1.7\n").expect("写预览 PDF");
        let roster = real.join("关于××的请示-花脸稿.份号清单.txt");
        write_private(&roster, "份号：1".as_bytes()).expect("写份号清单");
        // 诱饵槽的预览也要一起清掉，锁定后不能留下另一套系统的明文。
        let decoy = preview_root.join("decoy").join("x-花脸稿");
        std::fs::create_dir_all(&decoy).expect("建诱饵预览目录");
        std::fs::write(decoy.join("x-花脸稿.pdf"), b"%PDF-1.7\n").expect("写诱饵副本");

        assert!(pdf.is_file() && roster.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&pdf), 0o600, "预览 PDF 只给自己读写");
            assert_eq!(mode(&roster), 0o600, "份号清单只给自己读写");
        }

        purge_redline_previews_in(&preview_root);
        assert!(!preview_root.exists(), "清完整个预览根目录都不该在");
        // 幂等：目录本来就不在也不报错。
        purge_redline_previews_in(&preview_root);
    }

    #[test]
    fn element_only_changes_still_produce_a_redline() {
        // 正文一字未动、只改密级：花脸稿要有——要素标注在 RedlineDoc.elements，
        // 正文的 markdown 仍不带哨兵（要素不进正文，就地标注在版头）。
        use crate::models::TemplateKind;
        let text = "第一段。";
        let mut old = DraftInput {
            kind: TemplateKind::OfficialLetter,
            ..DraftInput::default()
        };
        old.profile.security_level.clear();
        old.profile.security_period.clear();
        let mut new = old.clone();
        new.profile.security_level = "秘密".into();
        new.profile.security_period = "10年".into();
        let display = UnitDisplay::new(&[]);
        let doc = build_with_inputs(text, text, &old, &new, &display);
        assert!(!doc.is_empty(), "要素改动也算改动");
        assert_eq!(doc.markdown, text, "正文没动，markdown 原样");
        assert_eq!(
            doc.elements.security().change(),
            Some(("", "秘密★10年")),
            "密级整字段替换"
        );
    }

    #[test]
    fn a_rewritten_paragraph_interleaves_both_versions() {
        let doc = build(
            "同意你单位关于报送情况的请示。",
            "同意你单位关于开展检查的请示。",
        );
        assert_eq!(
            readable(&doc.markdown),
            "同意你单位关于~报送情况~[开展检查]的请示。"
        );
    }

    #[test]
    fn stripping_the_marks_gives_back_clean_text() {
        // 花脸稿去掉标记后应当是新版文本，且不能残留哨兵字符：它们一旦漏进
        // 标题或文件名，纸上就是缺字符。
        let doc = build("原来的表述。", "修改后的表述。");
        let clean = strip_redline(&doc.markdown);
        // 摘掉的只是哨兵：删掉的旧字仍占版面（花脸稿比定稿长的原因），
        // 与新增的文字交织在同一句里；哨兵一个不留。
        assert!(clean.contains("修改后的表述。"), "新文字在：{clean}");
        assert!(clean.contains("原来"), "删掉的旧字留在原位：{clean}");
        assert!(!clean.contains('\u{E000}') && !clean.contains('\u{E003}'));
    }

    #[test]
    fn a_whole_new_paragraph_is_boxed() {
        let doc = build("第一段。", "第一段。\n\n新增的第二段。");
        assert_eq!(readable(&doc.markdown), "第一段。\n\n[新增的第二段。]");
    }

    #[test]
    fn a_deleted_paragraph_stays_on_the_page_with_a_strike() {
        let doc = build("第一段。\n\n多余的第二段。", "第一段。");
        assert_eq!(readable(&doc.markdown), "第一段。\n\n~多余的第二段。~");
    }

    #[test]
    fn markdown_prefixes_stay_outside_the_marks() {
        // 标记跑到 `- ` 前面，这一行就不再是列表项了。
        let doc = build("- 原来的条目", "- 改过的条目");
        assert!(doc.markdown.starts_with("1. "), "编号前缀必须留在标记外面");
        // 列表项末尾标点只在显式保存时整篇判断；花脸稿不改写这项标点。
        assert_eq!(readable(&doc.markdown), "1. ~原来~[改过]的条目");
    }

    #[test]
    fn heading_changes_are_marked_in_place() {
        // 新样式：标题也就地标注（旧实现是列入「花脸稿说明」）。
        let doc = build("## 报送内容\n\n正文。", "## 报送要求\n\n正文。");
        let marked = readable(&doc.markdown);
        assert!(
            marked.contains("## 报送~内容~[要求]"),
            "标题就地标注：{marked}"
        );
        assert!(!marked.contains("花脸稿说明"), "不再有说明页：{marked}");
    }

    #[test]
    fn table_cells_are_marked_in_place_and_the_grid_survives() {
        let doc = build(
            "| 事项 | 时限 |\n| --- | --- |\n| 备案 | 8月 |",
            "| 事项 | 时限 |\n| --- | --- |\n| 备案 | 9月 |",
        );
        let marked = readable(&doc.markdown);
        // 日期是整体 token：整格删旧插新。
        assert!(marked.contains("~8月~[9月]"), "单元格应就地标注：{marked}");
        assert!(marked.contains("| 备案 |"), "未改的格子不该动：{marked}");
        assert!(marked.contains("| --- | --- |"), "分隔行不能被动：{marked}");
        assert_eq!(marked.lines().count(), 3, "不该有空行插进表里：{marked}");
        assert!(marked.lines().all(
            |line| line.trim_start_matches(['~', '[', '|']).starts_with('|')
                || line.trim_start_matches(['~', '[']).starts_with("事项")
                || line.contains('|')
        ));
    }

    #[test]
    fn an_untouched_table_comes_through_byte_for_byte() {
        let table = "正文一段。\n\n| 事项 | 时限 |\n| --- | --- |\n| 备案 | 8月 |\n\n正文二段。";
        let doc = build(table, table);
        assert!(doc.is_empty());
        assert_eq!(doc.markdown, table, "未改动的表格必须原样过来");
    }

    #[test]
    fn a_table_with_a_different_column_count_replaces_the_whole_table() {
        // 列数变了逐格对不上号：整表删旧插新，不再有说明页。
        let doc = build(
            "| 事项 | 时限 |\n| --- | --- |\n| 备案 | 8月 |",
            "| 事项 | 时限 | 责任人 |\n| --- | --- | --- |\n| 备案 | 8月 | 张三 |",
        );
        let marked = readable(&doc.markdown);
        assert!(
            marked.contains("~备案~") && marked.contains("[张三]"),
            "整表删旧插新：{marked}"
        );
        assert!(!marked.contains("花脸稿说明"), "说明页已取消：{marked}");
    }

    #[test]
    fn a_deleted_heading_is_not_printed_as_a_heading() {
        // 删除的标题不排成标题行：编号会重复。它是原位置的一段删除线文字。
        let doc = build("## 将被删掉\n\n正文。", "正文。");
        let marked = readable(&doc.markdown);
        assert!(
            !marked.lines().any(|line| line.starts_with("## ~")),
            "删掉的标题不能照排成标题：{marked}"
        );
        assert!(
            marked.contains("~将被删掉~"),
            "文字留在原位画删除线：{marked}"
        );
    }
}

#[cfg(test)]
pub(crate) mod typst_tests {
    use super::*;
    use crate::models::TemplateProfile;

    /// 公文模板数据（JSON），字体名用占位：这里只看片段与标注，不排版。
    pub(crate) fn typst_json(input: &DraftInput, markdown: &str) -> String {
        let families = crate::typst_engine::FontFamilies {
            title: "t".into(),
            heading1: "h1".into(),
            heading2: "h2".into(),
            body: "b".into(),
            page_number: "p".into(),
            bold: None,
            page_number_latin: None,
            fallback: Vec::new(),
        };
        crate::export::typst::document_json(
            input,
            markdown,
            &UnitDisplay::new(&[]),
            &NumberingConfig::default(),
            &visual_diff::ElementMarks::default(),
            families,
        )
        .expect("模板数据")
    }

    /// 端到端：花脸稿 Markdown 走定稿那条导出链路，模板数据里必须是删除 / 新增
    /// 标注，而不是把哨兵字符原样漏进去——那在纸上就是缺字符。
    #[test]
    fn redline_markdown_becomes_marks_in_the_template_data() {
        let doc = build(
            "# 关于报送情况的函\n\n同意你单位关于报送情况的请示。",
            "# 关于报送情况的函\n\n同意你单位关于开展检查的请示。",
        );
        let mut input = DraftInput {
            kind: crate::models::TemplateKind::PlainDocument,
            ..Default::default()
        };
        input.profile = TemplateProfile::for_kind(input.kind);
        let data = typst_json(&input, &doc.markdown);
        assert!(data.contains(r#""m":"del""#), "缺少删除标记：{data}");
        assert!(data.contains(r#""m":"add""#), "缺少新增标记：{data}");
        assert!(
            !data.contains('\u{E000}') && !data.contains('\u{E002}'),
            "哨兵字符漏进了模板数据"
        );
    }

    /// 哨兵绝不能出现在模板数据里——它是私用区码位，字体里没有字形，印出来是
    /// 豆腐块。这条把哨兵**硬塞**进标题、各级小标题、表格、列表、附件标题等所有
    /// 位置，包括那些不做标记的路径，验证兜底过滤确实拦得住。将来谁新写一条
    /// 渲染路径忘了处理，这条会先炸。
    #[test]
    fn no_sentinel_can_reach_the_template_data_through_any_path() {
        use crate::export::{
            REDLINE_ADD_CLOSE, REDLINE_ADD_OPEN, REDLINE_DEL_CLOSE, REDLINE_DEL_OPEN,
        };
        let d0 = REDLINE_DEL_OPEN;
        let d1 = REDLINE_DEL_CLOSE;
        let a0 = REDLINE_ADD_OPEN;
        let a1 = REDLINE_ADD_CLOSE;
        let markdown = format!(
            "# 标题{d0}删{d1}里也塞\n\n<!-- [副标题] -->\n——副标题{a0}增{a1}与{d0}删{d1}\n\n## 二级{a0}增{a1}标题\n\n正文{d0}删{d1}与{a0}增{a1}。\n\n\
             - 列表{d0}删{d1}项\n\n1. 有序{a0}增{a1}项\n\n\
             | 表头{d0}删{d1} | 姓名 |\n| --- | --- |\n| 单元{a0}增{a1}格 | 李四 |\n\n\
             <!-- [附件] -->\n\n# 附件{d0}删{d1}标题\n\n附件正文{a0}增{a1}。"
        );
        for kind in [
            crate::models::TemplateKind::PlainDocument,
            crate::models::TemplateKind::OfficialLetter,
            crate::models::TemplateKind::WhitePaper,
            crate::models::TemplateKind::RedHeadApproval,
        ] {
            let input = DraftInput {
                kind,
                profile: TemplateProfile::for_kind(kind),
                ..Default::default()
            };
            let data = typst_json(&input, &markdown);
            for (name, ch) in [
                ("删除起", d0),
                ("删除止", d1),
                ("新增起", a0),
                ("新增止", a1),
            ] {
                assert!(!data.contains(ch), "{kind:?} 的模板数据里漏出了{name}哨兵");
            }
        }
    }

    /// 模板里的标记画法与样式约定一致：删除 = 红色直删除线，新增 = 蓝色方框
    /// （方案需求结论第 10 条）。模板编进二进制，这里直接查文本。
    #[test]
    fn the_templates_wire_the_mark_styles() {
        for (name, source) in [
            ("gongwen.typ", crate::typst_engine::TEMPLATE),
            ("research.typ", crate::typst_engine::RESEARCH_TEMPLATE),
        ] {
            assert!(source.contains("C00000"), "{name} 的删除必须是红 #C00000");
            assert!(source.contains("1F4E9E"), "{name} 的新增必须是蓝 #1F4E9E");
            assert!(source.contains("strike("), "{name} 的删除要画直删除线");
            assert!(source.contains("highlight("), "{name} 的新增要套框");
        }
    }

    /// 反向保证：没有花脸稿标记的普通稿件，模板数据里不该出现标注。
    /// 这条守着"改动不影响存量导出"。
    #[test]
    fn an_ordinary_document_gains_no_redline_marks() {
        let mut input = DraftInput {
            kind: crate::models::TemplateKind::PlainDocument,
            ..Default::default()
        };
        input.profile = TemplateProfile::for_kind(input.kind);
        let data = typst_json(&input, "# 普通公文\n\n这是一段普通正文，没有任何增删标记。");
        assert!(!data.contains(r#""m":"#), "{data}");
    }

    /// Word 侧同理：哨兵不能进 OOXML。docx 是 zip，直接读整个字节流找码位的
    /// UTF-8 编码就够——XML 里存的就是它。
    #[test]
    fn no_sentinel_can_reach_the_docx() {
        use crate::export::{REDLINE_ADD_OPEN, REDLINE_DEL_OPEN};
        let markdown = format!(
            "# 标题{d}删{c}\n\n<!-- [副标题] -->\n——副标题{a}增{b}与{d}删{c}\n\n正文{a}增{b}与{d}删{c}。\n\n| 表头{d}删{c} | 值 |\n| --- | --- |\n| 格{a}增{b} | 1 |",
            d = REDLINE_DEL_OPEN,
            c = crate::export::REDLINE_DEL_CLOSE,
            a = REDLINE_ADD_OPEN,
            b = crate::export::REDLINE_ADD_CLOSE,
        );
        let input = DraftInput {
            kind: crate::models::TemplateKind::PlainDocument,
            profile: TemplateProfile::for_kind(crate::models::TemplateKind::PlainDocument),
            ..Default::default()
        };
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("t.docx");
        export::write_docx(&path, &input, &markdown, &UnitDisplay::new(&[])).expect("写 docx");

        let bytes = std::fs::read(&path).expect("读 docx");
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("解包");
        for index in 0..zip.len() {
            use std::io::Read;
            let mut entry = zip.by_index(index).expect("条目");
            let name = entry.name().expect("条目名").into_owned();
            let mut buffer = String::new();
            if entry.read_to_string(&mut buffer).is_err() {
                continue; // 二进制条目（图片等）跳过
            }
            for ch in ['\u{E000}', '\u{E001}', '\u{E002}', '\u{E003}'] {
                assert!(!buffer.contains(ch), "{name} 里漏出了哨兵");
            }
        }
    }
}

#[cfg(test)]
mod consistency_tests {
    //! 一致性测试：同一份标注稿分别生成 DOCX run 序列与 PDF（Typst）片段序列，
    //! 两边的 `(文字, 类型)` 序列必须完全相同（方案 4.3 节：一份标注层喂
    //! 多处，从结构上保证「预览 = PDF = Word」）。
    //!
    //! 覆盖正文段、列表项、对齐行：三者在两条链路里都走
    //! `redline_chunks` → 片段标注 / 字符格式。标题与表格的标注在两边各有
    //! 专门的入口（`marked_runs`、逐格切块），由各自的单测把关。

    use super::build;
    use crate::export::body_runs;
    use crate::export::{MarkdownBlock, RedlineKind, parse_markdown};

    /// DOCX 侧：用真实的 `body_runs` 生成 run，再按 run 属性取回
    /// `(文字, 类型)`。删除 = 删除线，新增 = 字符边框。
    fn docx_sequence(markdown: &str) -> Vec<(String, RedlineKind)> {
        let mut seq = Vec::new();
        for block in parse_markdown(markdown) {
            let text = match &block {
                MarkdownBlock::Paragraph(text)
                | MarkdownBlock::OrderedListItem { text, .. }
                | MarkdownBlock::Aligned { text, .. } => text,
                _ => continue,
            };
            for run in &body_runs(text, None) {
                let text: String = run
                    .children
                    .iter()
                    .filter_map(|child| match child {
                        docx_rs::RunChild::Text(t) => Some(t.text.as_str()),
                        _ => None,
                    })
                    .collect();
                if text.is_empty() {
                    continue;
                }
                let kind = if run.run_property.strike.is_some() {
                    RedlineKind::Deleted
                } else if run.run_property.text_border.is_some() {
                    RedlineKind::Added
                } else {
                    RedlineKind::Same
                };
                push_merged(&mut seq, text, kind);
            }
        }
        seq
    }

    /// PDF 侧：用真实的 Typst 片段生成（`typst::runs::body_runs`），按片段上的标注
    /// 取回 `(文字, 类型)`。加粗、括号楷体是片段属性，不影响序列。
    fn typst_sequence(markdown: &str) -> Vec<(String, RedlineKind)> {
        let mut seq = Vec::new();
        for block in parse_markdown(markdown) {
            let text = match &block {
                MarkdownBlock::Paragraph(text)
                | MarkdownBlock::OrderedListItem { text, .. }
                | MarkdownBlock::Aligned { text, .. } => text,
                _ => continue,
            };
            for (text, kind) in typst_fragments(&crate::export::typst::runs::body_runs(text)) {
                push_merged(&mut seq, text, kind);
            }
        }
        seq
    }

    fn push_merged(seq: &mut Vec<(String, RedlineKind)>, text: String, kind: RedlineKind) {
        if text.is_empty() {
            return;
        }
        if let Some(last) = seq.last_mut()
            && last.1 == kind
        {
            last.0.push_str(&text);
            return;
        }
        seq.push((text, kind));
    }

    /// Typst 片段 → `(文字, 类型)`：`m` 是 `del` / `add`，间隙、占位片段没有文字。
    pub(super) fn typst_fragments(
        runs: &[crate::export::typst::data::Run],
    ) -> Vec<(String, RedlineKind)> {
        let mut out = Vec::new();
        for run in runs {
            let Some(text) = &run.t else {
                continue;
            };
            let kind = match run.m {
                Some("del") => RedlineKind::Deleted,
                Some("add") => RedlineKind::Added,
                _ => RedlineKind::Same,
            };
            push_merged(&mut out, text.clone(), kind);
        }
        out
    }

    #[test]
    fn docx_runs_and_typst_fragments_carry_the_same_marks() {
        let old = concat!(
            "请于8月10日前报送材料，逾期视为放弃。",
            "\n\n各单位要高度重视，加强组织领导。",
            "\n\n- 第一项工作。",
            "\n\n- 第二项工作。",
            "\n\n<!-- [居中] -->\n（联系人：张三）",
            "\n\n本通知自印发之日起施行。",
        );
        let new = concat!(
            "请于8月15日前报送材料，逾期视为自动放弃。",
            "\n\n各单位务必高度重视，切实加强组织领导。",
            "\n\n- 第一项工作。",
            "\n\n- 第二项工作。",
            "\n\n- 新增第三项工作。",
            "\n\n<!-- [居中] -->\n（联系人：李四）",
            "\n\n本通知自印发之日起施行。",
        );
        let doc = build(old, new);
        let docx = docx_sequence(&doc.markdown);
        let typst = typst_sequence(&doc.markdown);
        assert_eq!(
            docx,
            typst,
            "DOCX run 序列与 PDF 片段序列必须一致\nmarkdown:\n{}\ndocx: {docx:?}\npdf:  {typst:?}",
            crate::export::strip_redline(&doc.markdown),
        );
        // 第三方：预览的排版任务（方案 4.3「预览 = PDF = Word」）。
        let preview = crate::preview::marks::body_sequence(&doc.markdown);
        assert_eq!(docx, preview, "预览片段序列必须与 DOCX 一致：{preview:?}");
        // 序列里确实带着标注（不是两边都退化成全 Same 的假一致）。
        assert!(
            docx.iter().any(|(_, kind)| *kind == RedlineKind::Deleted)
                && docx.iter().any(|(_, kind)| *kind == RedlineKind::Added),
            "序列应包含删与增两类标记：{docx:?}"
        );
        // 括号内容在两边都触发楷体分段，分类型仍须一致。
        assert!(
            docx.iter().any(|(text, _)| text.contains('（')),
            "括号片段在序列里：{docx:?}"
        );
    }

    #[test]
    fn aligned_blocks_share_the_sequence_too() {
        // 对齐行单独走一条断言路径：标记跨居中 / 居右区时两边一致。
        let doc = build(
            "<!-- [居中] -->\n旧的第一行\n<!-- [居右] -->\n旧的第二行",
            "<!-- [居中] -->\n新的第一行\n<!-- [居右] -->\n新的第二行",
        );
        let docx = docx_sequence(&doc.markdown);
        let typst = typst_sequence(&doc.markdown);
        assert_eq!(docx, typst, "对齐行的双端序列一致：{docx:?}");
        let preview = crate::preview::marks::body_sequence(&doc.markdown);
        assert_eq!(docx, preview, "对齐行的预览序列一致：{preview:?}");
    }

    // ── 公文要素就地标注（方案需求第 9 条、规则 7）────────────────────────

    use crate::export::{is_redline_sentinel, marked_runs};
    use crate::models::{DraftInput, TemplateKind, TemplateProfile};
    use crate::units::UnitDisplay;
    use crate::visual_diff::{ElementMarks, element_marks};
    use std::io::Read;

    /// 一份六要素齐全的公函。
    fn element_input() -> DraftInput {
        let mut input = DraftInput {
            kind: TemplateKind::OfficialLetter,
            date: "2026年8月7日".into(),
            ..Default::default()
        };
        input.profile = TemplateProfile::for_kind(input.kind);
        input.profile.issuing_unit = "星海省教育厅".into();
        input.profile.recipient = "甲市教育局".into();
        input.profile.copies_to = "乙市教育局".into();
        input.profile.department_code = "星教函".into();
        input.profile.document_year = "2026".into();
        input.profile.document_number = "12".into();
        input.profile.signing_unit = "星海省教育厅".into();
        input.profile.security_level = "秘密".into();
        input.profile.security_period = "10年".into();
        input
    }

    /// 预览侧：把一段带哨兵文本喂给真实的 `append_marked_text`，取回序列。
    fn preview_element_sequence(text: &str) -> Vec<(String, RedlineKind)> {
        crate::preview::marks::element_sequence(text)
    }

    /// DOCX 侧：把一段带哨兵文本喂给真实的 `marked_runs`，按 run 属性取回序列。
    fn docx_element_sequence(text: &str) -> Vec<(String, RedlineKind)> {
        let mut seq = Vec::new();
        for run in &marked_runs(text, |text| docx_rs::Run::new().add_text(text)) {
            let text: String = run
                .children
                .iter()
                .filter_map(|child| match child {
                    docx_rs::RunChild::Text(t) => Some(t.text.as_str()),
                    _ => None,
                })
                .collect();
            if text.is_empty() {
                continue;
            }
            let kind = if run.run_property.strike.is_some() {
                RedlineKind::Deleted
            } else if run.run_property.text_border.is_some() {
                RedlineKind::Added
            } else {
                RedlineKind::Same
            };
            push_merged(&mut seq, text, kind);
        }
        seq
    }

    /// 三方一致性：同一组要素变化，每个「标注单元」的带哨兵文本分别过预览 /
    /// DOCX / PDF 三边的**真实**管线（`append_marked_text` / `marked_runs` /
    /// `typst::runs::marked_runs`），取出的 `(文字, 类型)` 序列必须完全相同。
    ///
    /// 粒度是标注单元：主送、抄送、密级、落款每行、成文日期与发文字号的每个
    /// 部件（日期与文号各分三段、中间夹着版式写死的年月日与〔〕号，
    /// 按部件标）。
    #[test]
    fn element_marks_agree_across_preview_docx_and_pdf() {
        let old = element_input();
        let mut new = old.clone();
        new.profile.recipient = "甲市教育局、乙市教育局".into();
        new.profile.copies_to = "丙市教育局".into();
        new.profile.security_level = "机密".into();
        new.profile.security_period = "5年".into();
        new.profile.signing_unit = "星海省人民政府".into();
        new.profile.document_number = "15".into();
        new.date = "2026年9月7日".into();

        let display = UnitDisplay::new(&[]);
        let marks = element_marks(&old, &new, &display);
        let mut checked = 0usize;
        for unit in marks.marked_units() {
            if !unit.chars().any(is_redline_sentinel) {
                continue;
            }
            checked += 1;
            let preview = preview_element_sequence(&unit);
            let docx = docx_element_sequence(&unit);
            let typst = typst_fragments(&crate::export::typst::runs::marked_runs(&unit));
            assert_eq!(docx, preview, "DOCX 与预览的要素标注序列不一致：{unit:?}");
            assert_eq!(typst, preview, "PDF 与预览的要素标注序列不一致：{unit:?}");
            assert!(
                preview
                    .iter()
                    .any(|(_, kind)| *kind == RedlineKind::Deleted)
                    && preview.iter().any(|(_, kind)| *kind == RedlineKind::Added),
                "单元里删、增都该出现：{unit:?} → {preview:?}"
            );
        }
        assert!(
            checked >= 6,
            "六个要素都改了，标注单元不该只有 {checked} 个"
        );
    }

    #[derive(Debug, Clone, Copy)]
    enum ElementField {
        Recipient,
        CopiesTo,
        Security,
        Number,
        Date,
        SigningUnit,
    }

    #[derive(Debug, Clone, Copy)]
    enum ElementChange {
        Cleared,
        Added,
        Modified,
    }

    fn populated_element_input(kind: TemplateKind) -> DraftInput {
        let mut input = DraftInput {
            kind,
            date: "2024年6月8日".into(),
            ..Default::default()
        };
        input.profile = TemplateProfile::for_kind(kind);
        input.profile.issuing_unit = "星海省教育厅".into();
        input.profile.recipient = "甲市教育局".into();
        input.profile.reporting_leaders = "张三".into();
        input.profile.copies_to = "丙市教育局".into();
        input.profile.department_code = "星教函".into();
        input.profile.document_year = "2025".into();
        input.profile.document_number = "7".into();
        input.profile.signing_unit = "星海省教育厅".into();
        input.profile.security_level = "秘密".into();
        input.profile.security_period = "10年".into();
        input
    }

    fn clear_element_input(input: &mut DraftInput) {
        input.date.clear();
        input.profile.issuing_unit.clear();
        input.profile.recipient.clear();
        input.profile.reporting_leaders.clear();
        input.profile.copies_to.clear();
        input.profile.department_code.clear();
        input.profile.document_year.clear();
        input.profile.document_number.clear();
        input.profile.signing_unit.clear();
        input.profile.security_level.clear();
        input.profile.security_period.clear();
    }

    fn element_pair(kind: TemplateKind, change: ElementChange) -> (DraftInput, DraftInput) {
        let mut old = populated_element_input(kind);
        let mut new = populated_element_input(kind);
        match change {
            ElementChange::Cleared => clear_element_input(&mut new),
            ElementChange::Added => clear_element_input(&mut old),
            ElementChange::Modified => {
                new.date = "2026年7月9日".into();
                new.profile.issuing_unit = "星海省人民政府".into();
                new.profile.recipient = "乙市教育局".into();
                new.profile.reporting_leaders = "李四".into();
                new.profile.copies_to = "丁市教育局".into();
                new.profile.department_code = "星教办".into();
                new.profile.document_year = "2027".into();
                new.profile.document_number = "9".into();
                new.profile.signing_unit = "星海省人民政府".into();
                new.profile.security_level = "机密".into();
                new.profile.security_period = "5年".into();
            }
        }
        (old, new)
    }

    fn field_supported(kind: TemplateKind, field: ElementField) -> bool {
        match field {
            ElementField::Recipient => matches!(
                kind,
                TemplateKind::OfficialLetter
                    | TemplateKind::PhoneNotice
                    | TemplateKind::WhitePaper
                    | TemplateKind::RedHeadApproval
            ),
            ElementField::CopiesTo => kind == TemplateKind::OfficialLetter,
            ElementField::Security => kind != TemplateKind::ResearchReport,
            ElementField::Number => {
                matches!(
                    kind,
                    TemplateKind::OfficialLetter | TemplateKind::RedHeadApproval
                )
            }
            ElementField::Date | ElementField::SigningUnit => matches!(
                kind,
                TemplateKind::OfficialLetter
                    | TemplateKind::PhoneNotice
                    | TemplateKind::WhitePaper
                    | TemplateKind::RedHeadApproval
            ),
        }
    }

    fn field_marks_for(
        marks: &ElementMarks,
        field: ElementField,
    ) -> Vec<&crate::visual_diff::elements::FieldMark> {
        match field {
            ElementField::Recipient => vec![marks.recipient()],
            ElementField::CopiesTo => vec![marks.copies_to()],
            ElementField::Security => vec![marks.security()],
            ElementField::Number => marks.number().iter().collect(),
            ElementField::Date => match marks.date().parts() {
                Some(parts) => parts.into_iter().collect(),
                None => vec![marks.date().whole().expect("整串日期部件")],
            },
            ElementField::SigningUnit => marks.signing_units().iter().collect(),
        }
    }

    fn preview_element_output(
        input: &DraftInput,
        display: &UnitDisplay,
        marks: &ElementMarks,
    ) -> String {
        let ctx = eframe::egui::Context::default();
        crate::theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let raw = eframe::egui::RawInput {
            screen_rect: Some(eframe::egui::Rect::from_min_size(
                eframe::egui::Pos2::ZERO,
                eframe::egui::vec2(1000.0, 4000.0),
            )),
            ..Default::default()
        };
        let output = crate::test_support::run_ui(&ctx, raw, |ui| {
            crate::preview::official_preview(
                ui,
                input,
                display,
                "# 测试公文\n\n正文内容。\n",
                crate::preview::PreviewScale::zoom(Some(1.0)),
                None,
                false,
                &crate::models::NumberingConfig::default(),
                false,
                marks,
            );
        });
        fn collect_text(shape: &eframe::egui::epaint::Shape, out: &mut Vec<String>) {
            match shape {
                eframe::egui::epaint::Shape::Text(text) => {
                    out.push(text.galley.text().to_string());
                }
                eframe::egui::epaint::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect_text(shape, out);
                    }
                }
                _ => {}
            }
        }
        let mut text = Vec::new();
        for clipped in &output.shapes {
            collect_text(&clipped.shape, &mut text);
        }
        text.join("\n")
    }

    fn all_word_xml(path: &std::path::Path) -> String {
        let file = std::fs::File::open(path).expect("打开 DOCX");
        let mut archive = zip::ZipArchive::new(file).expect("读取 DOCX zip");
        let mut xml = String::new();
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).expect("读取 DOCX 部件");
            let name = entry.name().expect("读取 DOCX 部件名");
            if name.starts_with("word/") && name.ends_with(".xml") {
                entry.read_to_string(&mut xml).expect("读取 Word XML");
            }
        }
        xml
    }

    fn xml_run_has(xml: &str, text: &str, property: &str) -> bool {
        let mut offset = 0;
        while let Some(relative) = xml[offset..].find(text) {
            let index = offset + relative;
            let start = [xml[..index].rfind("<w:r>"), xml[..index].rfind("<w:r ")]
                .into_iter()
                .flatten()
                .max();
            let end = xml[index..].find("</w:r>").map(|end| index + end + 6);
            if let (Some(start), Some(end)) = (start, end)
                && xml[start..end].contains(property)
            {
                return true;
            }
            offset = index + text.len();
            if offset >= xml.len() {
                break;
            }
        }
        false
    }

    /// 人工实测：排出清空要素的公函 / 红头呈批件 PDF，并用 pdftotext
    /// 确认删除侧确实进入 PDF 文本层；运行环境需提供 pdftotext。
    #[test]
    #[ignore = "人工实测：编译 PDF 并抽取文字"]
    fn manual_cleared_element_pdf_text_probe() {
        use std::process::Command;

        let display = UnitDisplay::new(&[]);
        let fonts = crate::models::FontConfig::default();
        let numbering = crate::models::NumberingConfig::default();
        let dir = tempfile::tempdir().expect("临时目录");
        for (index, kind) in [TemplateKind::OfficialLetter, TemplateKind::RedHeadApproval]
            .into_iter()
            .enumerate()
        {
            let (old, new) = element_pair(kind, ElementChange::Cleared);
            let marks = element_marks(&old, &new, &display);
            let pdf = dir.path().join(format!("清空要素-{index}.pdf"));
            crate::export::write_pdf(
                &pdf,
                &new,
                "# 测试公文\n\n正文内容。\n",
                &display,
                &fonts,
                &numbering,
                &marks,
            )
            .expect("排版 PDF");
            let extracted = Command::new("pdftotext")
                .arg(&pdf)
                .arg("-")
                .output()
                .expect("运行 pdftotext");
            assert!(extracted.status.success(), "pdftotext 应成功");
            let text = String::from_utf8_lossy(&extracted.stdout);
            let compact = text
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>();

            for field in [
                ElementField::Recipient,
                ElementField::CopiesTo,
                ElementField::Security,
                ElementField::Number,
                ElementField::Date,
                ElementField::SigningUnit,
            ] {
                if !field_supported(kind, field) {
                    continue;
                }
                for mark in field_marks_for(&marks, field) {
                    let Some((old, _)) = mark.change() else {
                        continue;
                    };
                    let old = old
                        .chars()
                        .filter(|ch| !ch.is_whitespace())
                        .collect::<String>();
                    assert!(
                        compact.contains(&old),
                        "{kind:?} / {field:?}: PDF 文本层缺少删除值 {old:?}：{text}"
                    );
                }
            }
        }
    }
    /// 模板数据里有没有一段连续标注为 `mark`、文字包含 `text` 的片段（相邻同标注的
    /// 片段先接起来：中西文间隙、括号楷体会把一段文字切成几片）。
    fn typst_has_mark(data: &serde_json::Value, text: &str, mark: &str) -> bool {
        match data {
            serde_json::Value::Array(items) if items.iter().any(|v| v.get("t").is_some()) => {
                let mut current = String::new();
                for item in items {
                    match (
                        item.get("t").and_then(|v| v.as_str()),
                        item.get("m").and_then(|v| v.as_str()),
                    ) {
                        (Some(t), Some(m)) if m == mark => current.push_str(t),
                        (None, _) => {}
                        _ => {
                            if current.contains(text) {
                                return true;
                            }
                            current.clear();
                        }
                    }
                }
                current.contains(text) || items.iter().any(|v| typst_has_mark(v, text, mark))
            }
            serde_json::Value::Array(items) => items.iter().any(|v| typst_has_mark(v, text, mark)),
            serde_json::Value::Object(map) => map.values().any(|v| typst_has_mark(v, text, mark)),
            _ => false,
        }
    }

    fn placeholder_families() -> crate::typst_engine::FontFamilies {
        crate::typst_engine::FontFamilies {
            title: "t".into(),
            heading1: "h1".into(),
            heading2: "h2".into(),
            body: "b".into(),
            page_number: "p".into(),
            bold: None,
            page_number_latin: None,
            fallback: Vec::new(),
        }
    }

    /// 六要素 × 清空/新增/修改 × 所有含该版位的文种：校验 PDF 模板数据、Word XML
    /// 与 egui 全页绘制。红头呈批件没有抄送版位；电话通知、白头件等只校验其现有版位。
    #[test]
    fn element_change_matrix_keeps_marks_in_pdf_word_and_preview() {
        let kinds = [
            TemplateKind::OfficialLetter,
            TemplateKind::RedHeadApproval,
            TemplateKind::PhoneNotice,
            TemplateKind::WhitePaper,
            TemplateKind::PlainDocument,
            TemplateKind::MeetingAgenda,
        ];
        let fields = [
            ElementField::Recipient,
            ElementField::CopiesTo,
            ElementField::Security,
            ElementField::Number,
            ElementField::Date,
            ElementField::SigningUnit,
        ];
        let changes = [
            ElementChange::Cleared,
            ElementChange::Added,
            ElementChange::Modified,
        ];
        let display = UnitDisplay::new(&[]);
        let fonts = crate::models::FontConfig::default();
        let numbering = crate::models::NumberingConfig::default();
        let dir = tempfile::tempdir().expect("临时目录");
        let mut output_index = 0;

        for kind in kinds {
            for change in changes {
                let (old, new) = element_pair(kind, change);
                let marks = element_marks(&old, &new, &display);
                let docx_path = dir.path().join(format!("要素-{output_index}.docx"));
                output_index += 1;
                crate::export::write_docx_with_numbering(
                    &docx_path,
                    &new,
                    "# 测试公文\n\n正文内容。\n",
                    &display,
                    &fonts,
                    &numbering,
                    &marks,
                )
                .expect("生成 Word");
                let typst_data: serde_json::Value = serde_json::from_str(
                    &crate::export::typst::document_json(
                        &new,
                        "# 测试公文

正文内容。
",
                        &display,
                        &numbering,
                        &marks,
                        placeholder_families(),
                    )
                    .expect("模板数据"),
                )
                .unwrap();
                let word_xml = all_word_xml(&docx_path);
                let preview_text = preview_element_output(&new, &display, &marks);
                let mut checked_fields = 0;

                for field in fields {
                    if !field_supported(kind, field) {
                        continue;
                    }
                    let changed_units = field_marks_for(&marks, field)
                        .into_iter()
                        .filter_map(|mark| {
                            mark.change()
                                .map(|(old, new)| (mark.marked(), old.to_string(), new.to_string()))
                        })
                        .collect::<Vec<_>>();
                    assert!(
                        !changed_units.is_empty(),
                        "{kind:?} / {field:?} / {change:?} 应生成标注部件"
                    );
                    checked_fields += 1;

                    for (unit, old_value, new_value) in changed_units {
                        let preview = preview_element_sequence(&unit);
                        let docx = docx_element_sequence(&unit);
                        let typst_fragments =
                            typst_fragments(&crate::export::typst::runs::marked_runs(&unit));
                        assert_eq!(
                            docx, preview,
                            "{kind:?} / {field:?} / {change:?}: Word run 序列"
                        );
                        assert_eq!(
                            typst_fragments, preview,
                            "{kind:?} / {field:?} / {change:?}: PDF 片段序列"
                        );
                        assert!(
                            preview
                                .iter()
                                .any(|(_, kind)| *kind == RedlineKind::Deleted)
                                == matches!(
                                    change,
                                    ElementChange::Cleared | ElementChange::Modified
                                ),
                            "{kind:?} / {field:?} / {change:?}: 删除片段应符合变化类型：{preview:?}"
                        );
                        assert!(
                            preview.iter().any(|(_, kind)| *kind == RedlineKind::Added)
                                == matches!(change, ElementChange::Added | ElementChange::Modified),
                            "{kind:?} / {field:?} / {change:?}: 新增片段应符合变化类型：{preview:?}"
                        );
                        let deleted = preview
                            .iter()
                            .filter(|(_, kind)| *kind == RedlineKind::Deleted)
                            .map(|(text, _)| text.as_str())
                            .collect::<String>();
                        let added = preview
                            .iter()
                            .filter(|(_, kind)| *kind == RedlineKind::Added)
                            .map(|(text, _)| text.as_str())
                            .collect::<String>();
                        assert_eq!(
                            deleted, old_value,
                            "{kind:?} / {field:?}: PDF/Word/预览删除值"
                        );
                        assert_eq!(
                            added, new_value,
                            "{kind:?} / {field:?}: PDF/Word/预览新增值"
                        );

                        for (text, mark_kind) in &preview {
                            assert!(
                                preview_text.contains(text),
                                "{kind:?} / {field:?} / {change:?}: 预览绘制结果缺少 {text:?}"
                            );
                            let mark = match mark_kind {
                                RedlineKind::Deleted => "del",
                                RedlineKind::Added => "add",
                                RedlineKind::Same => unreachable!("标注部件不应有 Same"),
                            };
                            assert!(
                                typst_has_mark(&typst_data, text, mark),
                                "{kind:?} / {field:?} / {change:?}: PDF 模板数据缺少 {text:?}（{mark}）"
                            );
                            let property = match mark_kind {
                                RedlineKind::Deleted => "<w:strike",
                                RedlineKind::Added => "<w:bdr",
                                RedlineKind::Same => unreachable!("标注部件不应有 Same"),
                            };
                            assert!(
                                xml_run_has(&word_xml, text, property),
                                "{kind:?} / {field:?} / {change:?}: Word XML 中 {text:?} 缺少 {property}"
                            );
                        }
                    }
                }
                assert!(checked_fields > 0, "{kind:?} 至少应覆盖一个要素字段");
            }
        }
    }
    /// 要素没变时，三处输出与改动前逐字节相同：空标注与不带标注的同一调用
    /// 产出一致的 PDF 模板数据 / Word 部件，且不出现任何花脸稿标注。
    #[test]
    fn unchanged_elements_keep_the_plain_output_byte_for_byte() {
        let input = element_input();
        let display = UnitDisplay::new(&[]);
        let marks = element_marks(&input, &input, &display);
        assert!(marks.is_empty(), "两侧同一个 DraftInput 就该是空标注");

        // 预览：没变时「带哨兵文本」就是原始显示值本身，过管线全是 Same。
        let security = crate::export::element_display::security_display(&input).expect("标了密级");
        assert_eq!(marks.security().marked(), security);
        let recipient = crate::export::element_display::addressee_display(&input, &display);
        assert_eq!(marks.recipient().marked(), recipient);
        for (text, kind) in preview_element_sequence(&marks.security().marked()) {
            assert_eq!(kind, RedlineKind::Same, "没变就不该有标记：{text:?}");
        }

        let markdown = "# 测试函\n\n正文一段。\n";
        let fonts = crate::models::FontConfig::default();
        let numbering = crate::models::NumberingConfig::default();
        let dir = tempfile::tempdir().expect("临时目录");

        let families = || crate::typst_engine::FontFamilies {
            title: "t".into(),
            heading1: "h1".into(),
            heading2: "h2".into(),
            body: "b".into(),
            page_number: "p".into(),
            bold: None,
            page_number_latin: None,
            fallback: Vec::new(),
        };
        let a = crate::export::typst::document_json(
            &input,
            markdown,
            &display,
            &numbering,
            &marks,
            families(),
        )
        .expect("模板数据");
        let b = crate::export::typst::document_json(
            &input,
            markdown,
            &display,
            &numbering,
            &ElementMarks::default(),
            families(),
        )
        .expect("模板数据");
        assert_eq!(a, b, "空标注必须与定稿导出逐字节相同");
        assert!(!a.contains(r#""m":"#), "没变就不该有花脸稿标注：{a}");
        // 要素仍是原生取值。
        for expected in ["秘密", "星教函", "12"] {
            assert!(a.contains(expected), "模板数据里应保留 {expected}：{a}");
        }

        let docx_with = dir.path().join("有标注.docx");
        let docx_without = dir.path().join("无标注.docx");
        crate::export::write_docx_with_numbering(
            &docx_with, &input, markdown, &display, &fonts, &numbering, &marks,
        )
        .expect("写 Word");
        crate::export::write_docx_with_numbering(
            &docx_without,
            &input,
            markdown,
            &display,
            &fonts,
            &numbering,
            &ElementMarks::default(),
        )
        .expect("写 Word");
        assert_eq!(
            zip_text(&docx_with, "word/document.xml"),
            zip_text(&docx_without, "word/document.xml"),
            "空标注的 Word 正文部件必须与定稿导出逐字节相同"
        );
    }

    fn zip_text(path: &std::path::Path, entry: &str) -> String {
        let file = std::fs::File::open(path).expect("打开 docx");
        let mut archive = zip::ZipArchive::new(file).expect("读 zip");
        let mut text = String::new();
        archive
            .by_name(entry)
            .expect("找部件")
            .read_to_string(&mut text)
            .expect("读部件");
        text
    }

    /// 人工实测探针（`cargo test -- --ignored`）：真排公函与
    /// 红头呈批件的花脸稿 PDF，再把首页 / 末页栅格化成 PNG 供人眼核对要素处的
    /// 删除线与新增框（压字、红头字距、落款右对齐）。产物落在
    /// `tmp/element-marks-full/`。第 ② 期实测已跑通（公函 1 页、呈批件 2 页）。
    #[test]
    #[ignore = "人工实测：真编译 PDF 并栅格化"]
    fn manual_element_pdf_full_probe() {
        use crate::models::FontConfig;
        let out = std::path::PathBuf::from("tmp/element-marks-full");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let display = UnitDisplay::new(&[]);
        let fonts = FontConfig::default();

        let mut letter = element_input();
        letter.profile.reporting_leaders.clear();
        let mut letter_new = letter.clone();
        letter_new.profile.recipient = "甲市教育局、乙市教育局".into();
        letter_new.profile.copies_to = "丙市教育局".into();
        letter_new.profile.security_level = "机密".into();
        letter_new.profile.security_period = "5年".into();
        letter_new.profile.signing_unit = "星海省人民政府".into();
        letter_new.profile.document_number = "15".into();
        letter_new.date = "2026年9月7日".into();

        let mut red = DraftInput {
            kind: TemplateKind::RedHeadApproval,
            date: "2026年8月7日".into(),
            ..Default::default()
        };
        red.profile = TemplateProfile::for_kind(red.kind);
        red.profile.issuing_unit = "星海省教育厅".into();
        red.profile.reporting_leaders = "张三".into();
        red.profile.department_code = "星教呈".into();
        red.profile.document_year = "2026".into();
        red.profile.document_number = "12".into();
        red.profile.signing_unit = "星海省教育厅".into();
        red.profile.security_level = "秘密".into();
        red.profile.security_period = "10年".into();
        red.profile.responsible_unit = "办公室".into();
        red.profile.contact_person = "李四".into();
        red.profile.contact_phone = "12345678".into();
        let mut red_new = red.clone();
        red_new.profile.reporting_leaders = "李四".into();
        red_new.profile.security_level = "机密".into();
        red_new.profile.security_period = "5年".into();
        red_new.profile.signing_unit = "星海省人民政府".into();
        red_new.profile.document_number = "15".into();
        red_new.date = "2026年9月7日".into();

        for (name, old, new) in [
            ("letter", &letter, &letter_new),
            ("redapproval", &red, &red_new),
        ] {
            let md_old = "# 关于开展专项检查的函\n\n现将有关事项函告如下。\n";
            let md_new = "# 关于开展专项检查的函\n\n现将有关事项进一步函告如下。\n";
            let doc = super::build_with_inputs(md_old, md_new, old, new, &display);
            let files = super::render_files(
                new,
                &doc,
                super::RedlineFormats {
                    pdf: true,
                    docx: false,
                },
                &display,
                &fonts,
                &crate::models::NumberingConfig::default(),
            )
            .unwrap_or_else(|error| panic!("{name} 花脸稿导出失败：{error:#}"));
            let (_, bytes) = files
                .iter()
                .find(|(name, _)| name.ends_with(".pdf"))
                .unwrap_or_else(|| panic!("{name} 没编出 PDF"));
            let pdf = out.join(format!("{name}.pdf"));
            std::fs::write(&pdf, bytes).unwrap();
            println!("{name}: {}", pdf.display());
            rasterize_first_and_last(&pdf, &out, name);
        }
    }

    /// 把 PDF 的首页与末页按 1000px 宽栅格化成 PNG，白底。
    fn rasterize_first_and_last(pdf: &std::path::Path, out: &std::path::Path, name: &str) {
        let bytes = std::sync::Arc::new(std::fs::read(pdf).unwrap());
        let doc = hayro::hayro_interpret::hayro_syntax::Pdf::new(bytes).unwrap();
        let cache = hayro::RenderCache::new();
        let pages = doc.pages();
        let count = pages.len();
        for index in [0usize, count.saturating_sub(1)] {
            let page = pages.get(index).expect("页存在");
            let (page_width, _) = page.render_dimensions();
            let width = 1000u16;
            let scale = f32::from(width) / page_width;
            let pixmap = hayro::render(
                page,
                &cache,
                &hayro::hayro_interpret::InterpreterSettings::default(),
                &hayro::RenderSettings::default(),
                &hayro::PixmapSettings {
                    x_scale: scale,
                    y_scale: scale,
                    bg_color: hayro::vello_cpu::color::palette::css::WHITE,
                },
            );
            let (w, h) = (usize::from(pixmap.width()), usize::from(pixmap.height()));
            let image =
                image::RgbaImage::from_raw(w as u32, h as u32, pixmap.data_as_u8_slice().to_vec())
                    .expect("RGBA");
            let path = out.join(format!("{name}-p{}.png", index + 1));
            image.save(&path).expect("存 PNG");
            println!("  page {} -> {}", index + 1, path.display());
        }
    }
}

#[cfg(test)]
mod research_tests {
    //! 研究报告的花脸稿导出：Word 由 mdx 转换器生成，哨兵在产物落地后由
    //! `visual_diff::postprocess` 换成删除线 / 边框；PDF 由 Typst 路径把哨兵换成
    //! 片段标注（`export::typst::research_redline`）。

    use super::{RedlineFormats, build, render_files};
    use crate::models::{DraftInput, FontConfig, TemplateKind};
    use crate::units::UnitDisplay;

    fn research_input() -> DraftInput {
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "测试报告".into(),
            ..Default::default()
        };
        input.research.institution = "测试单位".into();
        input
    }

    #[test]
    fn research_redline_docx_marks_deleted_and_added_runs() {
        let old = "<!-- [正文] -->\n\n## 研究背景\n\n由$x^{2}$可知，样本容量为8月。";
        let new = "<!-- [正文] -->\n\n## 研究背景\n\n由$x^{3}$可知，样本容量为9月。";
        let doc = build(old, new);
        assert!(!doc.is_empty());

        let files = render_files(
            &research_input(),
            &doc,
            RedlineFormats {
                pdf: false,
                docx: true,
            },
            &UnitDisplay::new(&[]),
            &FontConfig::default(),
            &crate::models::NumberingConfig::default(),
        )
        .expect("研究报告花脸稿 Word 应导出成功");
        let (_, bytes) = files
            .iter()
            .find(|(name, _)| name.ends_with(".docx"))
            .expect("有 docx");
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.clone())).expect("解包");
        use std::io::Read as _;
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .expect("document.xml 在")
            .read_to_string(&mut xml)
            .unwrap();
        assert!(xml.contains("<w:strike />"), "删除部分应有删除线：{xml}");
        assert!(
            xml.contains("<w:bdr w:val=\"single\""),
            "新增部分应有字符边框：{xml}"
        );
        for ch in ['\u{E000}', '\u{E001}', '\u{E002}', '\u{E003}'] {
            assert!(!xml.contains(ch), "哨兵不得残留：{xml}");
        }
    }

    #[test]
    fn research_redline_pdf_data_carries_marks() {
        // 排版数据要真排一遍才能拿到，本机没有 runtime/fonts（CI）时跳过。
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let old = "<!-- [正文] -->\n\n## 研究背景\n\n由$x^{2}$可知。";
        let new = "<!-- [正文] -->\n\n## 研究背景\n\n由$x^{3}$可知，另见附件。";
        let doc = build(old, new);
        let dir = tempfile::tempdir().expect("临时目录");
        let data = crate::export::typst::research::document_json(
            &research_input(),
            &doc.markdown,
            &crate::models::NumberingConfig::default(),
            dir.path(),
        )
        .expect("研究报告花脸稿排版数据应生成成功");
        assert!(data.contains(r#""m":"del""#), "应有删除标注：{data}");
        assert!(data.contains(r#""m":"add""#), "应有新增标注：{data}");
        // 公式整个标注，源码里不剩哨兵（否则排不出来）。
        assert!(data.contains(r#""v":"x^{3}""#), "{data}");
        for ch in ['\u{E000}', '\u{E001}', '\u{E002}', '\u{E003}'] {
            assert!(!data.contains(ch), "哨兵不得残留：{data}");
        }
    }
}

#[cfg(test)]
mod subtitle_redline_tests {
    #[test]
    fn subtitle_add_modify_remove_and_unchanged_round_trip() {
        use crate::export::{
            MarkdownBlock, RedlineKind, parse_markdown, redline_chunks, strip_redline,
        };

        let new_text_of = |s: &str| -> String {
            redline_chunks(s)
                .into_iter()
                .filter(|c| c.kind != RedlineKind::Deleted)
                .map(|c| c.text)
                .collect()
        };

        let plain = "# 主标题\n\n正文。\n";
        let old = "# 主标题\n<!-- [副标题] -->\n——以旧方案为牵引\n\n正文。\n";
        let new = "# 主标题\n<!-- [副标题] -->\n——以新方案与数据要素改革为牵引\n\n正文。\n";

        // 一字未动不产生任何标注
        assert!(crate::redline::build(old, old).is_empty());

        // 改写副标题：仍是一个副标题块，剥掉哨兵等于新版文字
        let modified = crate::redline::build(old, new);
        assert!(!modified.is_empty());
        let blocks = parse_markdown(&modified.markdown);
        let sub = crate::export::main_subtitle_text(&blocks).expect("改写后仍是副标题块");
        assert_eq!(
            new_text_of(sub),
            "——以新方案与数据要素改革为牵引",
            "{}",
            modified.markdown
        );
        assert_eq!(
            redline_chunks(sub)
                .into_iter()
                .filter(|c| c.kind != RedlineKind::Added)
                .map(|c| c.text)
                .collect::<String>(),
            "——以旧方案为牵引",
            "旧版文字拼回旧版：{sub}"
        );
        assert!(
            redline_chunks(sub)
                .iter()
                .any(|c| c.kind == RedlineKind::Deleted)
                && redline_chunks(sub)
                    .iter()
                    .any(|c| c.kind == RedlineKind::Added),
            "同一副标题内同时有删除与新增标注（词级内联）：{sub}"
        );

        // 新增副标题：绑定成副标题块且带新增哨兵
        let added = crate::redline::build(plain, new);
        let blocks = parse_markdown(&added.markdown);
        let sub = crate::export::main_subtitle_text(&blocks).expect("新增副标题绑定成功");
        assert_eq!(new_text_of(sub), "——以新方案与数据要素改革为牵引");
        assert!(strip_redline(sub).starts_with("——"));

        // 删掉副标题：不作为活副标题排，旧文字带删除标注留在纸面
        let removed = crate::redline::build(old, plain);
        assert!(!removed.is_empty());
        let blocks = parse_markdown(&removed.markdown);
        assert!(crate::export::main_subtitle_text(&blocks).is_none());
        assert!(
            blocks
                .iter()
                .any(|b| matches!(b, MarkdownBlock::Paragraph(t) if t.contains("以旧方案为牵引"))),
            "被删副标题文字保留在正文中画删除线：{blocks:?}"
        );
        assert!(removed.markdown.contains(crate::export::REDLINE_DEL_OPEN));

        // 低相似度整句替换（相似度低于普通段配对阈值）也必须保持副标题块与位置
        let low_sim_old = "# 主标题\n<!-- [副标题] -->\n——以传统管理手段推进工作\n\n正文。\n";
        let low_sim_new =
            "# 主标题\n<!-- [副标题] -->\n——以数据要素市场化配置改革为牵引\n\n正文。\n";
        let low_sim = crate::redline::build(low_sim_old, low_sim_new);
        let blocks = parse_markdown(&low_sim.markdown);
        let sub = crate::export::main_subtitle_text(&blocks).unwrap_or_else(|| {
            panic!(
                "低相似度替换后仍是副标题块：{} -> {blocks:?}",
                low_sim.markdown
            )
        });
        assert_eq!(new_text_of(sub), "——以数据要素市场化配置改革为牵引");
    }
}
