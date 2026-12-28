/// Markdown 顶部 front matter 中的共享元数据。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Metadata {
    pub security: Option<String>,
    /// 保密年限，与密级分列两个变量；排版时以五角星连接（如 机密★5年）
    pub security_years: Option<String>,
    pub doc_type: Option<String>,
    pub doc_number: Option<String>,
    pub version: Option<String>,
    pub institution: Option<String>,
    pub date: Option<String>,
    pub title: Option<String>,
    /// 公文格式正文首页主标题的副标题（不在封面重复排）。
    pub subtitle: Option<String>,
    /// 封面标识行：项目编号、期号、课题编号或原文出处，印在文种下方。
    pub ident: Option<String>,
    /// 封面署名行：课题组、编译审校等，印在落款上方（仅研究类）。
    pub byline: Option<String>,
    /// 外文翻译的原文题名，印在中文题名下方。
    pub original_title: Option<String>,
    /// 封面题名的分行（宿主按词边界算好），见 `cover::title_lines`。
    pub title_lines: Option<Vec<String>>,
    /// 封面题名横向压缩比（百分比，100 为不压缩），见 `cover::title_scale`。
    pub title_scale: Option<usize>,
    pub bibliography: Option<String>,
    /// 研究报告的模板/正文格式：classic、terminal 或 official（公文格式）。
    pub template: Option<String>,
    /// 封面版式（与正文模板解耦）：classic、terminal、gov-red、gov-black、whitepaper、briefing、archive、blueprint。
    pub cover_style: Option<String>,
    /// 公文格式的四级标题编号样式；缺省按宿主的默认设置。
    pub heading_numbering: Option<crate::models::NumberingConfig>,
}

/// 解析并剥离文档开头由 `---` 包围的简单 `键: 值` front matter。
///
/// 未闭合的 front matter 按普通 Markdown 原样返回。
pub fn parse(content: &str) -> (Metadata, String) {
    let mut lines = content.lines();
    if lines
        .next()
        .map(|line| line.trim_start_matches('\u{feff}').trim())
        != Some("---")
    {
        return (Metadata::default(), content.to_string());
    }

    let mut metadata = Metadata::default();
    let mut consumed = 1usize;
    let mut closed = false;

    for line in lines {
        consumed += 1;
        let trimmed = line.trim();
        if trimmed == "---" {
            closed = true;
            break;
        }
        let Some((key, value)) = trimmed.split_once([':', '：']) else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "密级" | "security" => metadata.security = Some(value.into()),
            "年限" | "保密年限" | "保密期限" | "years" => {
                metadata.security_years = Some(value.into())
            }
            "文件类型" | "类型" | "doctype" => metadata.doc_type = Some(value.into()),
            "文件编号" | "编号" | "number" => metadata.doc_number = Some(value.into()),
            "文件版本号" | "版本" | "version" => metadata.version = Some(value.into()),
            "撰写单位" | "单位" | "institution" => metadata.institution = Some(value.into()),
            "撰写时间" | "时间" | "日期" | "date" => metadata.date = Some(value.into()),
            "文件名称" | "标题" | "title" => metadata.title = Some(value.into()),
            "副标题" | "subtitle" => metadata.subtitle = Some(value.into()),
            "标识行" | "期号" | "项目编号" | "课题编号" | "原文出处" | "ident" => {
                metadata.ident = Some(value.into())
            }
            "署名" | "署名行" | "课题组" | "byline" => metadata.byline = Some(value.into()),
            "外文原题" | "原文题名" | "original" => {
                metadata.original_title = Some(value.into())
            }
            "题名分行" | "title_lines" => {
                metadata.title_lines = Some(value.split('｜').map(str::to_string).collect())
            }
            "题名压缩" | "title_scale" => {
                metadata.title_scale = value
                    .trim_end_matches(['%', '％'])
                    .trim()
                    .parse::<usize>()
                    .ok()
            }
            "bibliography" => metadata.bibliography = Some(value.into()),
            "研究模板" | "模板" | "研究格式" | "排版格式" | "template" | "layout" => {
                metadata.template = Some(value.into())
            }
            "封面版式" | "封面样式" | "cover-style" | "cover_style" => {
                metadata.cover_style = Some(value.into())
            }
            "标题编号" | "标题编号样式" | "heading-numbering" => {
                if let Some(styles) = crate::research::numbering::parse_styles(value) {
                    metadata.heading_numbering = Some(styles);
                }
            }
            _ => {}
        }
    }

    if !closed {
        return (Metadata::default(), content.to_string());
    }

    let body = content
        .lines()
        .skip(consumed)
        .collect::<Vec<_>>()
        .join("\n");
    (metadata, body)
}

/// 把常见年月写法统一为“YYYY 年 M 月”；无法识别时保留原文。
pub fn normalize_date(raw: &str) -> String {
    static DATE_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = DATE_RE.get_or_init(|| {
        regex::Regex::new(r"^(\d{4})\s*[-/.年]\s*(\d{1,2})\s*月?$").expect("年月正则必须合法")
    });
    if let Some(caps) = re.captures(raw.trim()) {
        let month: u32 = caps[2].parse().unwrap_or(0);
        return format!("{} 年 {} 月", &caps[1], month);
    }
    raw.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_bibliography_and_removes_front_matter() {
        let md = "---\nbibliography: refs/library.bib\n密级: 内部\n---\n# 标题\n";
        let (meta, body) = parse(md);
        assert_eq!(meta.bibliography.as_deref(), Some("refs/library.bib"));
        assert_eq!(meta.security.as_deref(), Some("内部"));
        assert_eq!(body, "# 标题");
    }

    #[test]
    fn parses_cover_ident_byline_and_original_title() {
        let md = "---\n标识行: 二〇二六年第3期\n署名: 某课题组\n外文原题: AI RMF 1.0\n---\n正文\n";
        let (meta, _body) = parse(md);
        assert_eq!(meta.ident.as_deref(), Some("二〇二六年第3期"));
        assert_eq!(meta.byline.as_deref(), Some("某课题组"));
        assert_eq!(meta.original_title.as_deref(), Some("AI RMF 1.0"));
        let (meta, _body) = parse("---\n题名分行: 上行｜下行\n题名压缩: 96%\n---\n");
        assert_eq!(meta.title_lines, Some(vec!["上行".into(), "下行".into()]));
        assert_eq!(meta.title_scale, Some(96));
    }

    #[test]
    fn parses_security_and_years_as_separate_fields() {
        let md = "---\n密级: 机密\n年限: 5年\n---\n# 标题\n";
        let (meta, _body) = parse(md);
        assert_eq!(meta.security.as_deref(), Some("机密"));
        assert_eq!(meta.security_years.as_deref(), Some("5年"));
    }

    #[test]
    fn security_years_accepts_aliases() {
        for key in ["年限", "保密年限", "保密期限", "years"] {
            let md = format!("---\n{}: 长期\n---\n# 标题\n", key);
            let (meta, _body) = parse(&md);
            assert_eq!(meta.security_years.as_deref(), Some("长期"), "键 {}", key);
        }
    }

    #[test]
    fn parses_front_matter_after_utf8_bom() {
        let md = "\u{feff}---\nbibliography: refs.bib\n---\n正文 [@a]\n";
        let (meta, body) = parse(md);
        assert_eq!(meta.bibliography.as_deref(), Some("refs.bib"));
        assert_eq!(body, "正文 [@a]");
    }

    #[test]
    fn parses_research_heading_numbering() {
        let md = "---\n标题编号: chapter_digit,full_digit_paren,chinese_paren,section_digit\n---\n正文\n";
        let (meta, body) = parse(md);
        let styles = meta.heading_numbering.expect("应解析标题编号");
        assert_eq!(
            crate::research::numbering::render_heading(&styles, 2, 1),
            "第1章　"
        );
        assert_eq!(
            crate::research::numbering::render_heading(&styles, 3, 1),
            "（1）"
        );
        assert_eq!(
            crate::research::numbering::render_heading(&styles, 4, 1),
            "（一）"
        );
        assert_eq!(
            crate::research::numbering::render_heading(&styles, 5, 1),
            "第1节　"
        );
        assert_eq!(body, "正文");

        let (bad, _) = parse("---\n标题编号: chinese,bad\n---\n正文\n");
        assert!(bad.heading_numbering.is_none(), "坏值不应改变默认口径");
    }

    #[test]
    fn unclosed_front_matter_is_left_untouched() {
        let md = "---\nbibliography: refs.bib\n正文\n";
        let (meta, body) = parse(md);
        assert_eq!(meta, Metadata::default());
        assert_eq!(body, md);
    }

    #[test]
    fn normalizes_cover_date_to_month() {
        assert_eq!(normalize_date("2026-07"), "2026 年 7 月");
        assert_eq!(normalize_date("2026/7"), "2026 年 7 月");
        assert_eq!(normalize_date("2026年07月"), "2026 年 7 月");
        assert_eq!(normalize_date("二〇二六年七月"), "二〇二六年七月");
    }
}
