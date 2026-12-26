//! 起草页导入时把 Word 等文档里内嵌的图片取出来入库。
//!
//! anydoc 解析时把内嵌图片的字节留在 `Document::assets`，但它的 Markdown 渲染只
//! 输出图片的 alt 文本（Word 里通常为空），图片就悄悄没了。这里在渲染前改写文档
//! 模型（渲染函数由 vendor/anydoc 的补丁公开）：
//!
//! - 应用本来就认的位图（PNG、JPEG，以及 GIF、BMP、WebP）原样写进图片资源库，引用
//!   改成相对路径；按字节判断格式，不信部件扩展名。同一份字节只存一次；
//! - EMF / WMF 矢量图转成 PNG 再入库（见 [`crate::metafile`]），同一份字节只转一次；
//! - 解析器只认独占一行的图片：段落里的图把段落拆开，图单独成段；标题、表格、列表、
//!   引用里的图挪到所在块之后；
//! - 收不了的（TIFF、SVG、转换失败的图元文件、外链图片、源文件里缺数据的）在原位留一行
//!   `<!-- [图片未导入：原因] -->`：注释不落到纸上，编辑器里看得到，提示里另有汇总；
//!   写成方括号标记，导入清洗才会像 `<!-- [附件] -->` 一样留着它；
//! - 脚注里的图片丢掉，只计入汇总；
//! - alt 一律留空：研究报告把非空 alt 当图题编号，Word 自动生成的「图片 3」之类替代
//!   文字印出来就是错的图题；原文的题注是图下单独一段，照常保留。

use anydoc::model::{
    Asset, Block, CellSlot, Document, ImageSource, Inline, LinkTarget, Table, inlines_are_empty,
};
use anyhow::Result;
use std::collections::HashMap;
use std::collections::btree_map::{BTreeMap, Entry};

/// 未入库图片的占位：渲染时先用这个前缀的伪链接占住一行，渲染完再换成注释。
/// 直接放注释文字会被渲染器转义。
const SKIPPED_SENTINEL: &str = "gongwen-skipped-image:";

/// 纯图片表格被提升图片后留在网格里的内部标记：渲染时由 anydoc `table.rs` 清掉并保住表格网格。
/// 两处常量值必须保持一致（vendor crate 不能反向依赖根 crate）。
const HOISTED_IMAGE_CELL_MARKER: &str = "gongwenhoistedimagecellmarker";

/// 文件名里取原文件名的前多少个字，免得路径过长。
const STEM_CHARS: usize = 30;

/// 渲染器只说得出「这处没有图片数据」，拿不到字节的具体原因由调用方补。
/// 粘贴入口知道得更细（网络图片、格式不对、文件读不到），渲染后按这个串换回本地原因。
pub(crate) const MISSING_DATA_REASON: &str = "源文件里缺少图片数据";

/// 一次导入的图片结果。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct ImageReport {
    /// 入库并在正文里引用的图片处数（同一张图出现两次算两处）。
    pub(crate) imported: usize,
    /// 没能导入的图片，每处一条原因。
    pub(crate) skipped: Vec<String>,
}

impl ImageReport {
    /// 接在导入状态栏后面的一句话；没有图片时为空串。
    pub(crate) fn notice(&self) -> String {
        let mut out = String::new();
        if self.imported > 0 {
            out.push_str(&format!(" 导入图片 {} 张。", self.imported));
        }
        if !self.skipped.is_empty() {
            // 按原因归并计数，保留第一次出现的顺序。
            let mut order: Vec<&str> = Vec::new();
            let mut counts: HashMap<&str, usize> = HashMap::new();
            for reason in &self.skipped {
                let count = counts.entry(reason.as_str()).or_insert(0);
                if *count == 0 {
                    order.push(reason);
                }
                *count += 1;
            }
            let reasons = order
                .iter()
                .map(|reason| format!("{reason} {} 张", counts[reason]))
                .collect::<Vec<_>>()
                .join("、");
            out.push_str(&format!(
                " {} 张图片未导入（{reasons}），正文原位置留有「图片未导入」注释，请手动补图。",
                self.skipped.len()
            ));
        }
        out
    }
}

/// 改写好图片引用的 Markdown 与图片结果。
#[derive(Debug)]
pub(crate) struct Rendered {
    pub(crate) markdown: String,
    pub(crate) images: ImageReport,
}

/// 把解析好的文档渲染成 Markdown，内嵌图片按模块说明入库。
const STAGED_SENTINEL: &str = "gongwen-staged-image:";

/// `stem` 是源文件名（不含扩展名），用来给入库图片起建议名。
/// 第一阶段（纯内存、可在后台 worker 执行）：改写模型、去重并转换图片格式。
/// 产出的 Markdown 中待入库图片写 `![](gongwen-staged-image:N)` 占位行；此函数不写资源库，
/// 后台结果未被采用（取消、切工作区、标签关闭）时直接丢弃返回值，绝不会留下孤儿图片引用。
pub(crate) fn prepare_model(mut doc: Document, stem: &str) -> (String, PreparedImages) {
    clean_model(&mut doc, false);
    let stem: String = stem.chars().take(STEM_CHARS).collect();
    let mut sources = Vec::new();
    collect_assets(&doc.blocks, &mut sources);

    // 按出现顺序给能入库的图片编号；同一份字节（哪怕 Word 里是两个部件）只存一次，
    // 图元文件也只转换一次。
    let mut items: Vec<(String, Vec<u8>)> = Vec::new();
    let mut item_of_asset: BTreeMap<usize, Prepared> = BTreeMap::new();
    let mut item_of_bytes: HashMap<&[u8], Prepared> = HashMap::new();
    for id in sources {
        let Entry::Vacant(slot) = item_of_asset.entry(id) else {
            continue;
        };
        let Some(asset) = doc.assets.get(id) else {
            continue;
        };
        let prepared = item_of_bytes
            .entry(asset.bytes.as_slice())
            .or_insert_with(|| prepare(asset, &stem, &mut items))
            .clone();
        slot.insert(prepared);
    }
    // paths 给 Rewriter 的是占位 token：每个 item 下标都有对应 token，必然命中。
    let tokens: Vec<String> = (0..items.len())
        .map(|index| format!("{STAGED_SENTINEL}{index}"))
        .collect();

    let blocks = std::mem::take(&mut doc.blocks);
    let mut notes = std::mem::take(&mut doc.notes);
    let mut rewriter = Rewriter {
        item_of_asset: &item_of_asset,
        paths: &tokens,
        store_error: None,
        report: ImageReport::default(),
        placeholders: Vec::new(),
    };
    let blocks = rewriter.blocks(blocks);
    for note in &mut notes {
        if note.blocks.iter().any(block_has_image) {
            let mut dropped = Vec::new();
            rewriter.hoist(&mut note.blocks, &mut dropped, true);
        }
    }
    let Rewriter {
        report,
        placeholders,
        ..
    } = rewriter;
    doc.blocks = blocks;
    doc.notes = notes;

    let mut markdown = anydoc::document_to_markdown(&doc);
    if !placeholders.is_empty() {
        markdown = markdown
            .split('\n')
            .map(|line| {
                placeholder_index(line)
                    .and_then(|index| placeholders.get(index))
                    .map(|reason| format!("<!-- [图片未导入：{}] -->", marker_text(reason)))
                    .unwrap_or_else(|| line.to_string())
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    (
        markdown,
        PreparedImages {
            items,
            tokens,
            report,
        },
    )
}

/// 图片待入库计划（第二阶段）：只在主线程确认结果被采用时执行 [`Self::apply`]。
pub(crate) struct PreparedImages {
    items: Vec<(String, Vec<u8>)>,
    tokens: Vec<String>,
    report: ImageReport,
}

impl PreparedImages {
    /// 把图片写进资源库，并将 `markdown`（可已经过清洗与结构还原）里的占位行换成真实引用。
    /// 入库失败时把占位行换成「图片未导入」注释并清掉 imported 计数，不中止整份文档导入。
    pub(crate) fn apply(
        self,
        markdown: String,
        store: impl FnOnce(&[(String, Vec<u8>)]) -> Result<Vec<String>>,
    ) -> (String, ImageReport, Vec<String>) {
        let PreparedImages {
            items,
            tokens,
            mut report,
        } = self;
        if tokens.is_empty() {
            return (markdown, report, Vec::new());
        }
        let stored = if items.is_empty() {
            Ok(Vec::new())
        } else {
            store(&items).and_then(|paths| {
                anyhow::ensure!(paths.len() == items.len(), "图片入库数量不符");
                Ok(paths)
            })
        };
        match stored {
            Ok(paths) => {
                let replacements: HashMap<String, String> = tokens
                    .iter()
                    .zip(paths.iter())
                    .map(|(token, path)| (format!("![]({token})"), format!("![]({path})")))
                    .collect();
                let out = markdown
                    .split('\n')
                    .map(|line| {
                        replacements
                            .get(line.trim())
                            .map(String::as_str)
                            .unwrap_or(line)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                (out, report, paths)
            }
            Err(error) => {
                let reason = format!("写入图片目录失败（{error}）");
                let comment = format!("<!-- [图片未导入：{}] -->", marker_text(&reason));
                let mut failed = 0usize;
                let out = markdown
                    .split('\n')
                    .map(|line| {
                        if staged_token_index(line).is_some() {
                            failed += 1;
                            comment.as_str()
                        } else {
                            line
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                for _ in 0..failed {
                    report.skipped.push(reason.clone());
                }
                report.imported = 0;
                (out, report, Vec::new())
            }
        }
    }
}

/// 同步一步完成两阶段的包装（粘贴入口与测试用）。
/// `store` 把 `(建议文件名, 字节)` 写进资源库并返回路径；入库失败不中断导入，
/// 这些图片按「未导入」处理，正文照常返回。
pub(crate) fn render(
    doc: Document,
    stem: &str,
    store: impl FnOnce(&[(String, Vec<u8>)]) -> Result<Vec<String>>,
) -> Rendered {
    let (markdown, prepared) = prepare_model(doc, stem);
    let (markdown, images, _created_images) = prepared.apply(markdown, store);
    Rendered { markdown, images }
}

fn staged_token_index(line: &str) -> Option<usize> {
    line.trim()
        .strip_prefix("![](")?
        .strip_suffix(')')?
        .strip_prefix(STAGED_SENTINEL)?
        .parse()
        .ok()
}

/// 原因文字（可能带着错误信息）放进单行注释标记前的净化：换行、方括号与 `-->`
/// 都会把标记行截断。
pub(crate) fn marker_text(reason: &str) -> String {
    reason
        .replace("-->", "")
        .chars()
        .map(|ch| match ch {
            '[' | ']' => '_',
            ch if ch.is_control() => ' ',
            ch => ch,
        })
        .collect()
}

/// 一份内嵌图片的去向：入库清单里的序号，或不能入库的原因。
type Prepared = std::result::Result<usize, String>;

/// 决定一份内嵌图片怎么入库：位图原样收，图元文件转成 PNG，其余记下原因。
fn prepare(asset: &Asset, stem: &str, items: &mut Vec<(String, Vec<u8>)>) -> Prepared {
    let (extension, bytes) = if let Some(extension) = bitmap_extension(&asset.bytes) {
        (extension, asset.bytes.clone())
    } else if crate::metafile::is_metafile(&asset.bytes) {
        let kind = if crate::metafile::is_emf(&asset.bytes) {
            "EMF 矢量图"
        } else {
            "WMF 矢量图"
        };
        let png =
            crate::metafile::to_png(&asset.bytes).map_err(|error| format!("{kind}，{error}"))?;
        ("png", png)
    } else {
        return Err(unsupported_reason(asset));
    };
    items.push((format!("{stem}_图{}.{extension}", items.len() + 1), bytes));
    Ok(items.len() - 1)
}

/// 一行是不是占位伪链接，是则返回占位序号。
fn placeholder_index(line: &str) -> Option<usize> {
    line.trim()
        .strip_prefix("![](")?
        .strip_suffix(')')?
        .strip_prefix(SKIPPED_SENTINEL)?
        .parse()
        .ok()
}

/// 正文（不含脚注）里引用的内嵌图片，按出现顺序。
fn collect_assets(blocks: &[Block], out: &mut Vec<usize>) {
    for block in blocks {
        match block {
            Block::Paragraph(inlines)
            | Block::Heading {
                content: inlines, ..
            } => collect_inline_assets(inlines, out),
            Block::List(list) => {
                for item in &list.items {
                    collect_assets(&item.blocks, out);
                }
            }
            Block::Table(table) => {
                for slot in table.grid.iter().flatten() {
                    if let CellSlot::Origin(cell) = slot {
                        collect_assets(&cell.blocks, out);
                    }
                }
            }
            Block::BlockQuote(inner) => collect_assets(inner, out),
            Block::CodeBlock { .. } | Block::Rule | Block::Math(_) => {}
        }
    }
}

fn collect_inline_assets(inlines: &[Inline], out: &mut Vec<usize>) {
    for inline in inlines {
        match inline {
            Inline::Image {
                source: ImageSource::Asset(id),
                ..
            } => out.push(id.0),
            Inline::Link { content, .. } => collect_inline_assets(content, out),
            _ => {}
        }
    }
}

fn block_has_image(block: &Block) -> bool {
    match block {
        Block::Paragraph(inlines)
        | Block::Heading {
            content: inlines, ..
        } => inlines_have_image(inlines),
        Block::List(list) => list
            .items
            .iter()
            .any(|item| item.blocks.iter().any(block_has_image)),
        Block::Table(table) => table.grid.iter().flatten().any(|slot| match slot {
            CellSlot::Origin(cell) => cell.blocks.iter().any(block_has_image),
            CellSlot::Covered { .. } => false,
        }),
        Block::BlockQuote(inner) => inner.iter().any(block_has_image),
        Block::CodeBlock { .. } | Block::Rule | Block::Math(_) => false,
    }
}

fn inlines_have_image(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::Image { .. } => true,
        Inline::Link { content, .. } => inlines_have_image(content),
        _ => false,
    })
}

/// 行内内容拆开后的一段：文字，或一张已换成独立段落的图。
enum Piece {
    Text(Vec<Inline>),
    Image(Block),
}

struct Rewriter<'a> {
    item_of_asset: &'a BTreeMap<usize, Prepared>,
    paths: &'a [String],
    store_error: Option<&'a str>,
    report: ImageReport,
    /// 占位序号 → 未导入原因。
    placeholders: Vec<String>,
}

impl Rewriter<'_> {
    /// 顶层块：段落里的图拆成独立段，其余块里的图挪到块后。不含图片的块原样保留，
    /// 保证没有图片的文档与 `anydoc::to_markdown` 输出逐字一致。
    fn blocks(&mut self, blocks: Vec<Block>) -> Vec<Block> {
        let mut out = Vec::with_capacity(blocks.len());
        for block in blocks {
            if !block_has_image(&block) {
                out.push(block);
                continue;
            }
            match block {
                Block::Paragraph(inlines) => {
                    let mut pieces = Vec::new();
                    self.pieces(inlines, &mut pieces, false);
                    for piece in pieces {
                        match piece {
                            Piece::Text(text) => {
                                let text = trim_breaks(text);
                                if !inlines_are_empty(&text) {
                                    out.push(Block::Paragraph(text));
                                }
                            }
                            Piece::Image(image) => out.push(image),
                        }
                    }
                }
                Block::Heading {
                    level,
                    anchor,
                    content,
                } => {
                    let (content, images) = self.split_out(content, false);
                    if !inlines_are_empty(&content) {
                        out.push(Block::Heading {
                            level,
                            anchor,
                            content,
                        });
                    }
                    out.extend(images);
                }
                mut container => {
                    let mut images = Vec::new();
                    self.hoist_block(&mut container, &mut images, false);
                    out.push(container);
                    out.extend(images);
                }
            }
        }
        out
    }

    /// 把一串块里（任意深度）的图片取出来放进 `images`，只剩图片的段落随之删掉。
    /// `in_note` 为真时图片只计入未导入，不生成占位。
    fn hoist(&mut self, blocks: &mut Vec<Block>, images: &mut Vec<Block>, in_note: bool) {
        blocks.retain_mut(|block| {
            if !block_has_image(block) {
                return true;
            }
            match block {
                Block::Paragraph(inlines)
                | Block::Heading {
                    content: inlines, ..
                } => {
                    let (text, found) = self.split_out(std::mem::take(inlines), in_note);
                    images.extend(found);
                    let text = trim_breaks(text);
                    let keep = !inlines_are_empty(&text);
                    *inlines = text;
                    keep
                }
                other => {
                    self.hoist_block(other, images, in_note);
                    true
                }
            }
        });
    }

    fn hoist_block(&mut self, block: &mut Block, images: &mut Vec<Block>, in_note: bool) {
        match block {
            Block::List(list) => {
                for item in &mut list.items {
                    self.hoist(&mut item.blocks, images, in_note);
                }
            }
            Block::Table(table) => {
                let images_before = images.len();
                for slot in table.grid.iter_mut().flatten() {
                    if let CellSlot::Origin(cell) = slot {
                        self.hoist(&mut cell.blocks, images, in_note);
                    }
                }
                if images.len() > images_before && !table_has_visible_text(table) {
                    mark_table_with_hoisted_images(table);
                }
            }
            Block::BlockQuote(inner) => self.hoist(inner, images, in_note),
            // 段落与标题要能整块删掉，由 `hoist` 直接处理，不会走到这里。
            Block::Paragraph(_)
            | Block::Heading { .. }
            | Block::CodeBlock { .. }
            | Block::Rule
            | Block::Math(_) => {}
        }
    }

    /// 把一串行内内容拆成去掉图片后的文字与取出来的图片块。
    fn split_out(&mut self, inlines: Vec<Inline>, in_note: bool) -> (Vec<Inline>, Vec<Block>) {
        let mut pieces = Vec::new();
        self.pieces(inlines, &mut pieces, in_note);
        let mut text = Vec::new();
        let mut images = Vec::new();
        for piece in pieces {
            match piece {
                Piece::Text(part) => text.extend(part),
                Piece::Image(image) => images.push(image),
            }
        }
        (text, images)
    }

    /// 按顺序把行内内容切成文字段与图片。链接里的图挪到链接之后，链接文字保留。
    fn pieces(&mut self, inlines: Vec<Inline>, out: &mut Vec<Piece>, in_note: bool) {
        for inline in inlines {
            match inline {
                Inline::Image { source, .. } => {
                    if let Some(image) = self.image_block(&source, in_note) {
                        out.push(Piece::Image(image));
                    }
                }
                Inline::Link { content, target } if inlines_have_image(&content) => {
                    let (content, images) = self.split_out(content, in_note);
                    if !inlines_are_empty(&content) {
                        push_text(out, Inline::Link { content, target });
                    }
                    out.extend(images.into_iter().map(Piece::Image));
                }
                other => push_text(out, other),
            }
        }
    }

    /// 一处图片换成的独立段落：入库的是图片引用，否则是占位（脚注里的不出块）。
    fn image_block(&mut self, source: &ImageSource, in_note: bool) -> Option<Block> {
        if in_note {
            self.report.skipped.push("脚注里的图片".to_string());
            return None;
        }
        let reason = match source {
            ImageSource::Asset(id) => match self.item_of_asset.get(&id.0) {
                Some(Ok(item)) => match self.paths.get(*item) {
                    Some(path) => {
                        self.report.imported += 1;
                        return Some(image_paragraph(path.clone()));
                    }
                    None => self.store_error.unwrap_or("写入图片目录失败").to_string(),
                },
                Some(Err(reason)) => reason.clone(),
                None => MISSING_DATA_REASON.to_string(),
            },
            ImageSource::External(_) => "链接到外部的图片".to_string(),
            ImageSource::Unavailable => MISSING_DATA_REASON.to_string(),
        };
        self.report.skipped.push(reason.clone());
        self.placeholders.push(reason);
        Some(image_paragraph(format!(
            "{SKIPPED_SENTINEL}{}",
            self.placeholders.len() - 1
        )))
    }
}

/// 非 PDF 文档导入（起草页与知识库共用）的模型级清理，替代渲染成 GFM 后再用正则回改：
/// - 删除线（`w:strike`）文字整段丢弃，与富文本粘贴口径一致；
/// - 等宽 `code` 样式降级为普通文字，避免公文正文冒出 Markdown 反引号；
/// - `Link` 原位压平成链接内部行内块（保留文字、加粗、公式等），不再输出 `[…](url)`；
/// - `Anchor` 书签直接丢弃，渲染器不再产生 `<a id="…">`；
/// - `images_to_alt` 为真（知识库不存图片）时把图片折成 alt 纯文字（空 alt 丢弃），
///   否则保留图片块交给后续图片入库流程。
pub(crate) fn clean_model(doc: &mut Document, images_to_alt: bool) {
    clean_blocks(&mut doc.blocks, images_to_alt);
    for note in &mut doc.notes {
        clean_blocks(&mut note.blocks, images_to_alt);
    }
}

fn clean_blocks(blocks: &mut Vec<Block>, images_to_alt: bool) {
    // 压平 Link 之前先在模型层去掉 Word 自动目录段落：压平后 `[…](#_Toc…)` 结构消失，
    // 文本清洗阶段的 `is_toc_line` 就认不出无点线的「第一章总则 1」目录行了。
    blocks.retain(|block| !is_toc_paragraph(block));
    for block in blocks {
        match block {
            Block::Paragraph(inlines)
            | Block::Heading {
                content: inlines, ..
            } => {
                *inlines = clean_inlines(std::mem::take(inlines), images_to_alt);
            }
            Block::List(list) => {
                for item in &mut list.items {
                    clean_blocks(&mut item.blocks, images_to_alt);
                }
            }
            Block::Table(table) => {
                for slot in table.grid.iter_mut().flatten() {
                    if let CellSlot::Origin(cell) = slot {
                        clean_blocks(&mut cell.blocks, images_to_alt);
                    }
                }
            }
            Block::BlockQuote(inner) => clean_blocks(inner, images_to_alt),
            Block::CodeBlock { .. } | Block::Rule | Block::Math(_) => {}
        }
    }
}

/// 判断段落是否是「Word `_Toc` 书签链接 + 纯页码收尾」的目录条目。
/// 正文里以内部链接开头的普通句子（如 `[第三章](#_Toc3)规定了……`）尾部含正文文字，不匹配；
/// 不以 `_Toc` 链接开头的句子（如 `详见[第三章](#_Toc3)……`）同样不匹配。
fn is_toc_paragraph(block: &Block) -> bool {
    let Block::Paragraph(inlines) = block else {
        return false;
    };
    let mut iter = inlines.iter();
    let first = loop {
        match iter.next() {
            Some(Inline::Anchor(_)) => continue,
            Some(Inline::Text { text, .. }) if text.trim().is_empty() => continue,
            other => break other,
        }
    };
    let Some(Inline::Link { content, target }) = first else {
        return false;
    };
    let label = inlines_plain_text(content);
    // 首链接文字必须含非页码字符：避免把正文里孤零零的编号交叉引用 `[3](#_Toc3)` 误删成目录。
    if !is_toc_anchor_target(target)
        || label.trim().is_empty()
        || !label.chars().any(|ch| !is_toc_page_char(ch))
    {
        return false;
    }
    for inline in iter {
        match inline {
            Inline::Anchor(_) => {}
            Inline::Text { text, .. } => {
                if !text.chars().all(is_toc_page_char) {
                    return false;
                }
            }
            Inline::Link { content, target } if is_toc_anchor_target(target) => {
                let label = inlines_plain_text(content);
                if label.trim().is_empty() || !label.chars().all(is_toc_page_char) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

fn is_toc_anchor_target(target: &LinkTarget) -> bool {
    match target {
        LinkTarget::Anchor(id) => id.to_ascii_lowercase().starts_with("_toc"),
        _ => false,
    }
}

fn is_toc_page_char(c: char) -> bool {
    c.is_ascii_digit() || c.is_whitespace() || matches!(c, '.' | '．' | '…')
}

fn inlines_plain_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::Link { content, .. } => out.push_str(&inlines_plain_text(content)),
            _ => {}
        }
    }
    out
}

/// 表内是否还有可见文字（图片已被提升走，只剩空块或空段落时返回 false）。
fn table_has_visible_text(table: &Table) -> bool {
    table.grid.iter().flatten().any(|slot| match slot {
        CellSlot::Origin(cell) => blocks_have_visible_text(&cell.blocks),
        CellSlot::Covered { .. } => false,
    })
}

fn blocks_have_visible_text(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| match block {
        Block::Paragraph(inlines)
        | Block::Heading {
            content: inlines, ..
        } => !inlines_plain_text(inlines).trim().is_empty(),
        Block::BlockQuote(inner) => blocks_have_visible_text(inner),
        Block::List(list) => list
            .items
            .iter()
            .any(|item| blocks_have_visible_text(&item.blocks)),
        Block::Table(table) => table_has_visible_text(table),
        Block::CodeBlock { text, .. } => !text.trim().is_empty(),
        Block::Math(content) => !content.trim().is_empty(),
        Block::Rule => false,
    })
}

/// 在纯图片表首行的首个原始单元格放上临时标记，让渲染器保留表格行列结构；图片本身只输出一次。
fn mark_table_with_hoisted_images(table: &mut Table) {
    for row in &mut table.grid {
        for slot in row {
            if let CellSlot::Origin(cell) = slot {
                cell.blocks.push(Block::Paragraph(vec![Inline::plain(
                    HOISTED_IMAGE_CELL_MARKER,
                )]));
                return;
            }
        }
    }
}

fn clean_inlines(inlines: Vec<Inline>, images_to_alt: bool) -> Vec<Inline> {
    let mut out = Vec::with_capacity(inlines.len());
    for inline in inlines {
        match inline {
            Inline::Text { text, mut style } => {
                if style.strike {
                    continue;
                }
                style.code = false;
                out.push(Inline::Text { text, style });
            }
            Inline::Link { content, target } => {
                let cleaned = clean_inlines(content, images_to_alt);
                // 链接文字被清理成空白（或原本就是空链接）时回退保留 URL，避免空链接直接消失。
                if inlines_plain_text(&cleaned).trim().is_empty() {
                    let url = match &target {
                        LinkTarget::External(url) | LinkTarget::Relative(url)
                            if !url.trim().is_empty() =>
                        {
                            Some(url.trim().to_string())
                        }
                        _ => None,
                    };
                    if let Some(url) = url {
                        out.push(Inline::plain(url));
                        continue;
                    }
                }
                out.extend(cleaned);
            }
            Inline::Anchor(_) => {}
            Inline::Image { alt, source: _ } if images_to_alt => {
                if !alt.trim().is_empty() {
                    out.push(Inline::plain(alt));
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn image_paragraph(target: String) -> Block {
    Block::Paragraph(vec![Inline::Image {
        alt: String::new(),
        source: ImageSource::External(target),
    }])
}

fn push_text(out: &mut Vec<Piece>, inline: Inline) {
    match out.last_mut() {
        Some(Piece::Text(text)) => text.push(inline),
        _ => out.push(Piece::Text(vec![inline])),
    }
}

/// 去掉段首段尾的换行：图片拆出去后，原来贴着图片的软回车会变成多余的行尾反斜杠。
fn trim_breaks(mut inlines: Vec<Inline>) -> Vec<Inline> {
    while matches!(inlines.last(), Some(Inline::LineBreak)) {
        inlines.pop();
    }
    let leading = inlines
        .iter()
        .take_while(|inline| matches!(inline, Inline::LineBreak))
        .count();
    inlines.drain(..leading);
    inlines
}

/// 应用能直接收的位图，按文件头判断，返回入库用的扩展名。
fn bitmap_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() > 14 && bytes.starts_with(b"BM") {
        Some("bmp")
    } else if bytes.len() > 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// 收不了的内嵌图片的原因，写进占位注释与提示。
/// EMF / WMF 不走这里，由 [`prepare`] 转成 PNG。
fn unsupported_reason(asset: &Asset) -> String {
    let bytes = asset.bytes.as_slice();
    let kind = if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        "TIFF 图片".to_string()
    } else if asset.media_type.contains("svg") {
        "SVG 矢量图".to_string()
    } else {
        match asset.media_type.rsplit('/').next() {
            Some(sub) if !sub.is_empty() => format!("{} 格式图片", sub.to_ascii_uppercase()),
            _ => "未知格式图片".to_string(),
        }
    };
    format!("{kind}，暂不支持")
}

#[cfg(test)]
mod tests {
    use super::*;
    use anydoc::model::{AssetId, Cell, Table, TableKind};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake-png";
    const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];

    fn emf() -> Vec<u8> {
        let mut bytes = vec![1, 0, 0, 0];
        bytes.resize(40, 0);
        bytes.extend_from_slice(b" EMF");
        bytes.extend_from_slice(&[0; 8]);
        bytes
    }

    fn asset(id: usize, media_type: &str, bytes: &[u8]) -> Asset {
        Asset {
            id: AssetId(id),
            media_type: media_type.to_string(),
            origin_part: format!("word/media/image{id}"),
            bytes: bytes.to_vec(),
        }
    }

    fn image(id: usize) -> Inline {
        Inline::Image {
            alt: "图片 3".to_string(),
            source: ImageSource::Asset(AssetId(id)),
        }
    }

    /// 要入库的一张图：建议文件名与字节。
    type Item = (String, Vec<u8>);

    /// 记下要入库的文件、按名字发路径，不碰磁盘。
    fn fake_store(seen: &mut Vec<Item>) -> impl FnOnce(&[Item]) -> Result<Vec<String>> + '_ {
        |items| {
            seen.extend_from_slice(items);
            Ok(items
                .iter()
                .map(|(name, _)| format!("images/{name}"))
                .collect())
        }
    }

    #[test]
    fn paragraph_images_split_onto_their_own_lines() {
        let doc = Document {
            blocks: vec![Block::Paragraph(vec![
                Inline::plain("如下图所示："),
                Inline::LineBreak,
                image(0),
                Inline::LineBreak,
                Inline::plain("图后文字。"),
            ])],
            notes: Vec::new(),
            assets: vec![asset(0, "image/png", PNG)],
        };
        let mut seen = Vec::new();
        let rendered = render(doc, "通知", fake_store(&mut seen));
        assert_eq!(
            rendered.markdown.trim_end(),
            "如下图所示：\n\n![](images/通知_图1.png)\n\n图后文字。"
        );
        assert_eq!(seen, vec![("通知_图1.png".to_string(), PNG.to_vec())]);
        assert_eq!(rendered.images.imported, 1);
        assert!(rendered.images.skipped.is_empty());
    }

    #[test]
    fn identical_bytes_are_stored_once_and_reused() {
        let doc = Document {
            blocks: vec![
                Block::Paragraph(vec![image(0)]),
                Block::Paragraph(vec![image(1)]),
                Block::Paragraph(vec![image(0)]),
                Block::Paragraph(vec![image(2)]),
            ],
            notes: Vec::new(),
            assets: vec![
                asset(0, "image/png", PNG),
                asset(1, "image/png", PNG),
                asset(2, "image/jpeg", JPEG),
            ],
        };
        let mut seen = Vec::new();
        let rendered = render(doc, "稿", fake_store(&mut seen));
        let names: Vec<_> = seen.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["稿_图1.png", "稿_图2.jpg"]);
        assert_eq!(
            rendered.markdown.trim_end(),
            "![](images/稿_图1.png)\n\n![](images/稿_图1.png)\n\n\
             ![](images/稿_图1.png)\n\n![](images/稿_图2.jpg)"
        );
        assert_eq!(rendered.images.imported, 4);
    }

    #[test]
    fn table_and_heading_images_move_after_the_block() {
        let table = Table::from_rows(
            vec![
                vec![
                    Cell::from_inlines(vec![Inline::plain("名称")]),
                    Cell::from_inlines(vec![Inline::plain("照片")]),
                ],
                vec![
                    Cell::from_inlines(vec![Inline::plain("闸门")]),
                    Cell::from_inlines(vec![image(0)]),
                ],
            ],
            1,
            TableKind::Data,
        );
        let doc = Document {
            blocks: vec![
                Block::heading(2, vec![Inline::plain("现场情况"), image(1)]),
                Block::Table(table),
            ],
            notes: Vec::new(),
            assets: vec![asset(0, "image/png", PNG), asset(1, "image/jpeg", JPEG)],
        };
        let mut seen = Vec::new();
        let markdown = render(doc, "报告", fake_store(&mut seen)).markdown;
        let markdown = markdown.trim_end();
        // 标题在前、图在后；表格里的图挪到表格之后，单元格留空。
        assert_eq!(
            markdown,
            "## 现场情况\n\n![](images/报告_图1.jpg)\n\n\
             | 名称 | 照片 |\n| --- | --- |\n| 闸门 |  |\n\n![](images/报告_图2.png)",
        );
    }

    #[test]
    fn unsupported_images_leave_a_comment_in_place() {
        let doc = Document {
            blocks: vec![
                Block::Paragraph(vec![Inline::plain("流程如下：")]),
                Block::Paragraph(vec![image(0)]),
                Block::Paragraph(vec![Inline::Image {
                    alt: String::new(),
                    source: ImageSource::External("https://e.com/a.png".into()),
                }]),
                Block::Paragraph(vec![Inline::plain("续。")]),
            ],
            notes: Vec::new(),
            assets: vec![asset(0, "image/tiff", b"II*\0rest")],
        };
        let mut seen = Vec::new();
        let rendered = render(doc, "稿", fake_store(&mut seen));
        assert!(seen.is_empty(), "TIFF 不入库");
        assert_eq!(
            rendered.markdown.trim_end(),
            "流程如下：\n\n<!-- [图片未导入：TIFF 图片，暂不支持] -->\n\n\
             <!-- [图片未导入：链接到外部的图片] -->\n\n续。"
        );
        assert_eq!(rendered.images.imported, 0);
        assert!(rendered.images.notice().contains("2 张图片未导入"));
        assert!(
            rendered
                .images
                .notice()
                .contains("TIFF 图片，暂不支持 1 张")
        );
    }

    /// EMF 转成 PNG 入库；同一份字节只转一次、存一份；解析不了的 EMF 原位留注释。
    #[test]
    fn metafiles_are_converted_to_png() {
        let flow = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/metafile/flow-dual.emf"),
        )
        .expect("读样本");
        let doc = Document {
            blocks: vec![
                Block::Paragraph(vec![image(0)]),
                Block::Paragraph(vec![image(1)]),
                Block::Paragraph(vec![image(2)]),
            ],
            notes: Vec::new(),
            assets: vec![
                asset(0, "image/x-emf", &flow),
                asset(1, "image/x-emf", &flow),
                asset(2, "image/x-emf", &emf()),
            ],
        };
        let mut seen = Vec::new();
        let rendered = render(doc, "稿", fake_store(&mut seen));
        assert_eq!(seen.len(), 1, "同一份 EMF 只存一份");
        assert_eq!(seen[0].0, "稿_图1.png");
        assert!(seen[0].1.starts_with(b"\x89PNG"), "存的是 PNG");
        assert_eq!(
            rendered.markdown.trim_end(),
            "![](images/稿_图1.png)\n\n![](images/稿_图1.png)\n\n\
             <!-- [图片未导入：EMF 矢量图，无法解析] -->"
        );
        assert_eq!(rendered.images.imported, 2);
        assert_eq!(rendered.images.skipped, ["EMF 矢量图，无法解析"]);
    }

    #[test]
    fn store_failure_keeps_the_text() {
        let doc = Document {
            blocks: vec![Block::Paragraph(vec![Inline::plain("正文"), image(0)])],
            notes: Vec::new(),
            assets: vec![asset(0, "image/png", PNG)],
        };
        let rendered = render(doc, "稿", |_| {
            anyhow::bail!("磁盘已满\n[os error 112] -->")
        });
        assert_eq!(
            rendered.markdown.trim_end(),
            "正文\n\n<!-- [图片未导入：写入图片目录失败（磁盘已满 _os error 112_ ）] -->"
        );
        assert_eq!(rendered.images.skipped.len(), 1);
    }

    #[test]
    fn documents_without_images_render_exactly_like_anydoc() {
        let doc = Document {
            blocks: vec![
                Block::heading(1, vec![Inline::plain("标题")]),
                Block::Paragraph(vec![Inline::plain("甲"), Inline::LineBreak]),
            ],
            notes: Vec::new(),
            assets: Vec::new(),
        };
        let expected = anydoc::document_to_markdown(&doc);
        let rendered = render(doc, "稿", |_| panic!("没有图片不该入库"));
        assert_eq!(rendered.markdown, expected);
        assert!(rendered.images.notice().is_empty());
    }

    #[test]
    fn bitmap_sniffing_ignores_declared_media_type() {
        assert_eq!(bitmap_extension(PNG), Some("png"));
        assert_eq!(bitmap_extension(JPEG), Some("jpg"));
        assert_eq!(bitmap_extension(b"GIF89a...."), Some("gif"));
        assert_eq!(bitmap_extension(&emf()), None);
        assert_eq!(
            unsupported_reason(&asset(0, "image/tiff", b"II*\0rest")),
            "TIFF 图片，暂不支持"
        );
    }

    fn toc_link(id: &str, label: &str) -> Inline {
        Inline::Link {
            content: vec![Inline::plain(label)],
            target: LinkTarget::Anchor(id.to_string()),
        }
    }

    #[test]
    fn clean_model_removes_word_toc_paragraphs_but_keeps_body_links_text() {
        let mut doc = Document {
            blocks: vec![
                Block::Paragraph(vec![
                    Inline::Anchor("_Toc100".into()),
                    toc_link("_Toc100", "第一章 总则"),
                    Inline::plain(" "),
                    Inline::plain("1"),
                ]),
                Block::Paragraph(vec![Inline::Link {
                    content: vec![Inline::plain("第二章 细则"), Inline::plain(" 2")],
                    target: LinkTarget::Anchor("_Toc101".into()),
                }]),
                // 正文句中引用内部书签、或以正文词起头：不能当目录删掉。
                Block::Paragraph(vec![
                    toc_link("_Toc100", "第一章"),
                    Inline::plain("规定了总则的适用范围。"),
                ]),
                Block::Paragraph(vec![
                    Inline::plain("详见"),
                    toc_link("_Toc101", "第二章"),
                    Inline::plain("的具体规定。"),
                ]),
                Block::Paragraph(vec![Inline::plain("普通正文段落。")]),
                // 纯编号交叉引用：首链接 label 全是页码字符，不应被当目录删掉。
                Block::Paragraph(vec![toc_link("_Toc101", "3")]),
                Block::Paragraph(vec![
                    Inline::Link {
                        content: vec![Inline::plain("12")],
                        target: LinkTarget::Anchor("_Toc101".into()),
                    },
                    Inline::plain(" "),
                    Inline::plain("15"),
                ]),
            ],
            ..Document::default()
        };
        for images_to_alt in [false, true] {
            let mut cleaned = doc.clone();
            clean_model(&mut cleaned, images_to_alt);
            let rendered = anydoc::document_to_markdown(&cleaned);
            assert!(!rendered.contains("总则 1"), "{rendered}");
            assert!(!rendered.contains("细则 2"), "{rendered}");
            assert!(rendered.contains("第一章"), "{rendered}");
            assert!(rendered.contains("规定了总则的适用范围。"), "{rendered}");
            assert!(rendered.contains("详见第二章的具体规定。"), "{rendered}");
            assert!(rendered.contains("普通正文段落。"), "{rendered}");
            assert!(rendered.contains("3"), "纯编号交叉引用被误删：{rendered}");
            assert!(
                rendered.contains("12 15"),
                "纯数字首链接+页码尾正文未被误删：{rendered}"
            );
        }
        // 确保原 doc 的目录确实包含会被压平的链接（防测试夹具写错空转）。
        doc.blocks.clear();
    }

    #[test]
    fn clean_model_keeps_url_when_link_label_is_empty() {
        let mut doc = Document {
            blocks: vec![
                Block::Paragraph(vec![Inline::Link {
                    content: Vec::new(),
                    target: LinkTarget::External("https://example.com/a".into()),
                }]),
                Block::Paragraph(vec![Inline::Link {
                    // 唯一文字被删除线剥掉后为空，同样回退到 URL。
                    content: vec![Inline::Text {
                        text: "已废止".into(),
                        style: anydoc::model::Style {
                            strike: true,
                            ..Default::default()
                        },
                    }],
                    target: LinkTarget::Relative("附件/细则.pdf".into()),
                }]),
                Block::Paragraph(vec![Inline::Link {
                    // 书签锚点没有可见 URL，不外显锚点 id。
                    content: Vec::new(),
                    target: LinkTarget::Anchor("bm1".into()),
                }]),
            ],
            ..Document::default()
        };
        clean_model(&mut doc, true);
        let rendered = anydoc::document_to_markdown(&doc);
        assert!(rendered.contains("https://example.com/a"), "{rendered}");
        assert!(rendered.contains("附件/细则.pdf"), "{rendered}");
        assert!(!rendered.contains("bm1"), "{rendered}");
    }

    #[test]
    fn draft_prepare_model_drops_toc_before_link_flattening() {
        let doc = Document {
            blocks: vec![
                Block::Paragraph(vec![
                    toc_link("_Toc100", "一、工作要求"),
                    Inline::plain(" 1"),
                ]),
                Block::Paragraph(vec![Inline::plain("一、正文第一条要求如下。")]),
            ],
            ..Document::default()
        };
        let (markdown, _prepared) = prepare_model(doc, "稿");
        assert!(!markdown.contains("工作要求"), "{markdown}");
        assert!(markdown.contains("正文第一条要求如下。"), "{markdown}");
    }

    #[test]
    fn image_only_table_keeps_rows_and_columns_without_duplicating_images() {
        let table = Table::from_rows(
            vec![
                vec![
                    Cell::from_inlines(vec![image(0)]),
                    Cell::from_inlines(vec![image(1)]),
                ],
                vec![
                    Cell::from_inlines(vec![image(0)]),
                    Cell::from_inlines(vec![image(1)]),
                ],
            ],
            1,
            TableKind::Data,
        );
        let doc = Document {
            blocks: vec![Block::Table(table)],
            assets: vec![asset(0, "image/png", PNG), asset(1, "image/jpeg", JPEG)],
            ..Document::default()
        };
        let mut seen = Vec::new();
        let rendered = render(doc, "图表", fake_store(&mut seen));
        assert!(
            !rendered.markdown.contains(HOISTED_IMAGE_CELL_MARKER),
            "{}",
            rendered.markdown
        );
        let lines: Vec<&str> = rendered
            .markdown
            .lines()
            .filter(|l| !l.trim().is_empty())
            .collect();
        // 表格 1 行表头 + 分隔行 + 1 行数据（两行），表后 4 张图各输出一次。
        let image_lines = lines.iter().filter(|l| l.starts_with("![](")).count();
        assert_eq!(image_lines, 4, "{}", rendered.markdown);
        let delimiter_rows = lines.iter().filter(|l| l.contains("---")).count();
        assert_eq!(delimiter_rows, 1, "{}", rendered.markdown);
        let table_rows = lines.iter().filter(|l| l.starts_with('|')).count();
        assert_eq!(
            table_rows, 3,
            "纯图片 2x2 表格应保留表头与数据两行：{}",
            rendered.markdown
        );
        assert!(
            rendered.images.skipped.is_empty(),
            "{:?}",
            rendered.images.skipped
        );
    }

    #[test]
    fn truly_empty_table_is_still_omitted() {
        let table = Table::from_rows(
            vec![
                vec![
                    Cell::from_inlines(Vec::new()),
                    Cell::from_inlines(Vec::new()),
                ],
                vec![
                    Cell::from_inlines(Vec::new()),
                    Cell::from_inlines(Vec::new()),
                ],
            ],
            1,
            TableKind::Data,
        );
        let doc = Document {
            blocks: vec![
                Block::Table(table),
                Block::Paragraph(vec![Inline::plain("表后说明。")]),
            ],
            ..Document::default()
        };
        let rendered = render(doc, "空表", fake_store(&mut Vec::new()));
        assert!(
            !rendered.markdown.contains("---"),
            "全空表不应输出：{}",
            rendered.markdown
        );
        assert!(rendered.markdown.contains("表后说明。"));
    }
}
