//! 研究报告的 Typst 排版：mdx 整理出排版数据（`crate::mdx::typst_research`），这里补上
//! 字体家族名、把公式排成 SVG，交给 `assets/typst/research.typ`。
//!
//! 版式对照的是 mdx 的 `md2tex.cls` 与 `template.tex`；两者的对照与已知差异见
//! `docs/typst-engine.md`。

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde_json::Value;

use crate::export::research::ResearchSourceBundle;
use crate::models::{DraftInput, NumberingConfig};
use crate::typst_engine::{self, Template, TypstJob, TypstOutcome};

/// 研究报告用到的字体（随包 `runtime/fonts` 里的文件，见 `portable_runtime`）。
fn fonts() -> Result<Value> {
    let dir =
        crate::portable_runtime::find_font_dir().context("找不到内置字体目录 runtime/fonts")?;
    crate::portable_runtime::validate_research_fonts(&dir)?;
    let family = |file: &str| typst_engine::bundled_family(file);
    Ok(serde_json::json!({
        "song": family("FZShuSong.ttf")?,
        "fangsong": family("GWFangSong.ttf")?,
        "page_latin": family("GWSimSunLatin.ttf")?,
        "hei": family("FZHei.ttf")?,
        "kai": family("GWKai.ttf")?,
        "xbs": family("XiaoBiaoSong.ttf")?,
        "latin": family("texgyretermes-regular.otf")?,
        "mono": family("JetBrainsMono-Regular.ttf")?,
        // 方正书宋覆盖 GBK，兼任兜底（与公文同一份）；GBK 以外的字由模板继续
        // 向系统字体回退。
        "fallback": family("FZShuSong.ttf")?,
    }))
}

/// OFD 用的字体表：研究报告正文西文/数字默认是 TeX Gyre Termes（CFF），
/// `ofdbox-folio-ofd` 不能正确嵌入，统一改用方正书宋自带的西文字面（TTF）。
/// 其他字体缺失或读不出来时同样回落方正书宋，不让 OFD 因为某一支字体缺席而失败；
/// 正式 PDF 与 Word 仍用 Termes。
fn ofd_fonts() -> Result<Value> {
    let song = typst_engine::bundled_family("FZShuSong.ttf")?;
    Ok(ofd_font_table(&song, typst_engine::bundled_family))
}

/// 字体表本身与文件读取解耦：缺失/读不出的字面一律用方正书宋顶上，
/// 这样没有研究专用字体（Termes、JetBrains Mono）的机器也能出 OFD。
fn ofd_font_table(song: &str, load: impl Fn(&str) -> Result<String>) -> Value {
    let pick = |file: &str| load(file).unwrap_or_else(|_| song.to_owned());
    serde_json::json!({
        "song": song,
        "fangsong": pick("GWFangSong.ttf"),
        "page_latin": song,
        "hei": pick("FZHei.ttf"),
        "kai": pick("GWKai.ttf"),
        "xbs": pick("XiaoBiaoSong.ttf"),
        "latin": song,
        "mono": pick("JetBrainsMono-Regular.ttf"),
        "fallback": song,
    })
}

/// 模板数据（JSON）、只在内存里的文件（公式 SVG）与提示。
type Prepared = (String, HashMap<String, Vec<u8>>, Vec<String>);

/// 生成模板数据与公式 SVG。`source` 是 mdx 源码目录里的 Markdown（插图、文献都在旁边）。
/// `pub(crate)`：Typst 包导出也走这一条，只把字体表换掉，不另拼一份数据。
pub(crate) fn document(
    source: &Path,
    input: &DraftInput,
    numbering: &NumberingConfig,
) -> Result<Prepared> {
    document_with_fonts(source, input, numbering, fonts()?)
}

/// 出包时直接注入便携字体表，避免先加载、校验本机内置字体。
pub(crate) fn document_with_fonts(
    source: &Path,
    input: &DraftInput,
    numbering: &NumberingConfig,
    fonts: Value,
) -> Result<Prepared> {
    document_with_fonts_for_source(source, input, numbering, fonts, None)
}

fn document_with_fonts_for_source(
    source: &Path,
    input: &DraftInput,
    numbering: &NumberingConfig,
    fonts: Value,
    original_markdown: Option<&str>,
) -> Result<Prepared> {
    let doc =
        crate::mdx::typst_research::build_with_block_builder(source, original_markdown, |body| {
            super::research_body::blocks(body, numbering)
        })
        .context("研究报告转换失败")?;
    let mut warnings = doc.warnings.clone();
    let mut data = serde_json::to_value(&doc).context("无法序列化研究报告排版数据")?;
    let mut files = HashMap::new();
    // 花脸稿的哨兵先换成标注：公式源码里的哨兵剥掉才排得出来。
    super::research_redline::apply(&mut data);
    let terminal = input.research.template == crate::models::ResearchTemplate::Terminal;
    let official = input.research.template.is_official();
    let dark = terminal && input.research.palette == crate::models::ResearchPalette::Dark;
    super::math::render_all_with_color(
        &mut data,
        &mut files,
        &mut warnings,
        if dark {
            latex_rust::Color::rgb(231, 237, 240)
        } else {
            latex_rust::Color::rgb(0, 0, 0)
        },
    );
    data["fonts"] = fonts;
    data["terminal"] = terminal.into();
    data["dark"] = dark.into();
    data["official"] = official.into();
    data["cover-style"] = input.research.cover_style.as_key().into();
    let data = serde_json::to_string(&data).context("无法序列化研究报告排版数据")?;
    Ok((data, files, warnings))
}

/// 在内存中排版研究报告 PDF，不创建 Markdown、插图或正文 PDF 临时文件。
pub(crate) fn compile_pdf_with_base(
    input: &DraftInput,
    markdown: &str,
    numbering: &NumberingConfig,
    base_dir: &Path,
) -> Result<TypstOutcome> {
    compile_pdf_with_base_using(input, markdown, numbering, base_dir, None)
}

/// OFD 专用：用方正书宋西文字面替代 Termes，其余排版与正式 PDF 相同。
pub(crate) fn compile_pdf_for_ofd(
    input: &DraftInput,
    markdown: &str,
    numbering: &NumberingConfig,
) -> Result<TypstOutcome> {
    compile_pdf_with_base_using(
        input,
        markdown,
        numbering,
        &crate::storage::config_dir()?,
        Some(ofd_fonts()?),
    )
}

fn compile_pdf_with_base_using(
    input: &DraftInput,
    markdown: &str,
    numbering: &NumberingConfig,
    base_dir: &Path,
    fonts: Option<Value>,
) -> Result<TypstOutcome> {
    let bundle = ResearchSourceBundle::create(
        input,
        markdown,
        numbering,
        crate::mermaid::Format::Pdf,
        base_dir,
    )?;
    let (data, files, warnings) = bundle.with_mdx(|| match fonts {
        Some(fonts) => document_with_fonts_for_source(
            &bundle.markdown,
            input,
            numbering,
            fonts,
            Some(markdown),
        ),
        None => document_with_fonts_for_source(
            &bundle.markdown,
            input,
            numbering,
            self::fonts()?,
            Some(markdown),
        ),
    })?;
    let set = typst_engine::font_set(&crate::models::FontConfig::default())?;
    let mut outcome = typst_engine::compile(
        &TypstJob {
            data,
            base_dir: bundle.root(),
            allow_filesystem: false,
            template: Template::Research,
            files: bundle.files(files),
        },
        &set,
    )?;
    for warning in warnings.into_iter().rev() {
        outcome.warnings.insert(0, warning);
    }
    Ok(outcome)
}

/// 排版并写出 PDF；只有调用方明确选择的输出路径会落盘。
#[cfg(test)]
pub(crate) fn write_pdf_with_base(
    path: &Path,
    input: &DraftInput,
    markdown: &str,
    numbering: &NumberingConfig,
    base_dir: &Path,
) -> Result<TypstOutcome> {
    let outcome = compile_pdf_with_base(input, markdown, numbering, base_dir)?;
    crate::memory_io::write_output(path, &outcome.pdf)
        .with_context(|| format!("无法写入 PDF：{}", path.display()))?;
    Ok(outcome)
}

/// 同上，插图按用户配置目录解析，结果只保存在内存。
pub(crate) fn compile_pdf(
    input: &DraftInput,
    markdown: &str,
    numbering: &NumberingConfig,
) -> Result<TypstOutcome> {
    compile_pdf_with_base(input, markdown, numbering, &crate::storage::config_dir()?)
}

/// 按完整定稿排版数物理页，封面、目录、附录与自动补的空白页均计入。
pub(crate) fn page_count(
    input: &DraftInput,
    markdown: &str,
    numbering: &NumberingConfig,
) -> Result<usize> {
    page_count_with_base(input, markdown, numbering, &crate::storage::config_dir()?)
}

fn page_count_with_base(
    input: &DraftInput,
    markdown: &str,
    numbering: &NumberingConfig,
    base_dir: &Path,
) -> Result<usize> {
    let bundle = ResearchSourceBundle::create(
        input,
        markdown,
        numbering,
        crate::mermaid::Format::Pdf,
        base_dir,
    )?;
    let (data, files, _) = bundle.with_mdx(|| document(&bundle.markdown, input, numbering))?;
    let set = typst_engine::font_set(&crate::models::FontConfig::default())?;
    typst_engine::page_count(
        &TypstJob {
            data,
            base_dir: bundle.root(),
            allow_filesystem: false,
            template: Template::Research,
            files: bundle.files(files),
        },
        &set,
    )
}

/// 测试用：只生成模板数据，落盘查看。
#[cfg(test)]
pub(crate) fn document_json(
    input: &DraftInput,
    markdown: &str,
    numbering: &NumberingConfig,
    base_dir: &Path,
) -> Result<String> {
    let bundle = ResearchSourceBundle::create(
        input,
        markdown,
        numbering,
        crate::mermaid::Format::Pdf,
        base_dir,
    )?;
    Ok(bundle
        .with_mdx(|| {
            document_with_fonts_for_source(
                &bundle.markdown,
                input,
                numbering,
                fonts()?,
                Some(markdown),
            )
        })?
        .0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mdx::typst_research::{Doc, Item, build};

    /// 研究报告排版数据里，序号表的分组行带 `kai`（整格换楷体），普通表格的
    /// 整行合并格不带——模板据此换字面，字号不变。
    #[test]
    fn numbered_group_rows_carry_the_kai_mark_for_the_template() {
        // 模板数据要读随包字体拿家族名，本机没有 runtime/fonts（CI）时跳过。
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let markdown = "<!-- [正文] -->\n\n## 任务分工\n\n<!-- [序号表] -->\n             | 序号 | 事项 | 单位 |\n| --- | --- | --- |\n\
             | 重点工作 |  |  |\n|  | 编制计划 | 办公室 |\n\
             \n普通表格：\n\n| 甲 | 乙 | 丙 |\n| --- | --- | --- |\n\
             | 合计 |  |  |";
        let dir = tempfile::tempdir().expect("临时目录");
        let input = DraftInput {
            kind: crate::models::TemplateKind::ResearchReport,
            title_hint: "序号表".into(),
            ..Default::default()
        };
        let json = document_json(&input, markdown, &NumberingConfig::default(), dir.path())
            .expect("研究报告排版数据");
        assert_eq!(
            json.matches(r#""kai":true"#).count(),
            1,
            "只有序号表的分组行带 kai：{json}"
        );
    }

    #[test]
    fn heading_source_lines_survive_cover_repeated_titles_and_code() {
        let markdown = "# 同名\n\n## 同名\n\n```text\n### 重复\n```\n\n### 重复 {#sec:a}\n\n正文。\n\n### 重复 {#sec:b}\n\n#### 数学 $x=1$";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.md");
        std::fs::write(&path, markdown).unwrap();
        let doc = crate::mdx::typst_research::build(&path).unwrap();
        let data = serde_json::to_value(&doc).unwrap();
        let lines: Vec<_> = data["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|block| matches!(block["k"].as_str(), Some("chapter" | "section" | "part")))
            .map(|block| block["line"].as_u64().unwrap())
            .collect();
        assert_eq!(lines, [3, 9, 13, 15]);
    }

    /// 西文数字一律 Termes：标题类（章节标题、封面黑体字与大标题、目录章条目）
    /// 用 Bold，正文、页码、列表序号用 Regular。
    #[test]
    fn latin_is_termes_bold_in_headings_and_regular_elsewhere() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let base = tempfile::tempdir().unwrap();
        let input = DraftInput {
            kind: crate::models::TemplateKind::ResearchReport,
            ..Default::default()
        };
        let markdown = concat!(
            "# 报告C1题名

<!-- [摘要] -->

摘要正文。

",
            "<!-- [目录] -->

<!-- [正文] -->

## 背景H2

",
            "正文B3里写**加粗D4**。

### 方法S5

",
            "表：数据T6说明

| 项目 | 数值 |
| --- | --- |
| 测试 | 123 |

",
            "1. 第一条
2. 第二条
3. 第三条
4. 第四条

",
        );
        let bundle = ResearchSourceBundle::create(
            &input,
            markdown,
            &NumberingConfig::default(),
            crate::mermaid::Format::Pdf,
            base.path(),
        )
        .unwrap();
        let (data, files, _) = bundle
            .with_mdx(|| document(&bundle.markdown, &input, &NumberingConfig::default()))
            .unwrap();
        let set = typst_engine::font_set(&crate::models::FontConfig::default()).unwrap();
        let items = typst_engine::text_fonts_for_test(
            &TypstJob {
                data,
                base_dir: bundle.root(),
                allow_filesystem: false,
                template: Template::Research,
                files: bundle.files(files),
            },
            &set,
        )
        .unwrap();
        let termes = typst_engine::bundled_family("texgyretermes-regular.otf").unwrap();
        let weights = |needle: &str| -> Vec<(String, u16)> {
            items
                .iter()
                .filter(|item| item.text.contains(needle))
                .map(|item| (item.family.clone(), item.weight))
                .collect()
        };
        for (needle, weight) in [
            ("C1", 700),
            ("H2", 700),
            ("B3", 400),
            ("D4", 700),
            ("T6", 400),
            ("123", 400),
        ] {
            let found = weights(needle);
            assert!(
                !found.is_empty() && found.iter().all(|(f, w)| *f == termes && *w == weight),
                "「{needle}」应是 Termes {weight}：{found:?}"
            );
        }
        // 节标题：正文里是 Bold，目录的节条目照 TeX 用正文字面，是 Regular。
        let section = weights("S5");
        assert!(section.iter().all(|(f, _)| *f == termes), "{section:?}");
        assert!(section.iter().any(|(_, w)| *w == 700), "{section:?}");
        assert!(section.iter().any(|(_, w)| *w == 400), "{section:?}");
        // 「1.1」两处：目录节条目（Regular）与节标题（Bold）；表题标签是全篇
        // 流水号「表 1」，不含「1.1」。
        let numbers = weights("1.1");
        assert_eq!(
            numbers.iter().filter(|(_, w)| *w == 700).count(),
            1,
            "{numbers:?}"
        );
        // 数字一律 Termes（页码、目录页码、封面版本号等）。
        let digits: Vec<_> = items
            .iter()
            .filter(|item| item.text.chars().any(|c| c.is_ascii_digit()))
            .filter(|item| item.family != termes)
            .collect();
        assert!(digits.is_empty(), "数字应一律是 Termes：{digits:?}");
    }

    #[test]
    fn research_physical_page_count_matches_pdf_including_cover_toc_and_blank_pages() {
        // 页数要与真实排版的 PDF 对得上，本机没有 runtime/fonts（CI）时跳过。
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let base = tempfile::tempdir().unwrap();
        let input = DraftInput {
            kind: crate::models::TemplateKind::ResearchReport,
            ..Default::default()
        };
        let markdown = concat!(
            "# 页数测试报告\n\n<!-- [摘要] -->\n\n摘要正文。\n\n",
            "<!-- [目录] -->\n\n<!-- [正文] -->\n\n## 背景\n\n正文。\n\n",
            "$$x=\\frac{1}{2}$$\n\n## 措施\n\n| 项目 | 数值 |\n| --- | --- |\n| 测试 | 123 |\n\n",
            "<!-- [附录] -->\n\n## 数据说明\n\n附录正文。\n"
        );
        let numbering = NumberingConfig::default();
        let count = page_count_with_base(&input, markdown, &numbering, base.path()).unwrap();
        let outcome = write_pdf_with_base(
            &base.path().join("research.pdf"),
            &input,
            markdown,
            &numbering,
            base.path(),
        )
        .unwrap();
        assert_eq!(
            count,
            crate::manuscript_io::send_package::page_count(&outcome.pdf).unwrap()
        );
        assert!(
            count >= 6,
            "应计入封面、摘要、目录、多章及附录，实际 {count}"
        );
    }

    #[test]
    fn terminal_research_chapter_sheets_start_on_separate_odd_pages() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let base = tempfile::tempdir().unwrap();
        let mut input = DraftInput {
            kind: crate::models::TemplateKind::ResearchReport,
            ..Default::default()
        };
        input.research.template = crate::models::ResearchTemplate::Terminal;
        let markdown = "# 研究报告\n\n<!-- [目录] -->\n\n<!-- [部分] -->\n\n# 现状与问题\n\n## 研究背景\n\n正文。\n\n## 主要问题\n\n正文。\n\n# 实施路径\n\n## 对策建议\n\n正文。\n";
        let bundle = ResearchSourceBundle::create(
            &input,
            markdown,
            &NumberingConfig::default(),
            crate::mermaid::Format::Pdf,
            base.path(),
        )
        .unwrap();
        let (data, files, _) = bundle
            .with_mdx(|| document(&bundle.markdown, &input, &NumberingConfig::default()))
            .unwrap();
        let set = typst_engine::font_set(&crate::models::FontConfig::default()).unwrap();
        let items = typst_engine::text_fonts_for_test(
            &TypstJob {
                data,
                base_dir: bundle.root(),
                allow_filesystem: false,
                template: Template::Research,
                files: bundle.files(files),
            },
            &set,
        )
        .unwrap();
        let mut pages: Vec<_> = items
            .iter()
            .filter(|t| t.text.contains("CHAPTER 0"))
            .map(|t| t.page)
            .collect();
        pages.dedup();
        assert_eq!(pages.len(), 3, "三个章必须各有独立章首页：{pages:?}");
        assert!(
            pages.iter().all(|p| p % 2 == 1),
            "章必须起在奇数页：{pages:?}"
        );
        assert!(pages.windows(2).all(|w| w[0] < w[1]));
    }

    /// 研究报告的 OFD 只依赖官方字体：Termes 等研究专用字体缺失时回落方正书宋，
    /// 不再静默跳过或直接失败。
    #[test]
    fn ofd_fonts_fall_back_to_song_when_missing() {
        let table = ofd_font_table("方正书宋", |file| {
            if file == "FZHei.ttf" {
                Ok("方正黑体".to_string())
            } else {
                Err(anyhow::anyhow!("缺少字体 {file}"))
            }
        });
        assert_eq!(table["latin"], "方正书宋", "西文必须改用方正书宋（TTF）");
        assert_eq!(table["fallback"], "方正书宋");
        assert_eq!(table["hei"], "方正黑体", "存在的字体保留原样");
        assert_eq!(table["mono"], "方正书宋", "缺失的字体回落方正书宋");
        assert_eq!(table["kai"], "方正书宋");
    }

    #[test]
    #[ignore = "依赖本机 runtime 字体，手动运行"]
    fn ofd_compile_replaces_cff_latin_with_truetype() {
        let input = DraftInput {
            kind: crate::models::TemplateKind::ResearchReport,
            ..Default::default()
        };
        let markdown = "# 研究报告\n\n<!-- [目录] -->\n\n# 现状与问题\n\n2026 年 ABC 公司 GDP 增长 5.2%。\n\n$$x=\\frac{1}{2}$$\n\n## 研究背景\n\n正文。\n";
        let outcome = compile_pdf_for_ofd(&input, markdown, &NumberingConfig::default()).unwrap();
        assert!(outcome.pdf.starts_with(b"%PDF"));
        // 如果 Termes 仍是 CFF，convert_pdf 会在字体检查处失败。
        let ofd = crate::export::ofd::convert_pdf(outcome.pdf).unwrap();
        assert!(ofd.starts_with(b"PK"));
    }

    fn build_str(markdown: &str) -> Doc {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.md");
        std::fs::write(&path, markdown).unwrap();
        build(&path).unwrap()
    }

    fn kinds(doc: &Doc) -> Vec<String> {
        doc.blocks
            .iter()
            .map(|b| {
                serde_json::to_value(b).unwrap()["k"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn numbers_chapters_sections_tables_and_appendices_like_latex() {
        let doc = build_str(concat!(
            "---\n文件名称: 测试\n---\n\n",
            "## 背景\n\n### 一节\n\n#### 小节\n\n表：甲\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n",
            "## 现状\n\n### 二节\n\n表：乙\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n",
            "正文。\n\n| 无题 | 表 |\n| --- | --- |\n| 1 | 2 |\n\n",
            "<!-- [附录] -->\n\n## 附一\n\n### 附节\n\n表：丙\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n",
        ));
        let json = serde_json::to_string(&doc.blocks).unwrap();
        for expected in [
            r#""number":"1","prefix":"第1章""#,
            r#""number":"1.1""#,
            r#""number":"1.1.1""#,
            r#""number":"2.1""#,
            r#""number":"A","prefix":"附录A""#,
            r#""number":"A.1""#,
        ] {
            assert!(json.contains(expected), "{expected}: {json}");
        }
        let tables: Vec<_> = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                Item::Table(t) => Some(t.number.clone()),
                _ => None,
            })
            .collect();
        // 没有表题的表不编号、不占表号，与 Word 版和预览一致。
        // 表号全篇连续，不按章清零、不拼章号 / 附录字母。
        assert_eq!(
            tables,
            [
                Some("1".to_string()),
                Some("2".to_string()),
                None,
                Some("3".to_string())
            ]
        );
    }

    #[test]
    fn unnumbered_chapters_use_running_numbers_and_parts_count_in_chinese() {
        let doc = build_str(concat!(
            "<!-- [不编号] -->\n## 前言\n\n表：甲\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n",
            "> [!专栏] 甲\n\n",
            "<!-- [部分] -->\n\n# 现状 {#part:a}\n\n## 背景\n\n表：乙\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n",
            "> [!专栏] 乙\n\n> [!案例] 丙\n\n# 对策\n\n## 思路\n\n",
            "<!-- [不编号] -->\n## 结语\n\n表：丙\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n",
        ));
        let json = serde_json::to_string(&doc.blocks).unwrap();
        assert!(json.contains(r#""k":"part","number":"一""#), "{json}");
        assert!(json.contains(r#""number":"二""#), "{json}");
        assert!(
            json.contains(r#""prefix":"第2章""#),
            "章号跨部分连续：{json}"
        );
        let numbers: Vec<_> = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                Item::Table(t) => t.number.clone(),
                Item::Box { number, .. } => Some(number.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(numbers, ["1", "1", "2", "1.1", "1.1", "3"]);
    }

    #[test]
    fn deeper_list_items_join_their_parent_paragraph_and_numbering_continues() {
        let doc = build_str("## 章\n\n1. 甲\n2. 乙\n    1. 子一\n    2. 子二\n3. 丙\n");
        let lists: Vec<Vec<(u8, String)>> = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                Item::List { items } => {
                    Some(items.iter().map(|e| (e.level, e.label.clone())).collect())
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            lists,
            vec![
                vec![(1, "⑴".to_string())],
                vec![(1, "⑵".into()), (2, "①".into()), (2, "②".into())],
                vec![(1, "⑶".into())],
            ]
        );
    }

    #[test]
    fn abstract_toc_and_reference_section_order() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("references.bib"),
            "@book{a, title={T}, author={A}, year={2020}}\n",
        )
        .unwrap();
        let path = dir.path().join("r.md");
        std::fs::write(
            &path,
            concat!(
                "---\nbibliography: references.bib\n---\n\n",
                "<!-- [摘要] -->\n\n摘要。\n\n<!-- [目录] -->\n\n<!-- [正文] -->\n\n",
                "## 背景\n\n正文[@a]。\n\n<!-- [参考文献] -->\n\n## 参考文献\n",
            ),
        )
        .unwrap();
        let doc = build(&path).unwrap();
        assert_eq!(
            kinds(&doc),
            [
                "front", "abstract", "toc", "chapter", "par", "chapter", "bib"
            ]
        );
        assert!(matches!(
            doc.blocks.last(),
            Some(Item::Bib { titled: false })
        ));
    }

    #[test]
    fn missing_images_are_dropped_with_a_warning() {
        let doc = build_str("## 章\n\n![图](images/none.png)\n");
        assert!(!kinds(&doc).contains(&"figure".to_string()));
        assert_eq!(doc.warnings.len(), 1, "{:?}", doc.warnings);
    }

    /// 扩展名与内容不符的插图（PNG 存成 .jpg）按文件头识别，照常排进 PDF。
    #[test]
    fn mislabeled_image_extension_is_typeset_by_content() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let base = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(base.path().join("images")).unwrap();
        image::RgbImage::new(60, 40)
            .save_with_format(base.path().join("images/shot.jpg"), image::ImageFormat::Png)
            .unwrap();
        let input = DraftInput {
            kind: crate::models::TemplateKind::ResearchReport,
            ..Default::default()
        };
        let markdown = "# 插图测试\n\n<!-- [正文] -->\n\n## 章\n\n![截图](images/shot.jpg)\n";
        write_pdf_with_base(
            &base.path().join("research.pdf"),
            &input,
            markdown,
            &NumberingConfig::default(),
            base.path(),
        )
        .unwrap();
    }

    /// 整条链：mdx 数据 → 公式 SVG → 模板排版，出得来 PDF，封面、目录、文献都在。
    #[test]
    fn typesets_a_research_report_end_to_end() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut input = crate::models::DraftInput {
            kind: crate::models::TemplateKind::ResearchReport,
            title_hint: "测试报告".into(),
            ..Default::default()
        };
        input.research.institution = "测试单位".into();
        input.research.bibliography_content =
            "@book{a, title={书名}, author={作者}, year={2020}}\n".into();
        let path = dir.path().join("报告.pdf");
        let outcome = write_pdf_with_base(
            &path,
            &input,
            concat!(
                "<!-- [摘要] -->\n\n摘要。\n\n<!-- [目录] -->\n\n<!-- [正文] -->\n\n",
                "## 研究背景 {#chap:bg}\n\n正文[@a]，见第{@chap:bg}章，$x^2$。\n\n",
                "$$\\frac{1}{3}$$\n\n> [!案例] 标题\n>\n> 内容。\n\n",
                "<!-- [参考文献] -->\n\n## 参考文献\n",
            ),
            &crate::models::NumberingConfig::default(),
            dir.path(),
        )
        .unwrap();
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let pdf = lopdf::Document::load(&path).unwrap();
        let pages: Vec<u32> = pdf.get_pages().keys().copied().collect();
        let text = pdf
            .extract_text(&pages)
            .unwrap()
            .replace(char::is_whitespace, "");
        for expected in [
            "测试报告",
            "目录",
            "摘要",
            "研究背景",
            "案例",
            "参考文献",
            "书名",
        ] {
            assert!(text.contains(expected), "PDF 缺少 {expected}：{text}");
        }
    }

    /// 公文格式：正文各角色用普通公文字体（小标宋/黑体/楷体/仿宋），封面仍是研究报告封面。
    #[test]
    fn official_format_uses_plain_document_role_fonts() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut input = DraftInput {
            kind: crate::models::TemplateKind::ResearchReport,
            title_hint: "公文格式字体测试".into(),
            ..Default::default()
        };
        input.research.template = crate::models::ResearchTemplate::Official;
        let markdown = concat!(
            "# 公文格式字体测试\n\n<!-- [正文] -->\n\n",
            "## 研究背景\n\n正文段落。\n\n",
            "### 政策脉络\n\n内容。\n",
        );
        let bundle = ResearchSourceBundle::create(
            &input,
            markdown,
            &NumberingConfig::default(),
            crate::mermaid::Format::Pdf,
            dir.path(),
        )
        .unwrap();
        let (data, files, _) = bundle
            .with_mdx(|| document(&bundle.markdown, &input, &NumberingConfig::default()))
            .unwrap();
        let set = typst_engine::font_set(&crate::models::FontConfig::default()).unwrap();
        let items = typst_engine::text_fonts_for_test(
            &TypstJob {
                data,
                base_dir: bundle.root(),
                allow_filesystem: false,
                template: Template::Research,
                files: bundle.files(files),
            },
            &set,
        )
        .unwrap();
        let xbs = typst_engine::bundled_family("XiaoBiaoSong.ttf").unwrap();
        let hei = typst_engine::bundled_family("FZHei.ttf").unwrap();
        let kai = typst_engine::bundled_family("GWKai.ttf").unwrap();
        let fangsong = typst_engine::bundled_family("GWFangSong.ttf").unwrap();
        let family_of = |needle: &str| -> String {
            items
                .iter()
                .find(|item| item.text.contains(needle))
                .map(|item| item.family.clone())
                .unwrap_or_else(|| panic!("PDF 没排到“{needle}”"))
        };
        assert_eq!(family_of("公文格式字体测试"), xbs, "正文主标题应为小标宋");
        assert_eq!(family_of("一、研究背景"), hei, "一级标题应为黑体");
        assert_eq!(family_of("（一）政策脉络"), kai, "二级标题应为楷体");
        assert_eq!(family_of("正文段落"), fangsong, "正文应为仿宋");
    }

    #[test]
    fn emphasis_uses_kai_in_pdf_for_every_research_template() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let kai = typst_engine::bundled_family("GWKai.ttf").unwrap();
        let terminal_face = typst_engine::bundled_family("FZHei.ttf").unwrap();
        let markdown = concat!(
            "<!-- [正文] -->\n\n",
            "## 强调测试\n\n",
            "正文*楷体强调*与_下划线强调_。\n\n",
            "| 项 | 值 |\n| --- | --- |\n| 甲 | *表格强调* |\n\n",
            "> 引文普通底*引用强调*。\n",
        );
        for template in crate::models::ResearchTemplate::ALL {
            let mut input = DraftInput {
                kind: crate::models::TemplateKind::ResearchReport,
                title_hint: "强调字体测试".into(),
                ..Default::default()
            };
            input.research.template = template;
            let dir = tempfile::tempdir().unwrap();
            let bundle = ResearchSourceBundle::create(
                &input,
                markdown,
                &NumberingConfig::default(),
                crate::mermaid::Format::Pdf,
                dir.path(),
            )
            .unwrap();
            let (data, files, _) = bundle
                .with_mdx(|| document(&bundle.markdown, &input, &NumberingConfig::default()))
                .unwrap();
            let set = typst_engine::font_set(&crate::models::FontConfig::default()).unwrap();
            let items = typst_engine::text_fonts_for_test(
                &TypstJob {
                    data,
                    base_dir: bundle.root(),
                    allow_filesystem: false,
                    template: Template::Research,
                    files: bundle.files(files),
                },
                &set,
            )
            .unwrap();
            for needle in ["楷体强调", "下划线强调", "表格强调", "引用强调"] {
                let families: Vec<_> = items
                    .iter()
                    .filter(|item| item.text.contains(needle))
                    .map(|item| item.family.as_str())
                    .collect();
                let expected = if needle == "引用强调"
                    || template == crate::models::ResearchTemplate::Terminal
                {
                    // 楷体容器（引文）里的强调排黑体不加粗；Terminal 强调本来就是黑体等宽。
                    &terminal_face
                } else {
                    &kai
                };
                assert!(
                    !families.is_empty() && families.iter().all(|family| *family == expected),
                    "{template:?} 的“{needle}”应落到 {expected}，实际 {families:?}"
                );
            }
            let quote_normal: Vec<_> = items
                .iter()
                .filter(|item| item.text.contains("引文普通底"))
                .map(|item| item.family.as_str())
                .collect();
            let expected_normal = if template == crate::models::ResearchTemplate::Terminal {
                &terminal_face
            } else {
                &kai
            };
            assert!(
                !quote_normal.is_empty() && quote_normal.iter().all(|f| *f == expected_normal),
                "{template:?} 引文普通底色字应排楷体：{quote_normal:?}"
            );
        }
    }
}

#[cfg(test)]
mod header_and_group_pdf_font_tests {
    use super::*;

    #[test]
    fn research_header_and_group_emphasis_land_on_hei_in_real_pdf() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let kai = typst_engine::bundled_family("GWKai.ttf").unwrap();
        let hei = typst_engine::bundled_family("FZHei.ttf").unwrap();
        let markdown = concat!(
            "<!-- [正文] -->\n\n## 表头分组测试\n\n表：指标表\n\n",
            "| _表头要点_ | *表头重乙* |\n| --- | --- |\n| 甲 | 乙 |\n\n",
            "<!-- [序号表] -->\n| 序号 | 事项 | 单位 |\n| --- | --- | --- |\n",
            "| 组底普通甲*组内强调乙* |  |  |\n| 1 | 编制 | 办公 |\n"
        );
        for template in crate::models::ResearchTemplate::ALL {
            let mut input = DraftInput {
                kind: crate::models::TemplateKind::ResearchReport,
                title_hint: "表头与分组字体".into(),
                ..Default::default()
            };
            input.research.template = template;
            let dir = tempfile::tempdir().unwrap();
            let bundle = ResearchSourceBundle::create(
                &input,
                markdown,
                &NumberingConfig::default(),
                crate::mermaid::Format::Pdf,
                dir.path(),
            )
            .unwrap();
            let (data, files, _) = bundle
                .with_mdx(|| document(&bundle.markdown, &input, &NumberingConfig::default()))
                .unwrap();
            let set = typst_engine::font_set(&crate::models::FontConfig::default()).unwrap();
            let items = typst_engine::text_fonts_for_test(
                &TypstJob {
                    data,
                    base_dir: bundle.root(),
                    allow_filesystem: false,
                    template: Template::Research,
                    files: bundle.files(files),
                },
                &set,
            )
            .unwrap();
            let family_of = |needle: &str| -> Vec<&str> {
                items
                    .iter()
                    .filter(|item| item.text.contains(needle))
                    .map(|item| item.family.as_str())
                    .collect()
            };
            for needle in ["表头要点", "表头重乙"] {
                let fams = family_of(needle);
                assert!(
                    !fams.is_empty() && fams.iter().all(|f| *f == hei),
                    "{template:?} 表头 {needle} 排表头黑体 {hei}：{fams:?}"
                );
            }
            let em_fams = family_of("组内强调乙");
            assert!(
                !em_fams.is_empty() && em_fams.iter().all(|f| *f == hei),
                "{template:?} 分组行强调排黑体：{em_fams:?}"
            );
            let normal_fams = family_of("组底普通甲");
            let expected_normal = if template == crate::models::ResearchTemplate::Terminal {
                &hei
            } else {
                &kai
            };
            assert!(
                !normal_fams.is_empty() && normal_fams.iter().all(|f| *f == expected_normal),
                "{template:?} 分组普通字楷体：{normal_fams:?}"
            );
            for item in &items {
                assert!(
                    !item.text.contains("表头要点_") && !item.text.contains("_表头要点"),
                    "表头不留标记：{}",
                    item.text
                );
            }
        }
    }
}

#[cfg(test)]
mod official_subtitle_pdf_tests {
    use super::*;
    use crate::models::{ResearchTemplate, TemplateKind};

    fn prepare_items(
        input: &DraftInput,
        markdown: &str,
    ) -> (Value, Vec<crate::typst_engine::TextFont>) {
        let dir = tempfile::tempdir().unwrap();
        let bundle = ResearchSourceBundle::create(
            input,
            markdown,
            &NumberingConfig::default(),
            crate::mermaid::Format::Pdf,
            dir.path(),
        )
        .unwrap();
        let (data, files, _) = bundle
            .with_mdx(|| document(&bundle.markdown, input, &NumberingConfig::default()))
            .unwrap();
        let value: Value = serde_json::from_str(&data).unwrap();
        let set = typst_engine::font_set(&crate::models::FontConfig::default()).unwrap();
        let items = typst_engine::text_fonts_for_test(
            &TypstJob {
                data,
                base_dir: bundle.root(),
                allow_filesystem: false,
                template: Template::Research,
                files: bundle.files(files),
            },
            &set,
        )
        .unwrap();
        (value, items)
    }

    #[test]
    fn official_report_subtitle_sits_under_body_title_not_on_cover() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "封面与正文主标题".into(),
            ..Default::default()
        };
        input.research.template = ResearchTemplate::Official;
        let markdown = concat!(
            "# 正文里写的另一个题名\n\n",
            "<!-- [副标题] -->\n",
            "——副标题探索句\n\n",
            "<!-- [正文] -->\n\n",
            "<!-- [居右] -->\n右缘基准文字\n",
            "正文段落内容。\n",
        );
        let (data, items) = prepare_items(&input, markdown);
        let md_no_sub = markdown.replace("<!-- [副标题] -->\n——副标题探索句\n\n", "");
        let (_, items_no_sub) = prepare_items(&input, &md_no_sub);

        let cover_runs_text: String = data["cover"]["title"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|line| line.as_array().unwrap().iter())
            .filter_map(|r| r["v"].as_str())
            .collect();
        assert_eq!(
            cover_runs_text, "封面与正文主标题",
            "封面题名不受副标题污染"
        );
        let sub_arr = data["official-subtitle"].as_array().unwrap();
        assert_eq!(sub_arr.len(), 1, "副标题片段数：{sub_arr:?}");
        assert_eq!(sub_arr[0]["v"].as_str(), Some("——副标题探索句"));
        assert!(
            !data["blocks"].to_string().contains("副标题探索句"),
            "副标题不在正文块序列里重复"
        );

        let kai = typst_engine::bundled_family("GWKai.ttf").unwrap();
        let body_title = items
            .iter()
            .find(|i| i.page > 1 && i.text.contains("封面与正文主标题"))
            .expect("正文页主标题");
        let sub = items
            .iter()
            .find(|i| i.text.contains("副标题探索句"))
            .expect("副标题已排上纸面");
        let ref_right = items
            .iter()
            .find(|i| i.text.contains("右缘基准文字"))
            .expect("右缘基准行");

        assert_eq!(
            items
                .iter()
                .filter(|i| i.text.contains("副标题探索句"))
                .count(),
            1,
            "整篇 PDF 副标题只出现一次（封面不重复）"
        );
        assert!(
            !items
                .iter()
                .any(|i| i.page == 1 && i.text.contains("副标题探索句"))
        );
        assert_eq!(sub.page, body_title.page);
        assert_eq!(sub.family, kai, "公文格式副标题用公文楷体");
        assert!(
            (sub.size_pt - 16.0).abs() < 0.05,
            "副标题正文字号 16pt：{sub:?}"
        );
        assert!(sub.baseline_pt > body_title.baseline_pt, "排在主标题下一行");
        assert!(
            (sub.right_pt - ref_right.right_pt).abs() < 0.5,
            "副标题右缘与居右行一致：sub={} ref={}",
            sub.right_pt,
            ref_right.right_pt
        );
        let pitch_pt = 28.98 * 72.0 / 72.27;
        assert!(
            ((sub.baseline_pt - body_title.baseline_pt) - pitch_pt).abs() < 1.0,
            "主标题到副标题一个行距：{}",
            sub.baseline_pt - body_title.baseline_pt
        );
        let body_with = items
            .iter()
            .find(|i| i.text.contains("正文段落内容"))
            .unwrap();
        let body_without = items_no_sub
            .iter()
            .find(|i| i.text.contains("正文段落内容"))
            .unwrap();
        let shift = body_with.baseline_pt - body_without.baseline_pt;
        assert!(
            (shift - pitch_pt).abs() < 1.0,
            "公文格式加副标题后正文恰好多下移一个行距：{shift} vs {pitch_pt}（sub→ref={}）",
            ref_right.baseline_pt - sub.baseline_pt
        );

        // 副标题也支持放在 <!-- [正文] --> 之后（紧贴标记下一行）
        let after_body_marker = "# 报告题名甲\n\n<!-- [正文] -->\n\n<!-- [副标题] -->\n——正文标记后的副标题\n\n## 研究背景\n\n正文。\n";
        let (data2, _) = prepare_items(&input, after_body_marker);
        assert!(
            data2["official-subtitle"]
                .to_string()
                .contains("正文标记后的副标题")
        );
    }

    #[test]
    fn compressed_research_cover_and_official_titles_stay_on_one_line_in_pdf() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "全市一体化政务数据共享平台建设项目".into(),
            ..Default::default()
        };
        input.research.template = ResearchTemplate::Official;
        let cover_title = input.title_hint.clone();
        let (data, items) = prepare_items(&input, "# 同题\n\n<!-- [正文] -->\n\n正文。\n");
        let expected =
            crate::export::title::cover_title_layout(&cover_title).scale_percent as f64 / 100.0;
        assert!(expected < 1.0, "17 字封面题名应横向压缩");
        let actual = data["cover"]["scale"].as_f64().unwrap();
        assert!((actual - expected).abs() < 1e-6, "{actual} vs {expected}");
        assert!(
            items
                .iter()
                .any(|item| item.page == 1 && item.text.contains(&cover_title)),
            "压缩后的封面题名应保持整行：{:?}",
            items
                .iter()
                .filter(|item| item.page == 1)
                .map(|item| item.text.as_str())
                .collect::<Vec<_>>()
        );

        let body_title = "一二三四五六七八九十一二三四五六七八九十一";
        input.title_hint = body_title.into();
        let markdown = format!("# {body_title}\n\n<!-- [正文] -->\n\n正文。\n");
        let (data, items) = prepare_items(&input, &markdown);
        let expected = crate::export::title::document_compressed_scale_percent(body_title, false)
            as f64
            / 100.0;
        assert!(expected < 1.0, "21 字公文主标题应横向压缩");
        let actual = data["official-title"]["scale"].as_f64().unwrap();
        assert!((actual - expected).abs() < 1e-6, "{actual} vs {expected}");
        let body_items: Vec<_> = items
            .iter()
            .filter(|item| item.page > 1 && item.text.contains(body_title))
            .collect();
        assert_eq!(
            body_items.len(),
            1,
            "压缩后的正文主标题应保持整行：{body_items:?}"
        );
        assert!((body_items[0].size_pt - 22.0).abs() < 0.05, "字高保持二号");
    }

    #[test]
    fn official_report_subtitle_redline_marks_survive_without_sentinels() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let old =
            "# 报告旧题名\n\n<!-- [副标题] -->\n——以旧方案为牵引\n\n<!-- [正文] -->\n\n正文。\n";
        let new = "# 报告新题名\n\n<!-- [副标题] -->\n——以数据要素改革为牵引\n\n<!-- [正文] -->\n\n正文。\n";
        let redline = crate::redline::build(old, new);
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            ..Default::default()
        };
        input.research.template = ResearchTemplate::Official;
        let data = {
            let dir = tempfile::tempdir().unwrap();
            let bundle = ResearchSourceBundle::create(
                &input,
                &redline.markdown,
                &NumberingConfig::default(),
                crate::mermaid::Format::Pdf,
                dir.path(),
            )
            .unwrap();
            let (data, _, _) = bundle
                .with_mdx(|| document(&bundle.markdown, &input, &NumberingConfig::default()))
                .unwrap();
            data
        };
        for ch in [
            crate::export::REDLINE_DEL_OPEN,
            crate::export::REDLINE_DEL_CLOSE,
            crate::export::REDLINE_ADD_OPEN,
            crate::export::REDLINE_ADD_CLOSE,
        ] {
            assert!(!data.contains(ch), "研报 PDF 模板数据不得残留哨兵 {ch}");
        }
        let value: Value = serde_json::from_str(&data).unwrap();
        let sub = value["official-subtitle"].as_array().unwrap();
        assert!(
            sub.iter().any(|r| r.get("m").is_some()),
            "副标题花脸稿标注在 official-subtitle 上：{sub:?}"
        );
        let title = value["official-title"]["lines"].to_string();
        assert!(
            title.contains("\"m\""),
            "公文主标题花脸稿标注在 official-title 上：{title}"
        );
    }

    #[test]
    fn official_research_attachments_compile_with_gongwen_layout() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "附件版式测试报告".into(),
            ..Default::default()
        };
        input.research.template = ResearchTemplate::Official;
        let markdown = concat!(
            "<!-- [正文] -->\n\n## 研究背景\n\n正文。\n\n",
            "<!-- [附件] -->\n\n# 情况统计表\n\n## 表内说明\n\n附件正文。\n\n",
            "<!-- [附件] -->\n\n# 整改任务清单\n\n## 填写要求\n\n内容。\n"
        );
        let (data, items) = prepare_items(&input, markdown);
        let blocks = data["blocks"].as_array().unwrap();
        assert_eq!(
            blocks
                .iter()
                .filter(|block| block["k"] == "attachment")
                .count(),
            2
        );
        assert!(
            blocks
                .iter()
                .any(|block| block["k"] == "attachment-summary")
        );

        let hei = typst_engine::bundled_family("FZHei.ttf").unwrap();
        let xbs = typst_engine::bundled_family("XiaoBiaoSong.ttf").unwrap();
        let find = |needle: &str| {
            items
                .iter()
                .find(|item| item.text.contains(needle))
                .unwrap_or_else(|| panic!("PDF 未排出「{needle}」：{items:?}"))
        };
        let label = items
            .iter()
            .find(|item| item.text == "附件1")
            .unwrap_or_else(|| panic!("PDF 未排出附件标识：{items:?}"));
        assert!(
            label.family == hei && (label.size_pt - 16.0).abs() < 0.05,
            "附件标识应为黑体三号：{label:?}"
        );
        let title = items
            .iter()
            .find(|item| item.text == "情况统计表")
            .unwrap_or_else(|| panic!("PDF 未排出附件标题：{items:?}"));
        assert!(
            title.family == xbs && (title.size_pt - 22.0).abs() < 0.05,
            "附件标题应为小标宋二号：{title:?}"
        );
        let attachment_heading = find("一、表内说明");
        assert_eq!(attachment_heading.family, hei, "附件内一级标题应为黑体");
        assert!(
            items.iter().any(|item| item.text.contains("填写要求")),
            "第二份附件内容应保留：{items:?}"
        );
        assert!(
            !items.iter().any(|item| item.text.contains("附录")),
            "公文格式研报的附件不应排成附录：{items:?}"
        );
        let body = find("正文。");
        assert!(
            label.page > body.page,
            "附件页应另起一页：正文 {} 页，附件 {} 页",
            body.page,
            label.page
        );
        let second_label = items
            .iter()
            .find(|item| item.text == "附件2")
            .unwrap_or_else(|| panic!("PDF 未排出第二份附件标识：{items:?}"));
        assert!(
            second_label.page > label.page,
            "第二份附件也应另起一页：{} 页 / {} 页",
            label.page,
            second_label.page
        );
    }

    #[test]
    fn empty_table_cells_compile_without_none_match_error() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "空表测试报告".into(),
            ..Default::default()
        };
        let markdown = concat!(
            "<!-- [正文] -->\n\n## 研究背景\n\n正文。\n\n",
            "| 项目 | 说明 | 备注 |\n| --- | --- | --- |\n",
            "| 甲 |  |  |\n| 乙 | 第一行<br> | only English |\n"
        );
        let (_data, items) = prepare_items(&input, markdown);
        assert!(items.iter().any(|item| item.text.contains("甲")));
    }
}

#[cfg(test)]
mod refactor_regression_tests {
    use super::*;
    use crate::export::block_span_for_line;
    use crate::mdx::typst_research::Item;

    #[test]
    fn unnumbered_subtree_numbering_matches_in_pdf_and_word() {
        let source = concat!(
            "# 题名\n\n<!-- [正文] -->\n\n",
            "<!-- [不编号] -->\n\n## 不编号章\n\n说明段落。\n\n",
            "### 子标题\n\n#### 小小节\n\n## 恢复编号章\n\n### 正常节\n"
        );
        let dir = tempfile::tempdir().unwrap();
        let input = DraftInput {
            kind: crate::models::TemplateKind::ResearchReport,
            title_hint: "不编号测试".into(),
            ..Default::default()
        };
        let numbering = NumberingConfig::default();
        let bundle = ResearchSourceBundle::create(
            &input,
            source,
            &numbering,
            crate::mermaid::Format::Png,
            dir.path(),
        )
        .unwrap();

        // PDF 块序列（宿主块构建器路径）。
        let doc = bundle
            .with_mdx(|| {
                crate::mdx::typst_research::build_with_block_builder(
                    &bundle.markdown,
                    Some(source),
                    |body| crate::export::typst::research_body::blocks(body, &numbering),
                )
            })
            .unwrap();
        let pdf_sections: Vec<(Option<String>, String)> = doc
            .blocks
            .iter()
            .filter_map(|item| match item {
                Item::Section { number, text, .. } => {
                    let mut s = String::new();
                    for run in text {
                        if let crate::mdx::typst_research::Run::S { v } = run {
                            s.push_str(v);
                        }
                    }
                    Some((number.clone(), s))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            pdf_sections,
            [
                (None, "子标题".to_string()),
                (None, "小小节".to_string()),
                (Some("1.1".into()), "正常节".to_string()),
            ]
        );

        // Word document.xml：同一棵不编号子树不出 `0.1`，正常节出 `1.1`。
        let out = dir.path().join("research.docx");
        bundle
            .with_mdx(|| {
                crate::mdx::convert_research_docx_with_blocks(&bundle.markdown, &out, |body| {
                    crate::export::typst::research_body::blocks(body, &numbering)
                })
            })
            .unwrap();
        let bytes = std::fs::read(&out).unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut xml = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("word/document.xml").unwrap(), &mut xml)
            .unwrap();
        let paragraphs: Vec<&str> = xml.split("</w:p>").collect();
        for heading in ["子标题", "小小节"] {
            let para = paragraphs
                .iter()
                .find(|p| p.contains(&format!(">{heading}<")))
                .unwrap_or_else(|| panic!("Word 应含标题 {heading}：{xml}"));
            assert!(
                !para.contains("0.1"),
                "不编号子标题 {heading} 不应编 0.1：{para}"
            );
        }
        let normal = paragraphs
            .iter()
            .find(|p| p.contains("正常节"))
            .expect("Word 应含正常节");
        assert!(normal.contains("1.1"), "正常节应编 1.1：{normal}");
    }

    #[test]
    fn heading_lines_map_to_original_user_markdown_through_bundle() {
        let user_md = concat!(
            "\n\n",
            "# 报告题名\n\n",
            "前言。\n\n",
            "```text\n### 代码里的假标题\n```\n\n",
            "## 第一章\n\n正文。\n\n",
            "### 页尾接排标题\n\n后文。\n\n",
            "### 页尾接排标题\n\n末段。\n",
        );
        let expected_lines: Vec<usize> = user_md
            .lines()
            .enumerate()
            .filter_map(|(i, line)| {
                if line.starts_with("## ") || line.starts_with("### ") {
                    let n = i + 1;
                    (line == "### 页尾接排标题").then_some(n)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(expected_lines.len(), 2);

        for toc in [Some(true), Some(false), None] {
            for crlf in [false, true] {
                let md = if crlf {
                    user_md.replace('\n', "\r\n")
                } else {
                    user_md.to_string()
                };
                let mut input = DraftInput {
                    kind: crate::models::TemplateKind::ResearchReport,
                    title_hint: "报告题名".into(),
                    ..Default::default()
                };
                input.research.toc = toc;
                let numbering = NumberingConfig::default();
                let dir = tempfile::tempdir().unwrap();
                let bundle = ResearchSourceBundle::create(
                    &input,
                    &md,
                    &numbering,
                    crate::mermaid::Format::Pdf,
                    dir.path(),
                )
                .unwrap();
                let (data, _, _) = bundle
                    .with_mdx(|| {
                        document_with_fonts_for_source(
                            &bundle.markdown,
                            &input,
                            &numbering,
                            serde_json::json!({}),
                            Some(&md),
                        )
                    })
                    .unwrap();
                let value: Value = serde_json::from_str(&data).unwrap();
                let got_lines: Vec<usize> = value["blocks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|b| b["k"] == "section")
                    .map(|b| b["line"].as_u64().unwrap() as usize)
                    .collect();
                assert_eq!(
                    got_lines, expected_lines,
                    "toc={toc:?} crlf={crlf} 标题行号应映射回用户原始 markdown 行号"
                );
                for line in &expected_lines {
                    let span = block_span_for_line(&md, *line)
                        .unwrap_or_else(|| panic!("按用户原行应找到选区：line={line}"));
                    assert!(md[span.clone()].contains("页尾接排标题"));
                    let note = crate::orphan_probe::heading_warning(
                        &crate::orphan_probe::HangingHeading {
                            source_line: *line,
                            page: 3,
                            following_page: 4,
                        },
                        &md,
                    );
                    assert_eq!(note.span.as_ref(), Some(&span));
                    assert!(
                        note.message.contains(&format!("Markdown 第 {line} 行"))
                            && note.message.contains("页尾接排标题"),
                        "提示文本应含正确行号与标题预览：{}",
                        note.message
                    );
                }
            }
        }
    }

    #[test]
    fn decoupled_cover_styles_compile_in_typst_and_keep_body_layout() {
        use crate::models::{ResearchCoverStyle, ResearchTemplate};
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let markdown = concat!(
            "# 市域公共数据授权运营研究\n\n",
            "<!-- [目录] -->\n\n<!-- [正文] -->\n\n",
            "## 制度逻辑\n\n正文。\n\n## 资源供给\n\n正文。\n\n## 对策建议\n\n正文。\n",
        );
        for style in ResearchCoverStyle::ALL {
            let mut input = DraftInput {
                kind: crate::models::TemplateKind::ResearchReport,
                title_hint: "市域公共数据授权运营研究".into(),
                ..Default::default()
            };
            input.research.cover_style = style;
            input.research.file_type = "专题研究报告".into();
            input.research.file_number = "SZ2026-012".into();
            input.research.ident = "课题编号：SZ2026-KT-018".into();
            input.research.version = "送审稿".into();
            input.research.byline = "数据要素配置改革课题组".into();
            input.research.institution = "市大数据发展研究中心".into();
            input.research.date = "2026-12".into();
            let path = dir.path().join(format!("{}.pdf", style.as_key()));
            let outcome = write_pdf_with_base(
                &path,
                &input,
                markdown,
                &NumberingConfig::default(),
                dir.path(),
            )
            .unwrap_or_else(|e| panic!("{} Typst 编译失败：{e:?}", style.as_key()));
            assert!(
                outcome.warnings.is_empty(),
                "{} 警告：{:?}",
                style.as_key(),
                outcome.warnings
            );
            let json =
                document_json(&input, markdown, &NumberingConfig::default(), dir.path()).unwrap();
            let v: serde_json::Value = serde_json::from_str(&json).unwrap();
            assert_eq!(v["cover-style"], serde_json::json!(style.as_key()));
            let pdf = lopdf::Document::load(&path).unwrap();
            let pages: Vec<u32> = pdf.get_pages().keys().copied().collect();
            assert!(pages.len() >= 2, "{} 应有封面和正文页", style.as_key());
            let p1 = pdf
                .extract_text(&pages[..1])
                .unwrap()
                .replace(char::is_whitespace, "");
            assert!(
                p1.contains("市大数据发展研究中心"),
                "{} 首页应印落款单位：{p1}",
                style.as_key()
            );
        }

        // 跨组合：项目类阶段条 + 终端正文配白底新封面（白底盖住深色纸底）。
        let mut input = DraftInput {
            kind: crate::models::TemplateKind::ResearchReport,
            title_hint: "一体化公共数据平台项目".into(),
            ..Default::default()
        };
        input.research.file_type = "立项论证报告".into();
        input.research.template = ResearchTemplate::Terminal;
        input.research.palette = crate::models::ResearchPalette::Dark;
        input.research.cover_style = ResearchCoverStyle::Blueprint;
        input.research.cover_style = ResearchCoverStyle::Blueprint;
        let outcome = write_pdf_with_base(
            &dir.path().join("terminal-blueprint.pdf"),
            &input,
            markdown,
            &NumberingConfig::default(),
            dir.path(),
        )
        .unwrap();
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    }

    #[test]
    fn decoupled_cover_fonts_do_not_follow_body_template_in_pdf() {
        use crate::models::{ResearchCoverStyle, ResearchTemplate};
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let markdown = concat!(
            "# 市域公共数据授权运营研究\n\n<!-- [正文] -->\n\n",
            "## 制度逻辑\n\n正文。\n",
        );
        let font_items = |input: &DraftInput| {
            let bundle = ResearchSourceBundle::create(
                input,
                markdown,
                &NumberingConfig::default(),
                crate::mermaid::Format::Pdf,
                dir.path(),
            )
            .unwrap();
            let (data, files, _) = bundle
                .with_mdx(|| document(&bundle.markdown, input, &NumberingConfig::default()))
                .unwrap();
            let set = typst_engine::font_set(&crate::models::FontConfig::default()).unwrap();
            typst_engine::text_fonts_for_test(
                &TypstJob {
                    data,
                    base_dir: bundle.root(),
                    allow_filesystem: false,
                    template: Template::Research,
                    files: bundle.files(files),
                },
                &set,
            )
            .unwrap()
        };
        let hei = typst_engine::bundled_family("FZHei.ttf").unwrap();
        let xbs = typst_engine::bundled_family("XiaoBiaoSong.ttf").unwrap();
        let song = typst_engine::bundled_family("FZShuSong.ttf").unwrap();

        // 经典正文 + 终端封面：封面用终端黑体，正文保持经典书宋。
        let mut input = DraftInput {
            kind: crate::models::TemplateKind::ResearchReport,
            title_hint: "市域公共数据授权运营研究".into(),
            ..Default::default()
        };
        input.research.cover_style = ResearchCoverStyle::Terminal;
        let items = font_items(&input);
        let cover_title: Vec<_> = items
            .iter()
            .filter(|item| item.page == 1 && item.text.contains("市域公共数据"))
            .map(|item| item.family.as_str())
            .collect();
        assert!(
            !cover_title.is_empty() && cover_title.iter().all(|f| *f == hei),
            "终端封面题名应落终端黑体：{cover_title:?}"
        );
        let body_text: Vec<_> = items
            .iter()
            .filter(|item| item.page > 1 && item.text.contains("正文"))
            .map(|item| item.family.as_str())
            .collect();
        assert!(
            !body_text.is_empty() && body_text.iter().all(|f| *f == song),
            "经典正文不应被终端封面串染：{body_text:?}"
        );

        // 终端正文 + 经典封面：封面用小标宋，正文仍为终端黑体。
        input.research.template = ResearchTemplate::Terminal;
        input.research.palette = crate::models::ResearchPalette::Dark;
        input.research.cover_style = ResearchCoverStyle::Classic;
        let items = font_items(&input);
        let cover_title: Vec<_> = items
            .iter()
            .filter(|item| item.page == 1 && item.text.contains("市域公共数据"))
            .map(|item| item.family.as_str())
            .collect();
        assert!(
            !cover_title.is_empty() && cover_title.iter().all(|f| *f == xbs),
            "经典封面题名应落小标宋：{cover_title:?}"
        );
        let body_text: Vec<_> = items
            .iter()
            .filter(|item| item.page > 1 && item.text.contains("正文"))
            .map(|item| item.family.as_str())
            .collect();
        assert!(
            !body_text.is_empty() && body_text.iter().all(|f| *f == hei),
            "终端正文应保持终端黑体：{body_text:?}"
        );
    }
}
