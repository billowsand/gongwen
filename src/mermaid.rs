//! Mermaid 图表的本机渲染与导出缓存。源码始终保留在 Markdown 中。
//!
//! 一张图的来路：引擎解析排版出 SVG（配色取自 [`DiagramTheme`]，字体随文种）→
//! 按实际字号把图摆到版心宽的画布上 → 用随包字体转 PNG（预览、Word）或 PDF（TeX）。
//! 各导出器照旧把图片铺满画布，图内文字因此总是设定的字号：小图不会被放大成大字，
//! 超出版心的图缩放到可用区域并显示警告，提醒字号可能低于下限。
//!
//! 全部图种都由 merman（纯 Rust，与 Zed 的 Markdown 预览同一引擎，不引浏览器）
//! 解析排版：flowchart / graph（泳道图用 subgraph 分组表达）、sequenceDiagram、
//! gantt、pie、timeline。配色经同一套主题角色、分类色与作用域 CSS 下发，各图种的
//! 线宽、字体、底色一致。桑基图、雷达图经实测版式不成熟，暂不支持，check 会给出提示。

use crate::document::figure_size;
use crate::models::DiagramTheme;
use crate::storage::MERMAID_CACHE_DIR;
use anyhow::{Context, Result, anyhow, bail};
use eframe::egui;
use merman::svg::{
    CssOverridePolicy, RootBackgroundPostprocessor, ScopedCssPostprocessor, SvgPipeline,
};
use merman::{MermaidConfig, Renderer};
use merman_render::text::TextStyle;
use resvg::{tiny_skia, usvg};
use sha2::{Digest, Sha256};
use skrifa::MetadataProvider;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// 警告 sidecar 的体积上限：正常只有一两百字节，读到超限说明不是我们写的。
const MAX_WARNING_BYTES: u64 = 64 * 1024;

/// 资源库里最多保留多少条图表缓存（图 + 警告各占一条）。缓存进库后没有
/// 「一图一文件」的自然上限，超过就按新近程度裁掉旧条目，下次用到再重渲染。
const MAX_CACHE_ENTRIES: usize = 512;
/// 配色、字体、画布算法或引擎版本变了都要改这里，旧缓存随之失效。
const STYLE_VERSION: &str = "gongwen-mermaid-v11/merman-0.12";

/// 排版用的字号（px）。按 18px 测量中文，再换算到纸面字号；
/// 原生时间线和饼图的固定几何留白也随之收紧，文字不缩小。
const LAYOUT_FONT_PX: f64 = 18.0;
/// PNG 的分辨率：Word 与预览共用，打印不发虚。
const PNG_DPI: f64 = 300.0;
/// 公文版心（GB/T 9704）：156 × 225 mm，与研究报告的 `md2tex.cls` 同宽同高。
const OFFICIAL_TEXT_WIDTH_PT: f64 = 156.0 / 25.4 * 72.0;
const OFFICIAL_TEXT_HEIGHT_PT: f64 = 225.0 / 25.4 * 72.0;
/// 公文里一张图最多占版心高的这个比例，给图题和上下文留地方。
const OFFICIAL_MAX_HEIGHT_RATIO: f64 = 0.7;
const RESEARCH_TEXT_WIDTH_PT: f64 = figure_size::TEXT_WIDTH_MM / 25.4 * 72.0;
const RESEARCH_TEXT_HEIGHT_PT: f64 = figure_size::TEXT_HEIGHT_MM / 25.4 * 72.0;

/// 画图要用的随包字体：公文仿宋（合成字体，西文数字取仿宋_GB2312 字面）、研究报告
/// 方正黑体，方正书宋兜住 GBK 生僻字。
const FONT_FILES: &[&str] = &["GWFangSong.ttf", "FZShuSong.ttf", "FZHei.ttf"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Style {
    Official,
    Research,
}

impl Style {
    /// 图内文字：公文用仿宋，与正文一脉；研究报告用黑体，与图题、表头同一路。
    fn font_family(self) -> &'static str {
        match self {
            Self::Official => "GW FangSong, FZShuSong-Z01, serif",
            Self::Research => "FZHei-B01, sans-serif",
        }
    }

    /// 图内字号（pt）：公文小四，比三号正文低两档；研究报告五号，刻度和连线标签也不低于此字号。
    fn font_pt(self) -> f64 {
        match self {
            Self::Official => 12.0,
            Self::Research => 10.5,
        }
    }

    /// 节点边框与连线落到纸面上的线宽（pt）。
    fn stroke_pt(self) -> (f64, f64) {
        match self {
            Self::Official => (1.0, 0.9),
            Self::Research => (0.75, 0.65),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Png,
    Pdf,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Pdf => "pdf",
        }
    }
}

/// 当前选用的配色，存 [`DiagramTheme::ALL`] 里的下标。预览在界面线程、导出在
/// 后台线程，都从这里取，与 `theme::set_current_paper` 同一种做法。
static THEME: AtomicU8 = AtomicU8::new(0);

pub(crate) fn set_theme(theme: DiagramTheme) {
    let index = DiagramTheme::ALL
        .iter()
        .position(|candidate| *candidate == theme)
        .unwrap_or(0);
    THEME.store(index as u8, Ordering::Relaxed);
}

pub(crate) fn current_theme() -> DiagramTheme {
    DiagramTheme::ALL
        .get(THEME.load(Ordering::Relaxed) as usize)
        .copied()
        .unwrap_or_default()
}

/// 「按文种自动」落到具体配色。
fn resolve(theme: DiagramTheme, style: Style) -> DiagramTheme {
    match (theme, style) {
        (DiagramTheme::Auto, Style::Official) => DiagramTheme::Ink,
        (DiagramTheme::Auto, Style::Research) => DiagramTheme::Navy,
        (theme, _) => theme,
    }
}

/// 一套配色。颜色只帮着分层次，不单独承载含义：黑白打印时靠线框和形状仍读得出。
/// 红色一概不用，留给红头、套红与修订标记。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Palette {
    /// 节点的填色、边框与文字。
    pub fill: &'static str,
    pub stroke: &'static str,
    pub text: &'static str,
    /// 连线与箭头，比边框略浅，让节点压得住线。
    pub line: &'static str,
    /// 判断（菱形）节点的填色：分支一眼就找得到。
    pub decision: &'static str,
    /// 子图（分组框）的底色与虚线框。
    pub cluster_fill: &'static str,
    pub cluster_stroke: &'static str,
    /// 分类色：目前供饼图扇区循环取色（其余图种尚未开放）。一律浅中调：亮色靠
    /// 色相区分、深色只做锚点，黑白打印下灰阶仍可辨；红色不用。
    pub category: &'static [&'static str; 8],
}

pub(crate) fn palette(theme: DiagramTheme, style: Style) -> Palette {
    match resolve(theme, style) {
        DiagramTheme::Auto | DiagramTheme::Ink => Palette {
            fill: "#FFFFFF",
            stroke: "#1A1A1A",
            text: "#111111",
            line: "#262626",
            decision: "#FFFFFF",
            cluster_fill: "#FFFFFF",
            cluster_stroke: "#808080",
            category: &[
                "#F0F0F0", "#DDDDDD", "#C8C8C8", "#B2B2B2", "#9C9C9C", "#868686", "#6E6E6E",
                "#565656",
            ],
        },
        DiagramTheme::Gray => Palette {
            fill: "#F2F2F2",
            stroke: "#4D4D4D",
            text: "#1A1A1A",
            line: "#5C5C5C",
            decision: "#E1E1E1",
            cluster_fill: "#FAFAFA",
            cluster_stroke: "#A6A6A6",
            category: &[
                "#F4F4F4", "#E4E4E4", "#D2D2D2", "#C0C0C0", "#ACACAC", "#969696", "#7E7E7E",
                "#666666",
            ],
        },
        DiagramTheme::Navy => Palette {
            fill: "#EAF0F7",
            stroke: "#1F3A5F",
            text: "#15263D",
            line: "#3E5674",
            decision: "#FBF2DE",
            cluster_fill: "#F6F8FB",
            cluster_stroke: "#8EA3BB",
            category: &[
                "#AFC8E3", "#E2C184", "#9CC6B2", "#C8B48F", "#7E9CC0", "#EAD9AC", "#6FA08C",
                "#B7A273",
            ],
        },
        DiagramTheme::Celadon => Palette {
            fill: "#E6F1ED",
            stroke: "#2E6A5A",
            text: "#15302A",
            line: "#4A7668",
            decision: "#F6F2E6",
            cluster_fill: "#F4F8F6",
            cluster_stroke: "#90B3A7",
            category: &[
                "#A9D2C2", "#E2C184", "#8FBFAE", "#C8B48F", "#7CB3A0", "#EAD9AC", "#5E9783",
                "#B7A273",
            ],
        },
    }
}

/// Mermaid 围栏后的可选图题；研究报告的锚点也从这一行剥出。
pub(crate) fn caption(line: &str) -> Option<(&str, Option<&str>)> {
    let text = line.trim();
    let text = text
        .strip_prefix("图：")
        .or_else(|| text.strip_prefix("图:"))?;
    let (text, label) = crate::export::crossref::split_label(text.trim());
    Some((text.trim(), label))
}

pub(crate) fn is_open(line: &str) -> bool {
    crate::markdown_syntax::is_mermaid_open(line)
}

pub(crate) fn is_close(line: &str) -> bool {
    line.trim() == "```"
}

/// 按随包字体的真实字宽量文字。merman 自带的量法照浏览器常见西文字体的字宽表估，
/// 对仿宋、方正黑体估得不准：框小了字会撑出菱形，框大了又空。宽度改用画图时
/// 同一支字体的字宽，行高、折行仍交给 merman。
fn measure_width(text: &str, style: &TextStyle) -> f64 {
    let fonts = fonts();
    let names: Vec<&str> = style
        .font_family
        .as_deref()
        .unwrap_or("")
        .split(',')
        .map(|name| name.trim().trim_matches(['"', '\'']))
        .filter(|name| !name.is_empty())
        .collect();
    let families: Vec<usvg::fontdb::Family> = names
        .iter()
        .map(|name| match *name {
            "serif" => usvg::fontdb::Family::Serif,
            "sans-serif" => usvg::fontdb::Family::SansSerif,
            name => usvg::fontdb::Family::Name(name),
        })
        .chain([usvg::fontdb::Family::Serif])
        .collect();
    let face = fonts.query(&usvg::fontdb::Query {
        families: &families,
        ..usvg::fontdb::Query::default()
    });
    // 缺字按全角一个字、半角半个字估，与浏览器退回后备字体时相差不大。
    let fallback = |ch: char| if ch.is_ascii() { 0.5 } else { 1.0 };
    let ems = |line: &str| -> f64 {
        face.and_then(|id| {
            fonts.with_face_data(id, |data, index| {
                let font = skrifa::FontRef::from_index(data, index).ok()?;
                let metrics = font.metrics(
                    skrifa::instance::Size::unscaled(),
                    skrifa::instance::LocationRef::default(),
                );
                let unit = f64::from(metrics.units_per_em);
                let glyph_metrics = font.glyph_metrics(
                    skrifa::instance::Size::unscaled(),
                    skrifa::instance::LocationRef::default(),
                );
                Some(
                    line.chars()
                        .map(|ch| {
                            font.charmap()
                                .map(ch)
                                .and_then(|glyph| glyph_metrics.advance_width(glyph))
                                .map_or(fallback(ch), |advance| f64::from(advance) / unit)
                        })
                        .sum::<f64>(),
                )
            })?
        })
        .unwrap_or_else(|| line.chars().map(fallback).sum())
    };
    text.lines().map(ems).fold(0.0, f64::max) * style.font_size
}

fn readable_text_color(hex: &str) -> &'static str {
    let Some(hex) = hex.strip_prefix('#') else {
        return "#111111";
    };
    let channel = |range: std::ops::Range<usize>| {
        hex.get(range)
            .and_then(|part| u8::from_str_radix(part, 16).ok())
    };
    let Some((red, green, blue)) = channel(0..2)
        .zip(channel(2..4))
        .zip(channel(4..6))
        .map(|((red, green), blue)| (red, green, blue))
    else {
        return "#111111";
    };
    let luminance = 0.299 * f64::from(red) + 0.587 * f64::from(green) + 0.114 * f64::from(blue);
    if luminance > 150.0 {
        "#111111"
    } else {
        "#FFFFFF"
    }
}

/// 按（文风、主题）复用长期存活的 `Renderer`：其内部 `OnceLock` 缓存排版引擎与解析器，
/// 每次新建会丢掉这份缓存。这里缓存 `Arc<Renderer>` 共享同一实例（不能按值 clone，否则会拷贝 OnceLock）。
type RendererCache = HashMap<(u8, u8), Arc<Renderer>>;

fn renderer(style: Style, theme: DiagramTheme) -> Arc<Renderer> {
    static RENDERERS: OnceLock<Mutex<RendererCache>> = OnceLock::new();
    let map = RENDERERS.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (style as u8, theme as u8);
    if let Some(found) = map
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&key)
    {
        return Arc::clone(found);
    }
    let built = Arc::new(build_renderer(style, theme));
    map.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(key, Arc::clone(&built));
    built
}

fn build_renderer(style: Style, theme: DiagramTheme) -> Renderer {
    let palette = palette(theme, style);
    // 线宽按落到纸面上的 pt 定，换算回排版时的 px。
    let scale = style.font_pt() / LAYOUT_FONT_PX;
    let (node_pt, line_pt) = style.stroke_pt();
    let node = node_pt / scale;
    let line = line_pt / scale;
    // 甘特图按给定宽度铺开（默认 1184 px），取版心宽换算回排版 px，落纸时不再缩小。
    let text_width = match style {
        Style::Official => OFFICIAL_TEXT_WIDTH_PT,
        Style::Research => RESEARCH_TEXT_WIDTH_PT,
    } / scale;
    let Palette {
        fill,
        stroke,
        text,
        line: line_color,
        decision,
        cluster_fill,
        cluster_stroke,
        category,
    } = palette;
    // 标题略大，刻度与正文同号，避免中文日期和分支文字低于字号下限。
    let title_px = LAYOUT_FONT_PX + 2.0;
    let tick_px = LAYOUT_FONT_PX;
    // merman 按 SVG 根元素的 id 给这些规则加作用域，排在 Mermaid 自带样式之后，
    // 同权重下后写的生效。框用节点线宽与主色，线用连线线宽与线色，各图种一个样。
    // 甘特的「今天」竖线随渲染日期漂移，纸面上没有意义，缓存也会过期，一律不画。
    let css = format!(
        ".node rect,.node circle,.node ellipse,.node polygon,.node path\
         {{fill:{fill};stroke:{stroke};stroke-width:{node:.2}px;}}\n         .node polygon{{fill:{decision};}}\n         .flowchart-link,.edgePath .path{{stroke:{line_color};stroke-width:{line:.2}px;}}\n         .marker,.marker.cross{{fill:{line_color};stroke:{line_color};}}\n         .arrowheadPath{{fill:{line_color};}}\n         marker path{{fill:{line_color};}}\n         .edgeLabel rect{{opacity:1;fill:#FFFFFF;}}\n         .cluster rect{{fill:{cluster_fill};stroke:{cluster_stroke};\
         stroke-width:{line:.2}px;stroke-dasharray:6 3;}}\n         text{{fill:{text};font-family:{family};font-size:{LAYOUT_FONT_PX}px!important;}}\n         .cluster-label text,.cluster text{{fill:{stroke};}}\n         .pieTitleText,.titleText,&>text{{font-size:{title_px}px!important;font-weight:normal;fill:{text};}}\n         .actor,.note,.labelBox,.activation0,.activation1,.activation2\
         {{stroke-width:{node:.2}px;}}\n         .actor-line,.messageLine0,.messageLine1{{stroke-width:{line:.2}px;}}\n         .loopLine{{stroke:{cluster_stroke};stroke-width:{line:.2}px;stroke-dasharray:6 3;}}\n         .task{{stroke-width:{node:.2}px;}}\n         .today{{display:none;}}\n         .grid .tick line{{stroke:{cluster_stroke};stroke-width:{half:.2}px;opacity:1;}}\n         .grid .tick text{{fill:{text};font-size:{tick_px}px!important;}}\n         .timeline-node .node-bkg{{fill:{decision};stroke:{stroke};stroke-width:{node:.2}px;}}\n         .taskWrapper .timeline-node .node-bkg{{fill:{fill};}}\n         .eventWrapper .timeline-node .node-bkg{{fill:#FFFFFF;}}\n         .timeline-node line{{stroke:none;}}\n         .timeline-node text{{fill:{text};}}\n         .lineWrapper line{{stroke:{line_color};stroke-width:{line:.2}px;}}",
        half = line / 2.0,
        family = style.font_family(),
    );

    let canvas = "#FFFFFF";
    let subtle_text = text;
    let mut theme_variables = serde_json::Map::new();
    let pairs = [
        ("background", canvas),
        ("primaryColor", fill),
        ("mainBkg", fill),
        ("secondaryColor", cluster_fill),
        ("tertiaryColor", decision),
        ("primaryTextColor", text),
        ("nodeTextColor", text),
        ("textColor", text),
        ("titleColor", text),
        ("secondaryTextColor", subtle_text),
        ("tertiaryTextColor", subtle_text),
        ("primaryBorderColor", stroke),
        ("nodeBorder", stroke),
        ("lineColor", line_color),
        ("arrowheadColor", line_color),
        ("edgeLabelBackground", canvas),
        ("clusterBkg", cluster_fill),
        ("clusterBorder", cluster_stroke),
        ("noteBkgColor", decision),
        ("noteBorderColor", stroke),
        ("noteTextColor", text),
        ("actorBkg", fill),
        ("actorBorder", stroke),
        ("actorTextColor", text),
        ("actorLineColor", line_color),
        ("signalColor", line_color),
        ("signalTextColor", text),
        ("labelTextColor", text),
        ("loopTextColor", text),
        ("labelBoxBkgColor", cluster_fill),
        ("labelBoxBorderColor", stroke),
        ("activationBkgColor", fill),
        ("activationBorderColor", stroke),
        ("classText", text),
        ("labelColor", text),
        ("transitionColor", line_color),
        ("transitionLabelColor", text),
        ("stateLabelColor", text),
        ("stateBkg", fill),
        ("stateBorder", stroke),
        ("specialStateColor", line_color),
        ("compositeBackground", canvas),
        ("attributeBackgroundColorOdd", fill),
        ("attributeBackgroundColorEven", cluster_fill),
        ("rowOdd", fill),
        ("rowEven", cluster_fill),
        ("requirementBackground", fill),
        ("requirementBorderColor", stroke),
        ("requirementTextColor", text),
        ("relationColor", line_color),
        ("relationLabelBackground", canvas),
        ("relationLabelColor", text),
        ("requirementEdgeLabelBackground", canvas),
        ("pieTitleTextColor", text),
        ("pieSectionTextColor", text),
        ("pieLegendTextColor", subtle_text),
        ("pieStrokeColor", stroke),
        ("pieOuterStrokeColor", stroke),
        ("commitLabelColor", text),
        ("commitLabelBackground", fill),
        ("commitLineColor", line_color),
        ("tagLabelColor", text),
        ("tagLabelBackground", fill),
        ("tagLabelBorder", stroke),
        ("quadrant1Fill", fill),
        ("quadrant2Fill", cluster_fill),
        ("quadrant3Fill", canvas),
        ("quadrant4Fill", decision),
        ("quadrant1TextFill", text),
        ("quadrant2TextFill", text),
        ("quadrant3TextFill", text),
        ("quadrant4TextFill", text),
        ("quadrantPointFill", line_color),
        ("quadrantPointTextFill", text),
        ("quadrantTitleFill", text),
        ("quadrantXAxisTextFill", subtle_text),
        ("quadrantYAxisTextFill", subtle_text),
        ("quadrantExternalBorderStrokeFill", stroke),
        ("quadrantInternalBorderStrokeFill", stroke),
        ("archEdgeColor", line_color),
        ("archEdgeArrowColor", line_color),
        ("archGroupBorderColor", cluster_stroke),
        ("emUiFill", fill),
        ("emUiStroke", stroke),
        ("emRelationStroke", line_color),
        ("emArrowhead", line_color),
        ("emSwimlaneBackgroundOdd", cluster_fill),
        ("emSwimlaneBackgroundStroke", cluster_stroke),
        ("taskTextDarkColor", text),
        ("taskTextClickableColor", line_color),
        ("taskTextColor", text),
        ("taskTextOutsideColor", subtle_text),
        ("taskBkgColor", fill),
        ("taskBorderColor", stroke),
        ("activeTaskBkgColor", decision),
        ("activeTaskBorderColor", line_color),
        ("doneTaskBkgColor", cluster_fill),
        ("doneTaskBorderColor", stroke),
        ("critBkgColor", decision),
        ("critBorderColor", stroke),
        ("excludeBkgColor", cluster_fill),
        ("gridColor", stroke),
        ("todayLineColor", line_color),
        ("vertLineColor", line_color),
        ("sectionBkgColor", cluster_fill),
        ("sectionBkgColor2", decision),
        ("altSectionBkgColor", canvas),
        ("errorTextColor", text),
        ("faceColor", fill),
        ("border2", cluster_stroke),
    ];
    for (key, value) in pairs {
        theme_variables.insert(
            key.to_string(),
            serde_json::Value::String(value.to_string()),
        );
    }
    for (index, color) in category.iter().enumerate() {
        let label = readable_text_color(color);
        let entries = [
            (format!("cScale{index}"), *color),
            (format!("cScalePeer{index}"), *color),
            (format!("cScaleLabel{index}"), label),
            (format!("cScaleInv{index}"), label),
            (format!("git{index}"), *color),
            (format!("gitBranchLabel{index}"), label),
            (format!("pie{}", index + 1), *color),
            (format!("venn{}", index + 1), *color),
            (format!("fillType{index}"), *color),
            (format!("actor{index}"), *color),
        ];
        for (key, value) in entries {
            theme_variables.insert(key, serde_json::Value::String(value.to_string()));
        }
    }
    theme_variables.insert(
        "xyChart".into(),
        serde_json::json!({
            "plotColorPalette": category.join(","),
            "accentColor": category[0],
        }),
    );
    for (key, value) in [
        ("critBkgColor", decision.to_string()),
        ("critBorderColor", stroke.to_string()),
        ("pieOpacity", "1".to_string()),
        ("pieStrokeWidth", format!("{node:.2}px")),
        ("pieOuterStrokeWidth", format!("{node:.2}px")),
        ("pieTitleTextSize", format!("{title_px}px")),
        ("pieSectionTextSize", format!("{LAYOUT_FONT_PX}px")),
        ("pieLegendTextSize", format!("{LAYOUT_FONT_PX}px")),
    ] {
        theme_variables.insert(key.to_string(), serde_json::Value::String(value));
    }
    let mut root = serde_json::Map::new();
    root.insert("theme".into(), "base".into());
    root.insert("darkMode".into(), false.into());
    root.insert("fontFamily".into(), style.font_family().into());
    root.insert("fontSize".into(), LAYOUT_FONT_PX.into());
    root.insert(
        "themeVariables".into(),
        serde_json::Value::Object(theme_variables),
    );
    root.insert("htmlLabels".into(), false.into());
    root.insert(
        "flowchart".into(),
        serde_json::json!({
            "htmlLabels": false,
            "curve": "linear",
            "nodeSpacing": 28,
            "rankSpacing": 32,
            "padding": 12,
            "diagramPadding": 10,
            "wrappingWidth": 216,
            "subGraphTitleMargin": { "top": 6, "bottom": 14 },
        }),
    );
    root.insert(
        "gantt".into(),
        serde_json::json!({
            "useWidth": text_width - 24.0,
            "fontSize": LAYOUT_FONT_PX,
            "sectionFontSize": LAYOUT_FONT_PX,
            "barHeight": 32,
            "barGap": 10,
            "topPadding": 48,
            "leftPadding": 132,
            "rightPadding": 64,
            "axisFormat": "%m-%d",
        }),
    );
    root.insert(
        "sequence".into(),
        serde_json::json!({
            "actorMargin": 36, "width": 140, "height": 48,
            "messageMargin": 32, "noteMargin": 12,
            "mirrorActors": false,
        }),
    );
    root.insert(
        "pie".into(),
        serde_json::json!({ "legendPosition": "bottom" }),
    );
    root.insert("timeline".into(), serde_json::json!({ "leftMargin": 40 }));
    let pipeline = SvgPipeline::resvg_safe()
        .with_postprocessor(RootBackgroundPostprocessor::new(canvas))
        .with_postprocessor(
            ScopedCssPostprocessor::new(css)
                .with_override_policy(CssOverridePolicy::StripExistingImportant),
        );
    Renderer::builder()
        .with_site_config(MermaidConfig::from_value(serde_json::Value::Object(root)))
        .with_svg_pipeline(pipeline)
        .with_line_width_measurer(|text, style| Some(measure_width(text, style)))
        .build()
        .expect("Mermaid 渲染器配置有效")
}

/// 图头：第一个非空、非 `%%` 注释行的首词；空围栏返回空串。
fn header(source: &str) -> &str {
    source
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("%%"))
        .map(|line| line.split_whitespace().next().unwrap_or(""))
        .unwrap_or("")
}

/// 已接入的图头。merman 认得的图种更多，这里只放行调过版式的几种。
fn supported(source: &str) -> bool {
    matches!(
        header(source),
        "flowchart" | "graph" | "sequenceDiagram" | "gantt" | "pie" | "timeline"
    )
}

/// 不让单张图改版式、引外部资源；只放行已接入引擎的图种。
fn check(source: &str) -> Result<()> {
    if !supported(source) {
        bail!(
            "暂不支持的 Mermaid 图种「{}」：目前支持 flowchart/graph（含泳道分组）、\
             sequenceDiagram、gantt、pie、timeline；桑基图与雷达图暂不成熟，后续开放",
            header(source)
        );
    }
    if source.contains("%%{") {
        bail!("Mermaid 图内暂不支持 %%{{init}}%% 配置指令，样式在「图表样式」里统一设置");
    }
    for line in source.lines().map(str::trim) {
        if line == "click" || line.starts_with("click ") {
            bail!("Mermaid 图内暂不支持 click 点击链接");
        }
        // 只拦 HTML 标签；`<-->` 双向箭头这类连线写法照常放行。
        let tag = line.char_indices().any(|(index, ch)| {
            ch == '<'
                && line[index + 1..]
                    .chars()
                    .next()
                    .is_some_and(|next| next.is_ascii_alphabetic() || matches!(next, '/' | '!'))
        });
        if tag {
            bail!("Mermaid 图内暂不支持 HTML 标签：{line}");
        }
    }
    Ok(())
}

/// 测试与菜单模板校验用：按公文默认主题实际过一遍规则检查与 merman 渲染。
#[cfg(test)]
pub(crate) fn layout_svg_for_test(source: &str) -> Result<String> {
    layout_svg(source, Style::Official, DiagramTheme::default())
}

/// 图在画布上的摆法，单位 pt：画布宽高，以及排版 px 到 pt 的缩放比例。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placement {
    width: f64,
    height: f64,
    scale: f64,
}

fn placement(style: Style, width: f64, height: f64) -> Result<Placement> {
    let natural = style.font_pt() / LAYOUT_FONT_PX;
    let (text_width, max_height) = match style {
        Style::Official => (
            OFFICIAL_TEXT_WIDTH_PT,
            OFFICIAL_MAX_HEIGHT_RATIO * OFFICIAL_TEXT_HEIGHT_PT,
        ),
        Style::Research => (
            RESEARCH_TEXT_WIDTH_PT,
            figure_size::MAX_HEIGHT_RATIO * RESEARCH_TEXT_HEIGHT_PT,
        ),
    };
    let scale = natural.min(text_width / width).min(max_height / height);
    Ok(Placement {
        width: text_width,
        height: height * scale,
        scale,
    })
}

/// 警告跟随图片缓存保存，预览与导出均可提示，重新打开应用后仍可读取。
fn size_warning(style: Style, placed: Placement) -> Option<String> {
    let font = placed.scale * LAYOUT_FONT_PX;
    (font < style.font_pt() - 1e-6).then(|| {
        format!(
            "图表过大，已缩小以完整显示；图中文字约为 {font:.1} pt，低于本稿要求的 {:.1} pt。请缩短节点文字、改为纵向排列或拆成多张图。",
            style.font_pt()
        )
    })
}

/// 警告与图共用同一条逻辑引用，另存一份文本资源（`mermaid-cache/<sha>.warning`）。
///
/// 新缓存进资源库后没有物理「同名文件」可用，警告必须走独立逻辑引用；旧的
/// `with_extension("warning.txt")` 写法已删除。
fn warning_reference(relative: &str) -> String {
    format!("{relative}.warning")
}

fn warning_at(base: &Path, path: &str) -> Option<String> {
    let bytes =
        crate::images::read_limited_from_base(base, &warning_reference(path), MAX_WARNING_BYTES)
            .ok()?;
    // 读不到或不是 UTF-8 一律当没有警告（缺一行提示比把乱码当文字显示好）。
    String::from_utf8(bytes)
        .ok()
        .filter(|text| !text.is_empty())
}

/// SVG 根元素 `viewBox` 的宽高。
fn view_box(svg: &str) -> Option<(f64, f64)> {
    let start = svg.find("viewBox=\"")? + "viewBox=\"".len();
    let end = start + svg[start..].find('"')?;
    let numbers: Vec<f64> = svg[start..end]
        .split([' ', ','])
        .filter(|part| !part.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    match numbers.as_slice() {
        [_, _, width, height] if *width > 0.0 && *height > 0.0 => Some((*width, *height)),
        _ => None,
    }
}

/// 去掉开标签里的一个属性（连同前面的空格）。
fn strip_attribute(tag: &str, name: &str) -> String {
    let needle = format!(" {name}=\"");
    let Some(start) = tag.find(&needle) else {
        return tag.to_string();
    };
    let value = start + needle.len();
    let Some(end) = tag[value..].find('"') else {
        return tag.to_string();
    };
    format!("{}{}", &tag[..start], &tag[value + end + 1..])
}

/// 把 merman 的 SVG 按 `placement` 嵌进画布：水平居中、贴顶。原根元素保留 id，
/// 它的样式表按这个 id 限定作用域。
fn compose(svg: &str, placement: Placement, background: Option<&str>) -> Result<String> {
    let (width, height) = view_box(svg).context("Mermaid 输出缺少 viewBox")?;
    let start = svg.find("<svg").context("Mermaid 输出不是 SVG")?;
    let end = start + svg[start..].find('>').context("Mermaid 输出不是 SVG")?;
    let mut root = svg[start..end].to_string();
    for name in ["width", "height", "style", "x", "y"] {
        root = strip_attribute(&root, name);
    }
    let (drawn_width, drawn_height) = (width * placement.scale, height * placement.scale);
    let x = (placement.width - drawn_width) / 2.0;
    let nested = root.replacen(
        "<svg",
        &format!(
            "<svg x=\"{x:.3}\" y=\"0\" width=\"{drawn_width:.3}\" height=\"{drawn_height:.3}\""
        ),
        1,
    );
    let background = background
        .map(|color| {
            format!(
                "<rect width=\"{:.3}\" height=\"{:.3}\" fill=\"{color}\"/>",
                placement.width, placement.height
            )
        })
        .unwrap_or_default();
    Ok(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
         width=\"{w:.3}\" height=\"{h:.3}\" viewBox=\"0 0 {w:.3} {h:.3}\">{background}{nested}{rest}</svg>",
        w = placement.width,
        h = placement.height,
        rest = &svg[end..],
    ))
}

/// 画图用的字体库：随包字体只读一次，之后每张图共用。找不到随包字体（开发环境
/// 没放 runtime）才退到系统字体。
pub(crate) fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut database = usvg::fontdb::Database::new();
            match crate::portable_runtime::find_font_dir() {
                Some(dir) => {
                    for file in FONT_FILES {
                        let _ = database.load_font_file(dir.join(file));
                    }
                }
                None => database.load_system_fonts(),
            }
            database.set_serif_family("FZShuSong-Z01");
            database.set_sans_serif_family("FZHei-B01");
            Arc::new(database)
        })
        .clone()
}

fn krilla_fonts() -> Arc<::usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<::usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut database = ::usvg::fontdb::Database::new();
            match crate::portable_runtime::find_font_dir() {
                Some(dir) => {
                    for file in FONT_FILES {
                        let _ = database.load_font_file(dir.join(file));
                    }
                }
                None => database.load_system_fonts(),
            }
            database.set_serif_family("FZShuSong-Z01");
            database.set_sans_serif_family("FZHei-B01");
            Arc::new(database)
        })
        .clone()
}

fn to_png(svg: &str) -> Result<Vec<u8>> {
    let resolver = usvg::FontdbResolver::new(fonts);
    let resolvers = usvg::Resolvers {
        font: &resolver,
        ..Default::default()
    };
    let options = usvg::Options {
        font_family: "FZShuSong-Z01".into(),
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_str(svg, &options, &resolvers)
        .map_err(|error| anyhow!("Mermaid 图形无法光栅化：{error}"))?;
    let zoom = (PNG_DPI / 72.0) as f32;
    let size = tree.size();
    let mut pixmap = tiny_skia::Pixmap::new(
        (size.width() * zoom).ceil() as u32,
        (size.height() * zoom).ceil() as u32,
    )
    .context("Mermaid 图形尺寸无效")?;
    pixmap.fill(tiny_skia::Color::WHITE);
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(zoom, zoom),
        &mut pixmap.as_mut(),
    );
    pixmap
        .encode_png()
        .map_err(|error| anyhow!("Mermaid PNG 编码失败：{error}"))
}

fn to_pdf(svg: &str) -> Result<Vec<u8>> {
    use krilla::Document;
    use krilla::geom::Size;
    use krilla::page::PageSettings;
    use krilla_svg::{SurfaceExt, SvgSettings};

    let options = ::usvg::Options {
        fontdb: krilla_fonts(),
        font_family: "FZShuSong-Z01".into(),
        ..::usvg::Options::default()
    };
    let tree = ::usvg::Tree::from_str(svg, &options)
        .map_err(|error| anyhow!("Mermaid 图形无法转 PDF：{error}"))?;
    // 默认 72 DPI：画布的 1 个单位就是 1 pt。
    let size =
        Size::from_wh(tree.size().width(), tree.size().height()).context("Mermaid 图形尺寸无效")?;
    let mut document = Document::new();
    let mut page = document.start_page_with(PageSettings::new(size));
    let mut surface = page.surface();
    surface
        .draw_svg(&tree, size, SvgSettings::default())
        .context("Mermaid PDF 渲染失败")?;
    surface.finish();
    page.finish();
    document
        .finish()
        .map_err(|error| anyhow!("Mermaid PDF 渲染失败：{error}"))
}

/// 甘特自动日期刻度按西文小字估算间距；保留网格，只疏排会重叠的日期标签。
/// 末端刻度预留空间，不能为容纳日期再缩小字体。
fn space_gantt_ticks(svg: &str, style: Style) -> String {
    static TICKS: OnceLock<regex::Regex> = OnceLock::new();
    let ticks = TICKS.get_or_init(|| {
        regex::Regex::new(
            r#"<g class="tick" opacity="1" transform="translate\(([-0-9.]+),0\)">.*?<text[^>]*>([^<]*)</text></g>"#,
        ).unwrap()
    });
    let text_style = TextStyle {
        font_family: Some(style.font_family().into()),
        font_size: LAYOUT_FONT_PX,
        font_weight: None,
        font_style: None,
    };
    let labels: Vec<_> = ticks.captures_iter(svg).collect();
    if labels.is_empty() {
        return svg.to_string();
    }
    let bounds = |label: &regex::Captures<'_>| {
        let x: f64 = label[1].parse().unwrap_or(0.0);
        let width = measure_width(&label[2], &text_style);
        (x - width / 2.0, x + width / 2.0)
    };
    let mut last_left = 0.0;
    let gap = LAYOUT_FONT_PX * 0.6;
    let mut previous_right = f64::NEG_INFINITY;
    let mut result = String::with_capacity(svg.len());
    let mut end = 0;
    let mut run_end = 0;
    for (index, label) in labels.iter().enumerate() {
        if index == run_end {
            run_end = (index + 1..labels.len())
                .find(|next| bounds(&labels[*next]).0 < bounds(&labels[*next - 1]).0)
                .unwrap_or(labels.len());
            last_left = bounds(&labels[run_end - 1]).0;
            previous_right = f64::NEG_INFINITY;
        }
        let matched = label.get(0).unwrap();
        result.push_str(&svg[end..matched.start()]);
        let (left, right) = bounds(label);
        let keep =
            left >= previous_right + gap && (index + 1 == run_end || right + gap <= last_left);
        if keep {
            result.push_str(matched.as_str());
            previous_right = right;
        } else {
            let group = matched.as_str();
            let start = group.find("<text").unwrap();
            let stop = group.find("</text>").unwrap() + "</text>".len();
            result.push_str(&group[..start]);
            result.push_str(&group[stop..]);
        }
        end = matched.end();
    }
    result.push_str(&svg[end..]);
    result
}

/// 复用引擎生成的扇区和文字，单独缩小几何，图例横排并在超宽时换行。
fn compact_pie(svg: &str, style: Style) -> Result<String> {
    let regex = |pattern| regex::Regex::new(pattern).unwrap();
    let paths = regex(r#"<path[^>]*class="pieCircle"[^>]*/>"#);
    let slices = regex(
        r#"<text transform="translate\(([-0-9.]+),([-0-9.]+)\)" class="slice"[^>]*>(.*?)</text>"#,
    );
    let legends = regex(r#"<g class="legend"[^>]*>(<rect[^>]*/>)<text[^>]*>(.*?)</text></g>"#);
    let title = regex(r#"<text[^>]*class="pieTitleText"[^>]*>(.*?)</text>"#);
    let styles = regex(r"(?s)<style>.*?</style>");
    let text_style = TextStyle {
        font_family: Some(style.font_family().into()),
        font_size: LAYOUT_FONT_PX,
        font_weight: None,
        font_style: None,
    };
    let items: Vec<_> = legends.captures_iter(svg).collect();
    if items.is_empty() {
        return Ok(svg.to_string());
    }
    let max_width = 420.0;
    let mut rows: Vec<Vec<(String, String, f64)>> = vec![Vec::new()];
    let mut row_width = 0.0;
    for item in items {
        let width = 26.0 + measure_width(&item[2], &text_style) + 20.0;
        if row_width + width > max_width && !rows.last().unwrap().is_empty() {
            rows.push(Vec::new());
            row_width = 0.0;
        }
        rows.last_mut()
            .unwrap()
            .push((item[1].to_string(), item[2].to_string(), width));
        row_width += width;
    }
    let width = rows
        .iter()
        .map(|row| row.iter().map(|item| item.2).sum::<f64>())
        .fold(260.0, f64::max)
        + 24.0;
    let factor = 0.62;
    let radius = 185.0 * factor;
    let title_text = title.captures(svg).map(|capture| capture[1].to_string());
    let top = if title_text.is_some() { 40.0 } else { 12.0 };
    let center_y = top + radius;
    let legend_y = center_y + radius + 22.0;
    let height = legend_y + rows.len() as f64 * 30.0 + 8.0;
    let start = svg.find('>').context("饼图 SVG 缺少根元素")?;
    let mut root = svg[..start].to_string();
    for name in ["width", "height", "viewBox", "style"] {
        root = strip_attribute(&root, name);
    }
    let mut result =
        format!("{root} width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">");
    for css in styles.find_iter(svg) {
        result.push_str(css.as_str());
    }
    if let Some(title) = title_text {
        result.push_str(&format!(
            "<text class=\"pieTitleText\" x=\"{}\" y=\"24\" text-anchor=\"middle\">{title}</text>",
            width / 2.0
        ));
    }
    result.push_str(&format!(
        "<g transform=\"translate({}, {center_y})\"><g transform=\"scale({factor})\">",
        width / 2.0
    ));
    for path in paths.find_iter(svg) {
        result.push_str(path.as_str());
    }
    result.push_str("</g>");
    for label in slices.captures_iter(svg) {
        let x = label[1].parse::<f64>().context("饼图标签横坐标无效")? * factor;
        let y = label[2].parse::<f64>().context("饼图标签纵坐标无效")? * factor;
        result.push_str(&format!(
            "<text class=\"slice\" x=\"{x}\" y=\"{y}\" text-anchor=\"middle\">{}</text>",
            &label[3]
        ));
    }
    result.push_str("</g>");
    for (index, row) in rows.iter().enumerate() {
        let mut x = (width - row.iter().map(|item| item.2).sum::<f64>() + 20.0) / 2.0;
        let y = legend_y + index as f64 * 30.0;
        for (rect, label, item_width) in row {
            result.push_str(&format!("<g class=\"legend\" transform=\"translate({x},{y})\">{rect}<text x=\"26\" y=\"15\">{label}</text></g>"));
            x += item_width;
        }
    }
    result.push_str("</svg>");
    Ok(result)
}

/// 压缩时间线的纵向几何，文字反向补偿保持纸面字号；按可见边界收掉四周空白。
fn compact_timeline(svg: &str) -> Result<String> {
    let title = regex::Regex::new(
        r#"<text x="([^"]+)" font-size="4ex" font-weight="bold" y="([^"]+)">(.*?)</text>"#,
    )
    .unwrap();
    let svg = title.replace_all(svg, |capture: &regex::Captures<'_>| {
        format!(
            "<text class=\"titleText\" x=\"{}\" y=\"{}\">{}</text>",
            &capture[1], &capture[2], &capture[3]
        )
    });
    let start = svg.find('>').context("时间线 SVG 缺少根元素")?;
    let end = svg.rfind("</svg>").context("时间线 SVG 未闭合")?;
    let text = regex::Regex::new(r"<text ").unwrap();
    let content = text.replace_all(&svg[start + 1..end], "<text transform=\"scale(1,1.25)\" ");
    let compressed = format!(
        "{}><g transform=\"scale(1,0.8)\">{content}</g></svg>",
        &svg[..start]
    );
    let view =
        regex::Regex::new(r#"viewBox="([-0-9.]+) ([-0-9.]+) ([-0-9.]+) ([-0-9.]+)""#).unwrap();
    let viewport = view.captures(&compressed).context("时间线缺少 viewBox")?;
    let viewport_width = viewport[3].parse::<f64>()?;
    let viewport_height = viewport[4].parse::<f64>()?;
    // 百分比根尺寸会引入默认视口的等比居中留白，测量前明确指定 viewBox 尺寸。
    let root_end = compressed.find('>').unwrap();
    let mut root = compressed[..root_end].to_string();
    for name in ["width", "height", "style"] {
        root = strip_attribute(&root, name);
    }
    let compressed = format!(
        "{root} width=\"{viewport_width}\" height=\"{viewport_height}\"{}",
        &compressed[root_end..]
    );
    let resolver = usvg::FontdbResolver::new(fonts);
    let resolvers = usvg::Resolvers {
        font: &resolver,
        ..Default::default()
    };
    let options = usvg::Options::default();
    let tree =
        usvg::Tree::from_str(&compressed, &options, &resolvers).context("时间线边界测量失败")?;
    // 零面积辅助线会污染几何边界，用透明画布的实际绘制外缘定尺寸。
    // 仅测量边界，PDF 中的图形和文字仍保留矢量。
    let zoom = (1200.0 / tree.size().width())
        .min(1200.0 / tree.size().height())
        .min(2.0);
    let mut pixels = tiny_skia::Pixmap::new(
        (tree.size().width() * zoom).ceil() as u32,
        (tree.size().height() * zoom).ceil() as u32,
    )
    .context("时间线测量画布无效")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(zoom, zoom),
        &mut pixels.as_mut(),
    );
    let (mut left_px, mut top_px, mut right_px, mut bottom_px) =
        (pixels.width(), pixels.height(), 0, 0);
    for (index, pixel) in pixels.pixels().iter().enumerate() {
        if pixel.alpha() > 0 {
            let x = index as u32 % pixels.width();
            let y = index as u32 / pixels.width();
            left_px = left_px.min(x);
            top_px = top_px.min(y);
            right_px = right_px.max(x);
            bottom_px = bottom_px.max(y);
        }
    }
    let bounds = usvg::Rect::from_ltrb(
        left_px as f32 / zoom,
        top_px as f32 / zoom,
        (right_px + 1) as f32 / zoom,
        (bottom_px + 1) as f32 / zoom,
    )
    .context("时间线没有可见内容")?;
    let view =
        regex::Regex::new(r#"viewBox="([-0-9.]+) ([-0-9.]+) ([-0-9.]+) ([-0-9.]+)""#).unwrap();
    let original = view.captures(&compressed).context("时间线缺少 viewBox")?;
    let x = original[1].parse::<f64>()?;
    let y = original[2].parse::<f64>()?;
    let w = original[3].parse::<f64>()?;
    let h = original[4].parse::<f64>()?;
    let sx = w / f64::from(tree.size().width());
    let sy = h / f64::from(tree.size().height());
    let left = x + f64::from(bounds.left()) * sx - 12.0;
    let top = y + f64::from(bounds.top()) * sy - 12.0;
    let width = f64::from(bounds.width()) * sx + 24.0;
    let height = f64::from(bounds.height()) * sy + 24.0;
    let centered_title =
        regex::Regex::new(r#"<text transform="scale\(1,1.25\)" class="titleText" x="[^"]+""#)
            .unwrap();
    let compressed = centered_title.replace(
        &compressed,
        format!(
            "<text transform=\"scale(1,1.25)\" class=\"titleText\" text-anchor=\"middle\" x=\"{}\"",
            left + width / 2.0
        ),
    );
    Ok(view
        .replace(
            &compressed,
            format!("viewBox=\"{left} {top} {width} {height}\""),
        )
        .into_owned())
}

/// 只翻译引擎生成的分组角标；消息、角色与用户写的条件说明保持原文。
fn chinese_sequence_labels(svg: &str) -> String {
    static LABELS: OnceLock<regex::Regex> = OnceLock::new();
    let labels = LABELS.get_or_init(|| {
        regex::Regex::new(r#"(<text\b[^>]*class="labelText"[^>]*>)(loop|alt)(</text>)"#)
            .expect("序列图角标匹配式有效")
    });
    labels
        .replace_all(svg, |capture: &regex::Captures<'_>| {
            let label = match &capture[2] {
                "loop" => "循环",
                "alt" => "条件",
                _ => unreachable!(),
            };
            format!("{}{label}{}", &capture[1], &capture[3])
        })
        .into_owned()
}

/// 排版修整由预览和两种导出格式共用，不改变稿件中的图表源码。
fn layout_svg(source: &str, style: Style, theme: DiagramTheme) -> Result<String> {
    check(source)?;
    let svg = renderer(style, theme)
        .render_svg(source)
        .map_err(|error| anyhow!("Mermaid 解析或排版失败：{error}"))?
        .svg()
        .to_string();
    match header(source) {
        "sequenceDiagram" => Ok(chinese_sequence_labels(&svg)),
        "gantt" => Ok(space_gantt_ticks(&svg, style)),
        "pie" => compact_pie(&svg, style),
        "timeline" => compact_timeline(&svg),
        _ => Ok(svg),
    }
}

fn render(
    source: &str,
    style: Style,
    theme: DiagramTheme,
    format: Format,
) -> Result<(Vec<u8>, Option<String>)> {
    let svg = layout_svg(source, style, theme)?;
    let (width, height) = view_box(&svg).context("Mermaid 输出缺少 viewBox")?;
    let placement = placement(style, width, height)?;
    let bytes = match format {
        Format::Png => to_png(&compose(&svg, placement, Some("#FFFFFF"))?),
        Format::Pdf => to_pdf(&compose(&svg, placement, None)?),
    }?;
    Ok((bytes, size_warning(style, placement)))
}

/// 维基预览用内存图片，后台渲染与数据槽位的资源库无关。
#[cfg(feature = "ai-workbench")]
pub(crate) fn wiki_preview(source: &str, theme: DiagramTheme) -> Result<(Vec<u8>, Option<String>)> {
    render(source, Style::Official, theme, Format::Png)
}

/// 画不出来的图记下错误：预览每帧都会来问，改好源码之前不必每帧重排一遍。
fn failures() -> &'static Mutex<HashMap<String, String>> {
    static FAILURES: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    FAILURES.get_or_init(Mutex::default)
}

/// 一张图的缓存逻辑引用：`mermaid-cache/<sha256>`。
///
/// 配色、文种、格式（PNG/PDF）与源码都并入哈希，文件名是纯 sha256 十六进制、
/// 不带扩展名——格式由资源库按魔数记录，正文里的引用也不再暴露「这是哪种图」。
fn cache_relative(source: &str, style: Style, theme: DiagramTheme, format: Format) -> String {
    let mut hash = Sha256::new();
    for part in [
        STYLE_VERSION,
        &format!("{style:?}"),
        &format!("{theme:?}"),
        format.extension(),
        source,
    ] {
        hash.update(part);
        hash.update([0]);
    }
    let digest = hash.finalize();
    let name = digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    format!("{MERMAID_CACHE_DIR}/{name}")
}

/// `base` 是不是当前配置目录：只有它属于资源库与槽位命名空间。
fn is_config_base(base: &Path) -> bool {
    crate::storage::config_dir().is_ok_and(|dir| dir == base)
}

/// 外部基准目录（样张 / 测试）的缓存写入：资源库只服务当前配置目录，
/// 这里按普通文件写，读侧 `exists_from_base` / `read_limited_from_base`
/// 会同样回退到文件，引用仍是 `mermaid-cache/...`。
fn store_cache_file(base: &Path, logical: &str, bytes: &[u8]) -> Result<()> {
    let path = crate::images::resolve_from_base(base, logical)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("无法创建图表缓存目录 {}", parent.display()))?;
    }
    crate::images::write_disposable_managed_file(&path, bytes)
        .with_context(|| format!("无法写入 Mermaid 图：{}", path.display()))
}

/// 写一份图表缓存：配置目录基准进资源库（与正文/插图同一套加密、去重），
/// 外部基准目录回退成普通文件。`text` 为真时按文本资源写（图表警告）。
/// 缓存是可重建的，降级文件写法允许覆盖当前密钥解不开的旧密文（换密钥后
/// 重渲染的成品必须落得了盘）；用户图片不走这条可丢弃通道。
fn store_cache(
    base: &Path,
    logical: &str,
    original_name: &str,
    text: bool,
    bytes: &[u8],
) -> Result<()> {
    if is_config_base(base) {
        let result = if text {
            crate::images::store_text_at(logical, original_name, bytes)
        } else {
            crate::images::store_disposable_at(logical, original_name, bytes)
        };
        result.with_context(|| format!("无法写入 Mermaid 图表缓存：{logical}"))
    } else {
        store_cache_file(base, logical, bytes)
    }
}

/// 缓存命中判定：存在之外还要求「当前读得出来」。
///
/// - **库别名**：格式与内容都由整库密钥保证——错密钥时整库都读不了，单条
///   引用不会走到这，存在即命中（每帧只花一次索引查询）。
/// - **回退文件（资源库不可用的降级模式）**：明文直接命中；密文必须是当前
///   密钥解得开的才算——降级文件模式下换过密钥的旧缓存要能判未命中，
///   重渲染后用当前密钥覆盖（可丢弃缓存的写入本来就允许替换解不开的密文）。
/// - **没有密钥句柄（锁定中）**：不重渲染——写出来只能是明文，反而毁掉
///   密文缓存；保持命中，上层按读失败显示占位卡片即可。
fn cache_hit(base: &Path, relative: &str) -> bool {
    if !crate::images::exists_from_base(base, relative) {
        return false;
    }
    if is_config_base(base) && crate::resources::has(relative).unwrap_or(false) {
        return true;
    }
    if crate::vault::key_handle().is_none() {
        return true;
    }
    crate::images::read_from_base(base, relative).is_ok()
}

fn cache_at(
    base: &Path,
    source: &str,
    style: Style,
    theme: DiagramTheme,
    format: Format,
) -> Result<String> {
    let theme = resolve(theme, style);
    let relative = cache_relative(source, style, theme, format);
    if cache_hit(base, &relative) {
        return Ok(relative);
    }
    let lock = || {
        failures()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    };
    if let Some(error) = lock().get(&relative) {
        bail!("{error}");
    }
    let (bytes, warning) = match render(source, style, theme, format) {
        Ok(bytes) => bytes,
        Err(error) => {
            let mut failures = lock();
            // 编辑中途的半截源码会攒下不少条，够多就整个清掉重记。
            if failures.len() >= 256 {
                failures.clear();
            }
            failures.insert(relative, format!("{error:#}"));
            return Err(error);
        }
    };
    // 警告先写、图后写：命中判定看的是图，图写到一半失败时不会留下「有图无警告」
    // 的假命中（资源库写入本身是原子的）。
    store_cache(
        base,
        &warning_reference(&relative),
        "图表警告",
        true,
        warning.unwrap_or_default().as_bytes(),
    )?;
    store_cache(base, &relative, "图表", false, &bytes)?;
    // 只对配置目录（资源库）生效；外部基准目录是普通文件，由调用方自己管理。
    if is_config_base(base) {
        let prefix = format!("{MERMAID_CACHE_DIR}/");
        let _ = crate::resources::prune_aliases(&prefix, MAX_CACHE_ENTRIES);
    }
    Ok(relative)
}

/// 预览窗格的 Mermaid 生成状态：Ready/Failed 直接驻留内存（含警告文本，不再每帧查资源库）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MermaidPreview {
    Ready {
        src: String,
        warning: Option<String>,
    },
    Rendering,
    Failed(String),
}

struct PreviewMermaidEntry {
    state: Option<MermaidPreview>,
    first_requested: std::time::Instant,
    spawned: bool,
}

#[derive(Default)]
struct PreviewMermaidCache {
    entries: HashMap<String, PreviewMermaidEntry>,
    in_flight: usize,
}

fn preview_mermaid_cache() -> &'static Mutex<PreviewMermaidCache> {
    static CACHE: std::sync::OnceLock<Mutex<PreviewMermaidCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(PreviewMermaidCache::default()))
}

const MERMAID_PREVIEW_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);
const MERMAID_PREVIEW_MAX_IN_FLIGHT: usize = 2;
const MERMAID_PREVIEW_MAX_ENTRIES: usize = 256;

/// 仅供界面预览使用的异步图表入口：
///
/// - 内存已命中立即返回（零 SQL、零图片读取）；
/// - 未命中先等防抖（250ms）确认源码停下改动，再放到后台线程渲染（最多 2 个并发）；
///   编辑过程中的半截源码只生成 Pending 占位，不会在主线程跑布局或写资源库。
///
/// 导出路径仍走同步 [`materialize`]（内部调 `cache_at`），不受影响。
pub(crate) fn preview_png(ctx: &egui::Context, source: &str, style: Style) -> MermaidPreview {
    let Ok(base) = crate::storage::config_dir() else {
        return MermaidPreview::Failed("无法确定配置目录".into());
    };
    let resolved_theme = resolve(current_theme(), style);
    let relative = cache_relative(source, style, resolved_theme, Format::Png);
    let now = std::time::Instant::now();
    let spawn_work = {
        let mut cache = preview_mermaid_cache()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if !cache.entries.contains_key(&relative)
            && cache.entries.len() >= MERMAID_PREVIEW_MAX_ENTRIES
        {
            // 先清已完成的 Ready/Failed；仍超限则只保留正在后台执行的任务。
            cache.entries.retain(|_, entry| entry.state.is_none());
            if cache.entries.len() >= MERMAID_PREVIEW_MAX_ENTRIES {
                cache.entries.retain(|_, entry| entry.spawned);
            }
        }
        let in_flight = cache.in_flight;
        let entry = cache
            .entries
            .entry(relative.clone())
            .or_insert_with(|| PreviewMermaidEntry {
                state: None,
                first_requested: now,
                spawned: false,
            });
        if let Some(state) = &entry.state {
            return state.clone();
        }
        if !entry.spawned
            && now.duration_since(entry.first_requested) >= MERMAID_PREVIEW_DEBOUNCE
            && in_flight < MERMAID_PREVIEW_MAX_IN_FLIGHT
        {
            entry.spawned = true;
            cache.in_flight += 1;
            Some((relative.clone(), source.to_owned()))
        } else {
            None
        }
    };

    if let Some((relative_for_worker, source_for_worker)) = spawn_work {
        let ctx = ctx.clone();
        #[cfg(test)]
        let test_config_dir = crate::storage::config_dir().ok();
        let key_handle = crate::vault::key_handle();
        std::thread::spawn(move || {
            #[cfg(test)]
            if let Some(dir) = test_config_dir {
                crate::storage::set_test_config_dir_in_current_thread(dir);
            }
            let _guard = crate::vault::enter_worker_handle(key_handle);
            let outcome = match cache_at(
                &base,
                &source_for_worker,
                style,
                resolved_theme,
                Format::Png,
            ) {
                Ok(src) => {
                    let warning = warning_at(&base, &src);
                    MermaidPreview::Ready { src, warning }
                }
                Err(error) => MermaidPreview::Failed(format!("{error:#}")),
            };
            {
                let mut cache = preview_mermaid_cache()
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                if let Some(entry) = cache.entries.get_mut(&relative_for_worker) {
                    entry.state = Some(outcome);
                } else {
                    cache.entries.insert(
                        relative_for_worker,
                        PreviewMermaidEntry {
                            state: Some(outcome),
                            first_requested: std::time::Instant::now(),
                            spawned: true,
                        },
                    );
                }
                cache.in_flight = cache.in_flight.saturating_sub(1);
            }
            ctx.request_repaint();
        });
    }
    MermaidPreview::Rendering
}

/// 将围栏临时换为图片引用，让已有公文与 mdx 导出器继续排版；不修改用户正文。
pub(crate) fn materialize(markdown: &str, style: Style, format: Format) -> Result<String> {
    if !markdown.lines().any(is_open) {
        return Ok(markdown.to_string());
    }
    materialize_at(
        &crate::storage::config_dir()?,
        markdown,
        style,
        current_theme(),
        format,
    )
}

/// 同 `materialize`，但缓存写到指定 base：样张 / 测试里与插图解析同目录，
/// 物化图不会因 base 不同被当成缺图略过。
pub(crate) fn materialize_with_base(
    base: &Path,
    markdown: &str,
    style: Style,
    format: Format,
) -> Result<String> {
    if !markdown.lines().any(is_open) {
        return Ok(markdown.to_string());
    }
    materialize_at(base, markdown, style, current_theme(), format)
}

fn materialize_at(
    base: &Path,
    markdown: &str,
    style: Style,
    theme: DiagramTheme,
    format: Format,
) -> Result<String> {
    materialize_using(markdown, style, |source| {
        let path = cache_at(base, source, style, theme, format)?;
        let warning = warning_at(base, &path);
        Ok((path, warning))
    })
}

/// 研究报告的转换输入只保留在内存，图表不经过用户缓存目录。
pub(crate) fn materialize_memory(
    markdown: &str,
    style: Style,
    format: Format,
) -> Result<(String, HashMap<String, Vec<u8>>)> {
    let mut files = HashMap::new();
    let mut total = 0usize;
    let mut warnings: HashMap<String, Option<String>> = HashMap::new();
    let theme = resolve(current_theme(), style);
    let rendered = materialize_using(markdown, style, |source| {
        let path = cache_relative(source, style, theme, format);
        if let Some(warning) = warnings.get(&path) {
            return Ok((path, warning.clone()));
        }
        let (bytes, warning) = render(source, style, theme, format)?;
        total = total.checked_add(bytes.len()).context("图表资源总量溢出")?;
        anyhow::ensure!(
            total <= crate::file_limits::MAX_RESEARCH_RESOURCE_BYTES,
            "研究报告图表资源总量超过 512 MiB"
        );
        files.insert(path.clone(), bytes);
        warnings.insert(path.clone(), warning.clone());
        Ok((path, warning))
    })?;
    Ok((rendered, files))
}

fn materialize_using(
    markdown: &str,
    style: Style,
    mut diagram: impl FnMut(&str) -> Result<(String, Option<String>)>,
) -> Result<String> {
    if !markdown.lines().any(is_open) {
        return Ok(markdown.to_string());
    }
    let lines: Vec<&str> = markdown.lines().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < lines.len() {
        if !is_open(lines[index]) {
            out.push_str(lines[index]);
            out.push('\n');
            index += 1;
            continue;
        }
        let start = index;
        index += 1;
        let mut source = Vec::new();
        while index < lines.len() && !is_close(lines[index]) {
            source.push(lines[index]);
            index += 1;
        }
        if index == lines.len() {
            bail!("第 {} 行的 Mermaid 围栏没有结束标记", start + 1);
        }
        index += 1;
        let source = source.join("\n");
        let label = lines.get(index).and_then(|line| caption(line));
        let (title, anchor) = label.unwrap_or(("", None));
        if label.is_some() {
            index += 1;
        }
        let (path, warning) = diagram(&source)
            .with_context(|| format!("第 {} 行的 Mermaid 图渲染失败", start + 1))?;
        if let Some(warning) = warning {
            out.push_str(&format!("\n图表警告：{warning}\n\n"));
        }
        match style {
            Style::Research => {
                out.push_str(&format!("![{title}]({path})"));
                if let Some(anchor) = anchor {
                    out.push_str(&format!("{{#{anchor}}}"));
                }
                out.push('\n');
            }
            Style::Official => {
                // 图题写进 alt：公文与研究报告一样「alt 即图题」，导出时由
                // 公文题注通道统一编号、排在图下方，与预览的 Diagram 图题一致。
                out.push_str(&format!("![{title}]({path})\n"));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_instances_are_shared_per_style_and_theme() {
        let a = renderer(Style::Official, DiagramTheme::Auto);
        let b = renderer(Style::Official, DiagramTheme::Auto);
        let c = renderer(Style::Official, DiagramTheme::Ink);
        assert!(Arc::ptr_eq(&a, &b));
        assert!(!Arc::ptr_eq(&a, &c));
    }

    #[test]
    fn mermaid_open_matches_optional_space_and_ascii_case() {
        assert!(is_open("```mermaid"));
        assert!(is_open("  ```mermaid  "));
        assert!(is_open("``` mermaid"));
        assert!(is_open("```\tmermaid\t"));
        assert!(is_open("```MERMAID"));
        assert!(is_open("```Mermaid"));
        assert!(!is_open("```mermaid extra"));
        assert!(!is_open("~~~~mermaid"));
        assert!(!is_open("~~~mermaid"));
        assert!(!is_open("````mermaid"));
        assert!(!is_open("普通正文"));
    }

    /// 用实际 Markdown 测试稿批量验证图例，输出逐图结果和样图供人工复核。
    #[test]
    #[ignore = "需要设置 GONGWEN_MERMAID_TEST_FILE 与 GONGWEN_MERMAID_PREVIEW"]
    fn comprehensive_markdown_fixture_renders_in_all_styles() {
        let file = std::env::var_os("GONGWEN_MERMAID_TEST_FILE").expect("缺少测试稿路径");
        let output = std::path::PathBuf::from(
            std::env::var_os("GONGWEN_MERMAID_PREVIEW").expect("缺少样图目录"),
        );
        fs::create_dir_all(&output).unwrap();
        let markdown = fs::read_to_string(file).unwrap();
        let blocks = crate::export::parse_markdown(&markdown);
        let diagrams: Vec<_> = blocks
            .iter()
            .filter_map(|block| {
                if let crate::export::MarkdownBlock::Diagram { source, caption } = block {
                    Some((source, caption))
                } else {
                    None
                }
            })
            .collect();
        assert!(!diagrams.is_empty(), "测试稿没有 Mermaid 图例");
        let cache = tempfile::tempdir().unwrap();
        let mut records = Vec::new();
        let mut failures = Vec::new();
        for (index, (source, caption)) in diagrams.iter().enumerate() {
            for style in [Style::Official, Style::Research] {
                for theme in DiagramTheme::ALL {
                    for format in [Format::Png, Format::Pdf] {
                        let result = cache_at(cache.path(), source, style, theme, format);
                        let error = result.as_ref().err().map(|error| format!("{error:#}"));
                        if let Ok(relative) = result {
                            let name = format!(
                                "case{:02}-{style:?}-{theme:?}.{}",
                                index + 1,
                                format.extension()
                            );
                            fs::copy(cache.path().join(relative), output.join(name)).unwrap();
                        }
                        if let Some(error) = &error {
                            failures.push(format!(
                                "案例{:02} {caption} {style:?} {theme:?} {format:?}: {error}",
                                index + 1
                            ));
                        }
                        records.push(serde_json::json!({"case": index + 1, "caption": caption, "style": format!("{style:?}"), "theme": format!("{theme:?}"), "format": format.extension(), "error": error}));
                    }
                }
            }
        }
        fs::write(
            output.join("validation.json"),
            serde_json::to_string_pretty(&records).unwrap(),
        )
        .unwrap();
        println!(
            "{} 个图例，共 {} 项渲染验证，失败 {} 项",
            diagrams.len(),
            records.len(),
            failures.len()
        );
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    const SAMPLE: &str = "flowchart TD\n A[收文登记] --> B{是否会签}\n B -- 是 --> C[相关单位会签]\n B -- 否 --> D[审核签发]\n C --> D\n D --> E[归档保存]";

    /// 本期接入的全部图种：一份能代表该图种最小语法的中文样例。
    const KIND_SAMPLES: &[(&str, &str)] = &[
        ("flowchart", SAMPLE),
        (
            "sequence",
            "sequenceDiagram\n  经办人->>处长: 提交请示\n  处长-->>经办人: 退回修改\n  Note over 处长: 研究\n  loop 修改\n    经办人->>处长: 再次报送\n  end",
        ),
        (
            "gantt",
            "gantt\n  title 项目进度\n  dateFormat YYYY-MM-DD\n  section 调研\n  收集资料 :done, a1, 2026-10-01, 10d\n  撰写报告 :active, a2, after a1, 7d\n  section 审定\n  内部评审 :crit, a3, after a2, 5d",
        ),
        (
            "pie",
            "pie title 经费构成\n  \"人员经费\" : 45\n  \"公用经费\" : 30\n  \"项目支出\" : 25",
        ),
        (
            "timeline",
            "timeline\n  title 工作规划\n  section 2026年 第四季度\n    完成调研 : 形成调研报告\n  section 2027年 上半年\n    出台办法 : 印发实施",
        ),
    ];

    /// 字号要按最终 SVG 的变换核对，而非只检查主题配置里的数值。
    ///
    /// CI 上的最小 Debian 容器里 usvg 把 merman 的中文文本节点丢光，只剩路径占位；
    /// Windows 与 macOS 下正常出文字节点，能校验字号。这种环境下没文字可校，跳过
    /// 字号断言并在 stderr 留一条说明。
    #[test]
    fn rendered_text_keeps_the_document_font_floor() {
        fn check_text(group: &usvg::Group, minimum: f64) -> usize {
            let mut count = 0;
            for node in group.children() {
                match node {
                    usvg::Node::Group(group) => count += check_text(group, minimum),
                    usvg::Node::Text(text) => {
                        let scale = f64::from(text.abs_transform().sy);
                        for chunk in text.chunks() {
                            for span in chunk.spans() {
                                let actual = f64::from(span.font_size().get()) * scale;
                                assert!(actual >= minimum - 0.01, "文字只有 {actual} pt");
                                count += 1;
                            }
                        }
                    }
                    _ => {}
                }
            }
            count
        }
        // 至少要在任一 (style, kind) 组合下拿到文字节点，否则视作环境无法校验字体，
        // 跳过本测试；Windows / macOS 与装了完整字体的 CI 都应至少有若干组合拿到。
        let any_text = [Style::Official, Style::Research]
            .into_iter()
            .flat_map(|style| {
                KIND_SAMPLES
                    .iter()
                    .map(move |(kind, source)| (style, kind, source))
            })
            .any(|(style, _kind, source)| {
                let svg = layout_svg(source, style, DiagramTheme::Auto).unwrap();
                let (width, height) = view_box(&svg).unwrap();
                let canvas = compose(&svg, placement(style, width, height).unwrap(), None).unwrap();
                let resolver = usvg::FontdbResolver::new(fonts);
                let resolvers = usvg::Resolvers {
                    font: &resolver,
                    ..Default::default()
                };
                let tree =
                    usvg::Tree::from_str(&canvas, &usvg::Options::default(), &resolvers).unwrap();
                check_text(tree.root(), style.font_pt()) > 0
            });
        if !any_text {
            eprintln!("跳过字号下限校验：当前环境 usvg 拿不到文字节点（CI 最小 Debian 容器已知）");
            return;
        }
        for style in [Style::Official, Style::Research] {
            for (kind, source) in KIND_SAMPLES {
                let svg = layout_svg(source, style, DiagramTheme::Auto).unwrap();
                let (width, height) = view_box(&svg).unwrap();
                let canvas = compose(&svg, placement(style, width, height).unwrap(), None).unwrap();
                let resolver = usvg::FontdbResolver::new(fonts);
                let resolvers = usvg::Resolvers {
                    font: &resolver,
                    ..Default::default()
                };
                let tree =
                    usvg::Tree::from_str(&canvas, &usvg::Options::default(), &resolvers).unwrap();
                let count = check_text(tree.root(), style.font_pt());
                assert!(count > 0, "{kind} 没有文字");
            }
        }
    }

    #[test]
    fn gantt_date_labels_do_not_overlap_or_clip() {
        fn dates(group: &usvg::Group, boxes: &mut Vec<usvg::Rect>) {
            for node in group.children() {
                match node {
                    usvg::Node::Group(group) => dates(group, boxes),
                    usvg::Node::Text(text)
                        if text.chunks().iter().any(|chunk| {
                            let label = chunk.text();
                            label.chars().count() == 5 && label.starts_with("10")
                        }) =>
                    {
                        boxes.push(text.abs_bounding_box())
                    }
                    _ => {}
                }
            }
        }
        let mut parsed: Vec<(Style, Vec<usvg::Rect>, f32)> = Vec::new();
        for style in [Style::Official, Style::Research] {
            let source = KIND_SAMPLES
                .iter()
                .find(|(kind, _)| *kind == "gantt")
                .unwrap()
                .1;
            let svg = layout_svg(source, style, DiagramTheme::Auto).unwrap();
            let (width, height) = view_box(&svg).unwrap();
            let canvas = compose(&svg, placement(style, width, height).unwrap(), None).unwrap();
            let resolver = usvg::FontdbResolver::new(fonts);
            let resolvers = usvg::Resolvers {
                font: &resolver,
                ..Default::default()
            };
            let tree =
                usvg::Tree::from_str(&canvas, &usvg::Options::default(), &resolvers).unwrap();
            let mut boxes = Vec::new();
            dates(tree.root(), &mut boxes);
            parsed.push((style, boxes, tree.size().width()));
        }
        // CI 上的最小 Debian 容器里 usvg 把甘特中文日期刻度丢光，没法校重叠；正常
        // 环境（Windows / macOS）至少 Official 或 Research 之一会有日期标签。
        if parsed.iter().all(|(_, boxes, _)| boxes.is_empty()) {
            eprintln!(
                "跳过甘特日期刻度重叠校验：当前环境 usvg 拿不到文字节点（CI 最小 Debian 容器已知）"
            );
            return;
        }
        for (style, mut boxes, width) in parsed {
            assert!(boxes.len() >= 2, "{style:?} 甘特日期标签不足两条");
            boxes.sort_by(|a, b| a.left().total_cmp(&b.left()));
            for pair in boxes.windows(2) {
                assert!(pair[0].right() < pair[1].left(), "日期刻度重叠");
            }
            for rect in boxes {
                assert!(rect.left() >= 0.0 && rect.right() <= width, "日期被裁切");
            }
        }
    }

    #[test]
    fn timeline_has_a_title_and_small_outer_margins() {
        let source = KIND_SAMPLES
            .iter()
            .find(|(kind, _)| *kind == "timeline")
            .unwrap()
            .1;
        let svg = layout_svg(source, Style::Research, DiagramTheme::Auto).unwrap();
        assert!(svg.contains("class=\"titleText\""));
        assert!(svg.contains("工作规划"));
        let (width, height) = view_box(&svg).unwrap();
        let canvas = compose(
            &svg,
            placement(Style::Research, width, height).unwrap(),
            None,
        )
        .unwrap();
        let bytes = to_png(&canvas).unwrap();
        let image = image::load_from_memory(&bytes).unwrap().to_rgb8();
        let ink: Vec<_> = (0..image.height())
            .filter(|y| {
                (0..image.width()).any(|x| {
                    image
                        .get_pixel(x, *y)
                        .0
                        .iter()
                        .any(|channel| *channel < 240)
                })
            })
            .collect();
        assert!(*ink.first().unwrap() <= 40, "时间线上方留白过大");
        assert!(
            image.height() - ink.last().unwrap() <= 40,
            "时间线下方留白过大"
        );
    }

    #[test]
    fn pie_legends_share_one_row_and_chart_is_smaller() {
        let source = KIND_SAMPLES
            .iter()
            .find(|(kind, _)| *kind == "pie")
            .unwrap()
            .1;
        let original = renderer(Style::Research, DiagramTheme::Auto)
            .render_svg(source)
            .unwrap()
            .svg()
            .to_string();
        let compact = layout_svg(source, Style::Research, DiagramTheme::Auto).unwrap();
        assert!(view_box(&compact).unwrap().1 < view_box(&original).unwrap().1 * 0.8);
        let regex =
            regex::Regex::new(r#"class="legend" transform="translate\([^,]+,([^)]*)\)""#).unwrap();
        let rows: Vec<_> = regex
            .captures_iter(&compact)
            .map(|capture| capture[1].to_string())
            .collect();
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|row| row == &rows[0]));
    }

    #[test]
    fn sequence_loop_and_alt_labels_are_chinese_in_all_styles() {
        let source = "sequenceDiagram\n participant A as 经办人\n participant B as 审核人\n loop 复核\n alt 材料齐全\n A->>B: loop\n else 补充材料\n B-->>A: alt\n end\n end";
        let labels = regex::Regex::new(r#"class="labelText"[^>]*>([^<]+)</text>"#).unwrap();
        for style in [Style::Official, Style::Research] {
            for theme in DiagramTheme::ALL {
                let svg = layout_svg(source, style, theme).unwrap();
                let actual: Vec<_> = labels
                    .captures_iter(&svg)
                    .map(|capture| capture[1].to_owned())
                    .collect();
                assert!(actual.contains(&"循环".to_owned()));
                assert!(actual.contains(&"条件".to_owned()));
                assert!(!actual.iter().any(|label| label == "loop" || label == "alt"));
                assert!(svg.contains("复核"));
                assert!(svg.contains("材料齐全"));
                assert!(svg.contains("补充材料"));
                assert!(svg.contains(">loop</"));
                assert!(svg.contains(">alt</"));
                for format in [Format::Png, Format::Pdf] {
                    assert!(!render(source, style, theme, format).unwrap().0.is_empty());
                }
            }
        }
    }

    #[test]
    fn oversized_diagram_still_renders_with_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let source = "flowchart LR\n A[收文登记办理归档收文登记办理归档] --> B[收文登记办理归档收文登记办理归档] --> C[收文登记办理归档收文登记办理归档]";
        for format in [Format::Png, Format::Pdf] {
            let markdown = format!("前文。\n\n```mermaid\n{source}\n```\n图：超宽测试\n");
            let output = materialize_at(
                dir.path(),
                &markdown,
                Style::Official,
                DiagramTheme::Auto,
                format,
            )
            .unwrap();
            assert!(output.contains("图表警告："));
            assert!(output.contains("低于本稿要求"));
            assert!(output.contains("超宽测试"));
            let path = cache_at(
                dir.path(),
                source,
                Style::Official,
                DiagramTheme::Auto,
                format,
            )
            .unwrap();
            assert!(crate::images::exists_from_base(dir.path(), &path));
            assert!(warning_at(dir.path(), &path).is_some());
        }
    }

    #[test]
    fn native_flowchart_renders_both_formats() {
        let source = "flowchart LR\n A[收文登记] --> B{是否会签}\n B -- 是 --> C[会签]";
        let dir = tempfile::tempdir().unwrap();
        let png = cache_at(
            dir.path(),
            source,
            Style::Official,
            DiagramTheme::Auto,
            Format::Png,
        )
        .unwrap();
        let pdf = cache_at(
            dir.path(),
            source,
            Style::Official,
            DiagramTheme::Auto,
            Format::Pdf,
        )
        .unwrap();
        assert_eq!(
            &crate::images::read_from_base(dir.path(), &png).unwrap()[..8],
            b"\x89PNG\r\n\x1a\n"
        );
        assert!(
            crate::images::read_from_base(dir.path(), &pdf)
                .unwrap()
                .starts_with(b"%PDF")
        );
    }

    /// 每种图都能渲出 PNG 与 PDF。
    #[test]
    fn every_kind_renders_both_formats() {
        let dir = tempfile::tempdir().unwrap();
        for (kind, sample) in KIND_SAMPLES {
            for format in [Format::Png, Format::Pdf] {
                let path = cache_at(
                    dir.path(),
                    sample,
                    Style::Official,
                    DiagramTheme::Auto,
                    format,
                )
                .unwrap_or_else(|error| panic!("{kind} {format:?} 渲染失败：{error:#}"));
                let bytes = crate::images::read_from_base(dir.path(), &path).unwrap();
                match format {
                    Format::Png => assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n"),
                    Format::Pdf => assert!(bytes.starts_with(b"%PDF")),
                }
            }
        }
    }

    /// 全部图种走同一套主题：饼图扇区取分类色，甘特的关键任务不落 Mermaid 默认的红，
    /// 「今天」竖线不画，序列、时间线与流程图同一支线色。
    #[test]
    fn every_kind_follows_the_palette() {
        let palette = palette(DiagramTheme::Navy, Style::Research);
        let svg = |kind: &str| {
            let sample = KIND_SAMPLES
                .iter()
                .find(|(name, _)| *name == kind)
                .unwrap()
                .1;
            renderer(Style::Research, DiagramTheme::Navy)
                .render_svg(sample)
                .unwrap()
                .svg()
                .to_string()
        };
        assert!(svg("pie").contains(palette.category[0]));
        let gantt = svg("gantt");
        assert!(!gantt.contains("fill:red"));
        assert!(gantt.contains(".today {display:none;}"));
        for kind in ["sequence", "timeline"] {
            assert!(svg(kind).contains(palette.line), "{kind}");
        }
    }

    /// 桑基图与雷达图版式不成熟，明确拒绝并提示后续开放。
    #[test]
    fn sankey_and_radar_are_not_supported_yet() {
        assert!(check("sankey-beta\n 甲,乙,1").is_err());
        assert!(check("radar-beta\n axis 甲, 乙\n curve 丙 {1, 2}").is_err());
    }

    /// 设了 `GONGWEN_MERMAID_PREVIEW` 就把每种图、每套配色、两种文种的样图写进那个
    /// 目录，调配色时对着看。
    #[test]
    fn every_theme_renders_sample() {
        let dir = tempfile::tempdir().unwrap();
        let preview = std::env::var_os("GONGWEN_MERMAID_PREVIEW").map(std::path::PathBuf::from);
        for theme in DiagramTheme::ALL {
            for style in [Style::Official, Style::Research] {
                for (kind, sample) in KIND_SAMPLES {
                    let image = cache_at(dir.path(), sample, style, theme, Format::Png).unwrap();
                    if let Some(preview) = &preview {
                        fs::create_dir_all(preview).unwrap();
                        if *kind == "timeline"
                            && style == Style::Research
                            && theme == DiagramTheme::Auto
                        {
                            fs::write(
                                preview.join("timeline-layout.svg"),
                                layout_svg(sample, style, theme).unwrap(),
                            )
                            .unwrap();
                        }
                        fs::copy(
                            dir.path().join(&image),
                            preview.join(format!("{kind}-{style:?}-{theme:?}.png")),
                        )
                        .unwrap();
                    }
                }
            }
        }
    }

    #[test]
    fn theme_and_style_change_the_cache_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = "flowchart LR\n A --> B";
        let ink = cache_at(
            dir.path(),
            source,
            Style::Research,
            DiagramTheme::Ink,
            Format::Png,
        );
        let navy = cache_at(
            dir.path(),
            source,
            Style::Research,
            DiagramTheme::Navy,
            Format::Png,
        );
        let auto = cache_at(
            dir.path(),
            source,
            Style::Research,
            DiagramTheme::Auto,
            Format::Png,
        );
        assert_ne!(ink.unwrap(), navy.as_ref().unwrap().clone());
        // 「按文种自动」在研究报告里就是藏青，共用同一张缓存。
        assert_eq!(auto.unwrap(), navy.unwrap());
    }

    #[test]
    fn check_rejects_overrides_but_keeps_arrow_syntax() {
        assert!(check("%% 注释\nflowchart LR\n A <--> B\n C <-.-> D").is_ok());
        assert!(check("graph TD;\n A --> B").is_ok());
        assert!(check("sequenceDiagram\n A->>B: 你好").is_ok());
        assert!(check("gantt\n A :a1, 2026-10-01, 3d").is_ok());
        assert!(check("pie title 构成\n \"甲\" : 1").is_ok());
        assert!(check("timeline\n section 一期\n 任务").is_ok());
        // 未接入的图种给出清单式报错。
        assert!(check("stateDiagram-v2\n [*] --> 甲").is_err());
        assert!(check("sankey-beta\n 甲,乙,1").is_err());
        assert!(check("radar-beta\n axis a, b\n curve x {1, 2}").is_err());
        assert!(check("flowchart LR\n A[甲<br>乙] --> B").is_err());
        assert!(check("flowchart LR\n A --> B\n click A \"https://example.com\"").is_err());
        assert!(check("%%{init: {'theme':'dark'}}%%\nflowchart LR\n A --> B").is_err());
        // 节点文字里出现 click 不算点击指令。
        assert!(check("flowchart LR\n A[click 按钮] --> B").is_ok());
    }

    #[test]
    fn official_canvas_is_text_width_and_keeps_font_size() {
        let small = placement(Style::Official, 300.0, 120.0).unwrap();
        assert!((small.width - OFFICIAL_TEXT_WIDTH_PT).abs() < 1e-6);
        assert!((small.scale - 12.0 / LAYOUT_FONT_PX).abs() < 1e-9);
        // 超宽、超高仍显示，并明确提示缩小后的字号。
        assert!(
            size_warning(
                Style::Official,
                placement(Style::Official, 2000.0, 120.0).unwrap()
            )
            .is_some()
        );
        assert!(
            size_warning(
                Style::Official,
                placement(Style::Official, 200.0, 3000.0).unwrap()
            )
            .is_some()
        );
    }

    #[test]
    fn research_canvas_keeps_font_size_without_bottom_padding() {
        let natural = 10.5 / LAYOUT_FONT_PX;
        for (width, height) in [(160.0, 90.0), (300.0, 260.0), (420.0, 420.0)] {
            let placed = placement(Style::Research, width, height).unwrap();
            assert!((placed.width - RESEARCH_TEXT_WIDTH_PT).abs() < 0.01);
            assert!(width * placed.scale <= placed.width + 1e-6);
            assert!((placed.scale - natural).abs() < 1e-9);
            assert!((placed.height - height * natural).abs() < 1e-9);
        }
        assert!(
            size_warning(
                Style::Research,
                placement(Style::Research, 1400.0, 200.0).unwrap()
            )
            .is_some()
        );
        assert!(
            size_warning(
                Style::Research,
                placement(Style::Research, 300.0, 2400.0).unwrap()
            )
            .is_some()
        );
    }

    #[test]
    fn short_horizontal_diagram_has_no_artificial_bottom_space() {
        let source = "flowchart LR\n A[收文] --> B[办理] --> C[归档]";
        let svg = layout_svg(source, Style::Research, DiagramTheme::Auto).unwrap();
        let (width, height) = view_box(&svg).unwrap();
        let placed = placement(Style::Research, width, height).unwrap();
        assert!((placed.height - height * 10.5 / LAYOUT_FONT_PX).abs() < 1e-9);
        let dir = tempfile::tempdir().unwrap();
        for format in [Format::Png, Format::Pdf] {
            let relative = cache_at(
                dir.path(),
                source,
                Style::Research,
                DiagramTheme::Auto,
                format,
            )
            .unwrap();
            let path = dir.path().join(&relative);
            // 缓存文件名是纯 sha256、没有扩展名：格式只能按内容判断。
            let bytes = crate::images::read_from_base(dir.path(), &relative).unwrap();
            match format {
                Format::Png => {
                    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
                    let size = crate::document::figure_size::probe(&path, None).unwrap();
                    assert_eq!(
                        crate::document::figure_size::width_fraction_for_path(
                            size,
                            Path::new("figures/photo.png")
                        ),
                        crate::document::figure_size::width_fraction(size),
                    );
                    // 宽图按分档也是满版心。
                    assert_eq!(
                        crate::document::figure_size::width_fraction_for_path(size, &path),
                        1.0
                    );
                }
                Format::Pdf => assert!(bytes.starts_with(b"%PDF")),
            }
            if let Some(preview) = std::env::var_os("GONGWEN_MERMAID_PREVIEW") {
                let preview = std::path::PathBuf::from(preview);
                fs::create_dir_all(&preview).unwrap();
                fs::copy(
                    &path,
                    preview.join(format!("horizontal-Research.{}", format.extension())),
                )
                .unwrap();
            }
        }
    }

    #[test]
    fn materialize_keeps_caption_and_anchor_for_research_export() {
        let dir = tempfile::tempdir().unwrap();
        let markdown = "前文。\n\n```mermaid\nflowchart LR\n A[收文] --> B[办理]\n```\n图：办理流程 {#fig:flow}\n\n后文。\n";
        let rendered = materialize_at(
            dir.path(),
            markdown,
            Style::Research,
            DiagramTheme::Auto,
            Format::Pdf,
        )
        .unwrap();
        assert!(rendered.contains("![办理流程](mermaid-cache/"));
        // 缓存引用是纯 sha256、不带扩展名，格式由资源库记录。
        assert!(rendered.contains("){#fig:flow}"));
        assert!(rendered.contains("前文。\n\n"));
        assert!(rendered.ends_with("\n后文。\n"));
        assert!(!rendered.contains("```mermaid"));
        let official = materialize_at(
            dir.path(),
            markdown,
            Style::Official,
            DiagramTheme::Auto,
            Format::Png,
        )
        .unwrap();
        assert!(official.contains("![办理流程](mermaid-cache/"));
        assert!(official.contains(")\n"));
    }

    #[test]
    fn research_converter_embeds_native_diagram_in_pdf_data_and_docx() {
        let dir = tempfile::tempdir().unwrap();
        let body = "# 流程研究\n\n<!-- [正文] -->\n\n## 办理环节\n\n见图 {@fig:flow}。\n\n```mermaid\nflowchart LR\n A[收文] --> B[办理]\n```\n图：办理流程 {#fig:flow}\n";
        let source_for = |format: Format| {
            let rendered = materialize_at(
                dir.path(),
                body,
                Style::Research,
                DiagramTheme::Auto,
                format,
            )
            .unwrap();
            let document =
                format!("---\n文件类型: 研究报告\n文件名称: 流程研究\n---\n\n{rendered}");
            let source = dir.path().join("research.md");
            fs::write(&source, document).unwrap();
            source
        };

        // PDF：Typst 排版数据里是一张满宽、带图号的插图。
        let doc = crate::mdx::typst_research::build(&source_for(Format::Pdf)).unwrap();
        let data = serde_json::to_value(&doc).unwrap();
        let figure = data["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["k"] == "figure")
            .expect("图表应排成插图");
        // 缓存引用没有扩展名，但 mdx 现在按文件头认出 PDF 并取页面尺寸；Mermaid
        // 画布按逻辑目录 `mermaid-cache/` 判满宽（见 mdx figure_size），结果仍与
        // 旧版一致：满版心。
        assert_eq!(
            figure["width"].as_f64(),
            Some(1.0),
            "Mermaid 画布应满版心：{}",
            figure["width"]
        );
        assert_eq!(figure["number"], "1");
        assert_eq!(figure["label"], "fig:flow");

        // Word。
        let output = dir.path().join("report.docx");
        crate::mdx::convert_research_docx_with_blocks(&source_for(Format::Png), &output, |body| {
            crate::export::typst::research_body::blocks(body, &Default::default())
        })
        .unwrap();
        let file = fs::File::open(output).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        assert!(
            archive
                .file_names()
                .filter_map(Result::ok)
                .any(|name| name.starts_with("word/media/"))
        );
        let mut xml = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("word/document.xml").unwrap(), &mut xml)
            .unwrap();
        assert!(xml.contains("cx=\"5616000\""), "图表宽度必须保持 156 mm");
    }

    /// 资源库不可用时 Mermaid 缓存回退成槽位目录里的密文文件：密钥在场时图与
    /// 警告都能读回；失钥后都读不到。命中判定要求「存在且当前密钥可读」——
    /// 失钥（锁定中）保持命中不重渲染（写出来是明文反而毁掉密文）；手上有密钥
    /// 但解不开（降级模式下换过密钥的旧缓存）判未命中，重渲染后用当前密钥覆盖。
    ///
    /// 测试只覆盖本线程的配置目录与密钥句柄，**不改全局 `set_current_slot`**——
    /// 那是进程级状态，并行测试会互相踩。
    #[test]
    fn sealed_cache_and_warning_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        crate::storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        crate::vault::set_key_handle([17u8; 32], true);
        let outcome = (|| -> Result<()> {
            let relative = cache_at(
                dir.path(),
                SAMPLE,
                Style::Official,
                DiagramTheme::Ink,
                Format::Png,
            )?;
            anyhow::ensure!(
                relative.starts_with("mermaid-cache/"),
                "返回给正文的相对路径仍是 mermaid-cache/ 前缀：{relative}"
            );
            let name = relative.trim_start_matches("mermaid-cache/");
            let slot = crate::storage::slot_subdir(crate::storage::MERMAID_CACHE_DIR)?;
            let physical = slot.join(name);
            anyhow::ensure!(
                physical.is_file(),
                "缓存没有回退到当前槽位的缓存目录：{}",
                physical.display()
            );
            anyhow::ensure!(
                crate::vault::is_sealed_file(&fs::read(&physical)?),
                "没有资源库时加密工作区的缓存必须是密文"
            );
            let plain = crate::images::read_from_base(dir.path(), &relative)?;
            anyhow::ensure!(plain.starts_with(b"\x89PNG"), "密钥在场时应读回原图");

            // 警告是独立逻辑引用 `<relative>.warning`，读到的是解密后的文本。
            let warning = slot.join(format!("{name}.warning"));
            anyhow::ensure!(warning.is_file(), "警告 sidecar 没有跟图一起写");
            anyhow::ensure!(
                crate::vault::is_sealed_file(&fs::read(&warning)?),
                "警告 sidecar 也必须是密文"
            );
            crate::images::write_managed_file(&warning, "图表过大".as_bytes())?;
            anyhow::ensure!(
                warning_at(dir.path(), &relative).as_deref() == Some("图表过大"),
                "警告应能解密读回"
            );

            crate::vault::clear_key_handle();
            anyhow::ensure!(
                crate::images::read_from_base(dir.path(), &relative).is_err(),
                "失钥后不能把密文当明文读"
            );
            anyhow::ensure!(
                warning_at(dir.path(), &relative).is_none(),
                "失钥后读不到警告"
            );
            // 命中判定要求可读；没有密钥句柄（锁定中）时保持命中、不重渲染——
            // 重渲染写出来是明文，反而毁掉密文缓存。
            anyhow::ensure!(
                cache_at(
                    dir.path(),
                    SAMPLE,
                    Style::Official,
                    DiagramTheme::Ink,
                    Format::Png
                )
                .is_ok(),
                "失钥时保持命中，不重渲染"
            );
            anyhow::ensure!(
                crate::vault::is_sealed_file(&fs::read(&physical)?),
                "命中路径不能把密文改成明文"
            );

            // 换一把密钥（模拟改锁密码后的降级文件模式）：旧密文解不开，
            // 应判未命中、重新渲染并以新密钥覆盖，图表不再永远显示占位。
            crate::vault::set_key_handle([18u8; 32], true);
            let rerendered = cache_at(
                dir.path(),
                SAMPLE,
                Style::Official,
                DiagramTheme::Ink,
                Format::Png,
            )?;
            anyhow::ensure!(rerendered == relative, "同一张图的相对路径应稳定");
            let plain = crate::images::read_from_base(dir.path(), &relative)?;
            anyhow::ensure!(plain.starts_with(b"\x89PNG"), "新密钥应能读回重渲的图");
            anyhow::ensure!(
                crate::vault::is_sealed_file(&fs::read(&warning)?),
                "警告 sidecar 也要用新密钥重新密封"
            );
            anyhow::ensure!(
                crate::images::read_managed_file(&warning).is_ok(),
                "新密钥应能读回警告文本"
            );
            Ok(())
        })();
        crate::vault::clear_key_handle();
        crate::storage::set_test_config_dir(None);
        outcome.unwrap();
    }

    /// 样张 / 测试的临时 base 不参与资源库与槽位映射：仍按普通目录写，不碰配置目录。
    #[test]
    fn temporary_base_bypasses_slot_mapping() {
        let config = tempfile::tempdir().unwrap();
        let base = tempfile::tempdir().unwrap();
        crate::storage::set_test_config_dir(Some(config.path().to_path_buf()));
        crate::vault::clear_key_handle();
        let outcome = (|| -> Result<()> {
            let relative = cache_at(
                base.path(),
                SAMPLE,
                Style::Official,
                DiagramTheme::Ink,
                Format::Png,
            )?;
            anyhow::ensure!(relative.starts_with("mermaid-cache/"), "{relative}");
            let physical = base.path().join(&relative);
            anyhow::ensure!(physical.is_file(), "临时 base 里应有缓存文件");
            let raw = fs::read(&physical)?;
            anyhow::ensure!(
                !crate::vault::is_sealed_file(&raw),
                "没有密钥时临时 base 里应是明文"
            );
            anyhow::ensure!(raw.starts_with(b"\x89PNG"), "缓存应是 PNG");
            // 引用仍是逻辑引用，读侧按同一 base 回退文件。
            anyhow::ensure!(
                crate::images::read_from_base(base.path(), &relative)? == raw,
                "逻辑引用应能读回同一份字节"
            );
            anyhow::ensure!(
                base.path().join(format!("{relative}.warning")).is_file(),
                "警告按独立逻辑引用写到临时 base"
            );
            anyhow::ensure!(
                warning_at(base.path(), &relative).is_none(),
                "没有警告时不应读出内容"
            );
            anyhow::ensure!(
                !crate::storage::slot_subdir(crate::storage::MERMAID_CACHE_DIR)?.exists(),
                "临时 base 不得写到配置目录的槽位目录"
            );
            Ok(())
        })();
        crate::storage::set_test_config_dir(None);
        outcome.unwrap();
    }
    #[test]
    fn preview_png_renders_in_background_and_then_hits_memory() {
        struct ResetConfigDir;
        impl Drop for ResetConfigDir {
            fn drop(&mut self) {
                crate::storage::set_test_config_dir(None);
            }
        }
        let dir = tempfile::tempdir().unwrap();
        crate::storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        let _reset = ResetConfigDir;
        let ctx = egui::Context::default();
        let source = "graph TD\n  A_PREVIEW_UNIQUE --> B_PREVIEW_UNIQUE".to_string();
        assert_eq!(
            preview_png(&ctx, &source, Style::Official),
            MermaidPreview::Rendering
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            match preview_png(&ctx, &source, Style::Official) {
                MermaidPreview::Ready { src, warning: _ } => {
                    assert!(src.starts_with("mermaid-cache/"), "{src}");
                    assert!(matches!(
                        preview_png(&ctx, &source, Style::Official),
                        MermaidPreview::Ready { .. }
                    ));
                    break;
                }
                MermaidPreview::Rendering => {
                    assert!(std::time::Instant::now() < deadline, "后台渲染超时未完成");
                    std::thread::sleep(std::time::Duration::from_millis(60));
                }
                MermaidPreview::Failed(error) => panic!("预览渲染失败：{error}"),
            }
        }
    }
}
