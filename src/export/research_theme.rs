//! 研究终端的 Word 白图适配：保留 mdx 的语义、分页、目录和公式，仅改视觉样式。
//! Word 的整页底色打印依赖阅读器设置，统一使用白图，暗场阅读由 PDF 承担。

use anyhow::{Context, Result};
use std::{
    io::{Cursor, Read, Write},
    path::Path,
};

/// 研究终端样式作用范围：正文与封面同为终端时整份适配；封面版式与正文解耦后
/// 只改正文节或只改封面节，避免一端的终端样式串染另一端。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StyleScope {
    Whole,
    BodyOnly,
    CoverOnly,
}

pub(super) fn style_docx(path: &Path, scope: StyleScope) -> Result<()> {
    let source = crate::memory_io::read_output(path)?;
    let mut archive = zip::ZipArchive::new(Cursor::new(source))?;
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let name = entry.name()?.into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        if name.starts_with("word/") && name.ends_with(".xml") {
            let xml = String::from_utf8(bytes).context("Word XML 不是 UTF-8")?;
            bytes = style_xml(&name, &xml, scope).into_bytes();
        }
        output.start_file(name, options)?;
        output.write_all(&bytes)?;
    }
    crate::memory_io::write_output(path, &output.finish()?.into_inner())?;
    Ok(())
}

fn style_xml(name: &str, xml: &str, scope: StyleScope) -> String {
    // 封面独立成第一节（sectPr 结束封面节）：只改正文节时不碰封面字体与边框；
    // 只改封面节时只改首节（封面），正文节保持原版式。
    if name == "word/document.xml"
        && scope != StyleScope::Whole
        && let Some(pos) = xml.find("</w:sectPr>")
    {
        let split_at = pos + "</w:sectPr>".len();
        let head = &xml[..split_at];
        let tail = &xml[split_at..];
        return match scope {
            StyleScope::BodyOnly => {
                let tail = style_terminal_body_xml(tail, false);
                format!("{head}{tail}")
            }
            StyleScope::CoverOnly => {
                let head = style_terminal_body_xml(head, false);
                format!("{head}{tail}")
            }
            StyleScope::Whole => unreachable!(),
        };
    }
    if scope == StyleScope::CoverOnly {
        // styles.xml / 页眉页脚是正文用的，只改封面时不碰。
        return xml.to_string();
    }
    style_terminal_body_xml(xml, name == "word/styles.xml")
}

fn style_terminal_body_xml(xml: &str, is_styles: bool) -> String {
    // 正则只编译一次：每次调用都重编译既慢又没必要。
    static FONTS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static BORDERS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static HEADINGS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static MARGINS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    // 只改字体声明，不替换正文中可能提及的字体名称或研究内容。
    let fonts =
        FONTS.get_or_init(|| regex::Regex::new(r"<w:rFonts\b[^>]*/>").expect("字体声明正则"));
    let mut xml = fonts
        .replace_all(xml, |caps: &regex::Captures<'_>| {
            let formatted = caps[0]
                .replace("FZShuSong-Z01", "FZHei-B01")
                .replace("FZKai-Z03", "FZHei-B01")
                .replace("FZXiaoBiaoSong-B05", "FZHei-B01");
            formatted
                .replace("w:ascii=\"FZHei-B01\"", "w:ascii=\"JetBrains Mono\"")
                .replace("w:hAnsi=\"FZHei-B01\"", "w:hAnsi=\"JetBrains Mono\"")
                .replace("w:cs=\"FZHei-B01\"", "w:cs=\"JetBrains Mono\"")
        })
        .into_owned();
    let borders = BORDERS.get_or_init(|| {
        regex::Regex::new(r"<w:(?:top|bottom|left|right|insideH|insideV)\b[^>]*/>")
            .expect("边框正则")
    });
    xml = borders
        .replace_all(&xml, |caps: &regex::Captures<'_>| {
            caps[0].replace("000000", "A0ADB3")
        })
        .into_owned();
    if is_styles {
        let headings = HEADINGS.get_or_init(|| {
            regex::Regex::new(r#"(?s)<w:style\b[^>]*w:styleId="Heading[123]".*?</w:style>"#)
                .expect("标题样式正则")
        });
        xml = headings
            .replace_all(&xml, |caps: &regex::Captures<'_>| {
                caps[0].replace("<w:rPr>", "<w:rPr><w:color w:val=\"B53D30\"/>")
            })
            .into_owned();
    } else if xml.contains("<w:pgMar") {
        let frame = "<w:pgBorders w:offsetFrom=\"page\"><w:top w:val=\"single\" w:sz=\"4\" w:space=\"24\" w:color=\"A0ADB3\"/><w:left w:val=\"single\" w:sz=\"4\" w:space=\"24\" w:color=\"A0ADB3\"/><w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"24\" w:color=\"A0ADB3\"/><w:right w:val=\"single\" w:sz=\"4\" w:space=\"24\" w:color=\"A0ADB3\"/></w:pgBorders>";
        // pgBorders 位于页尺寸、页边距之后，遵守 WordprocessingML 的节属性顺序。
        let margins =
            MARGINS.get_or_init(|| regex::Regex::new(r"<w:pgMar\b[^>]*/>").expect("页边距正则"));
        xml = margins
            .replace_all(&xml, |caps: &regex::Captures<'_>| {
                format!("{}{frame}", &caps[0])
            })
            .into_owned();
    }
    xml
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_theme_changes_formatting_without_rewriting_report_text() {
        let xml = r#"<w:document><w:rFonts w:eastAsia="FZShuSong-Z01"/><w:t>FZShuSong-Z01 研究结论</w:t><w:pgMar w:top="100"/></w:document>"#;
        let themed = style_xml("word/document.xml", xml, StyleScope::Whole);
        assert!(themed.contains("w:eastAsia=\"FZHei-B01\""));
        assert!(themed.contains("<w:t>FZShuSong-Z01 研究结论</w:t>"));
        assert!(themed.contains("<w:pgBorders"));
    }

    #[test]
    fn separate_cover_keeps_cover_fonts_and_borders() {
        let xml = concat!(
            r#"<w:document><w:body><w:p><w:r><w:rFonts w:eastAsia="FZXiaoBiaoSong-B05"/></w:r></w:p>"#,
            r#"<w:p><w:pPr><w:sectPr><w:pgMar w:top="100"/></w:sectPr></w:pPr></w:p>"#,
            r#"<w:p><w:r><w:rFonts w:eastAsia="FZShuSong-Z01"/></w:r></w:p><w:sectPr><w:pgMar w:top="100"/></w:sectPr>"#,
            r#"</w:body></w:document>"#
        );
        let themed = style_xml("word/document.xml", xml, StyleScope::BodyOnly);
        assert!(themed.contains("w:eastAsia=\"FZXiaoBiaoSong-B05\""));
        assert!(themed.contains("w:eastAsia=\"FZHei-B01\""));
        assert_eq!(themed.matches("<w:pgBorders").count(), 1);

        // 只改封面：封面换终端字体并加边框，正文保持小标宋/书宋。
        let cover_only = style_xml("word/document.xml", xml, StyleScope::CoverOnly);
        assert!(cover_only.contains("w:eastAsia=\"FZHei-B01\""));
        assert!(cover_only.contains("w:eastAsia=\"FZShuSong-Z01\""));
        assert_eq!(cover_only.matches("<w:pgBorders").count(), 1);
        assert_eq!(
            style_xml("word/styles.xml", "<w:styles/>", StyleScope::CoverOnly),
            "<w:styles/>"
        );
    }

    #[test]
    fn terminal_word_export_keeps_editable_content_and_report_fields() {
        use crate::models::{DraftInput, NumberingConfig, ResearchTemplate, TemplateKind};
        let dir = tempfile::tempdir().unwrap();
        crate::storage::set_test_config_dir(Some(dir.path().into()));
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            ..Default::default()
        };
        input.research.template = ResearchTemplate::Terminal;
        input.research.institution = "报告测试单位".into();
        let path = dir.path().join("terminal.docx");
        crate::export::research::write_docx(&path, &input,
            "# 模板研究报告\n\n<!-- [目录] -->\n\n<!-- [正文] -->\n\n## 研究背景\n\n结论保留，公式 $x^2$。\n", &NumberingConfig::default()).unwrap();
        let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        let mut document = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut document)
            .unwrap();
        assert!(document.contains("模板研究报告"));
        assert!(document.contains("结论保留"));
        assert!(document.contains("报告测试单位"));
        assert!(document.contains("TOC"));
        assert!(document.contains("<w:pgBorders"));
        assert!(document.contains("JetBrains Mono"));
        let mut styles = String::new();
        archive
            .by_name("word/styles.xml")
            .unwrap()
            .read_to_string(&mut styles)
            .unwrap();
        assert!(styles.contains("B53D30"));
        crate::storage::set_test_config_dir(None);
    }
}
