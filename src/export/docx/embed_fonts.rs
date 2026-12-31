//! DOCX 内嵌圈号 / 括号数字子集字体。
//!
//! 随包中文字体补齐了 11–99 圈号与 21–99 单字符括号数字，但 Word 不会使用应用
//! 私有的 runtime 字体；私用区字形更是任何系统字体都没有。这里在打包 DOCX 后把
//! 文档里出现的内嵌编号字符所在 run 切到独立子集字体（`GW Enclosed ...`），并把
//! 实际用到的子集按 OOXML 约定（obfuscated font）嵌入文档，保证 Word 端与预览、
//! PDF 使用同一套字形。

use anyhow::{Context, Result};
use docx_rs::XMLDocx;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read, Write};

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct EnclosedFont {
    file: &'static str,
    family: &'static str,
    guid: &'static str,
}

const FANGSONG: EnclosedFont = EnclosedFont {
    file: "GWEnclosedFangSong.ttf",
    family: "GW Enclosed FangSong",
    guid: "{2E8B5D10-6A4C-4F7E-9D31-0B5A7C9E1F01}",
};
const KAI: EnclosedFont = EnclosedFont {
    file: "GWEnclosedKai.ttf",
    family: "GW Enclosed Kai",
    guid: "{3F9C6E21-7B5D-4A8F-8E42-1C6B8D0F2A12}",
};
const HEI: EnclosedFont = EnclosedFont {
    file: "GWEnclosedHei.ttf",
    family: "GW Enclosed Hei",
    guid: "{4A0D7F32-8C6E-4B9A-9F53-2D7C9E1A3B23}",
};
const SONG: EnclosedFont = EnclosedFont {
    file: "GWEnclosedSong.ttf",
    family: "GW Enclosed Song",
    guid: "{5B1E8043-9D7F-4CA1-8A64-3E8D0F2B4C34}",
};
const XIAOBIAOSONG: EnclosedFont = EnclosedFont {
    file: "GWEnclosedXiaoBiaoSong.ttf",
    family: "GW Enclosed XiaoBiaoSong",
    guid: "{6C2F9143-AE80-4DB2-9B75-4F9E1A3C5D45}",
};

fn font_for_base(base: &str) -> &'static EnclosedFont {
    match base.trim() {
        "仿宋_GB2312" | "仿宋" | "FangSong_GB2312" | "FangSong" | "GWFangSong" | "GW FangSong"
        | "FZFangSong-Z02" => &FANGSONG,
        "楷体_GB2312" | "楷体" | "KaiTi_GB2312" | "KaiTi" | "GWKai" | "GW Kai" | "FZKai-Z03"
        | "FZKai" => &KAI,
        "黑体" | "SimHei" | "FZHei-B01" | "FZHei" | "方正黑体" | "方正黑体_GBK" => &HEI,
        "宋体" | "SimSun" | "FZShuSong-Z01" | "FZShuSong" | "方正书宋" | "方正书宋_GBK" => {
            &SONG
        }
        "方正小标宋简体"
        | "FZXiaoBiaoSong-B05"
        | "FZXiaoBiaoSong-B05S"
        | "XiaoBiaoSong"
        | "方正小标宋"
        | "方正小标宋_GBK" => &XIAOBIAOSONG,
        _ => &FANGSONG,
    }
}

/// 打包 Docx 并在需要时嵌入圈号 / 括号数字子集字体。
pub(crate) fn pack(xml: XMLDocx) -> Result<Vec<u8>> {
    let mut cursor = Cursor::new(Vec::new());
    xml.pack(&mut cursor).context("生成 DOCX 包失败")?;
    let embedded = embed_enclosed_fonts(cursor.into_inner())?;
    rewrite_hyphenation_parts(embedded)
}

fn embed_enclosed_fonts(source: Vec<u8>) -> Result<Vec<u8>> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(source.clone())).context("读取 DOCX 包失败")?;
    let mut entries: Vec<(String, Vec<u8>)> = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).context("读取 DOCX 成员失败")?;
        let name = entry.name()?.to_string();
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .context("读取 DOCX 成员失败")?;
        entries.push((name, bytes));
    }
    let Some(document_index) = entries
        .iter()
        .position(|(name, _)| name == "word/document.xml")
    else {
        return Ok(source);
    };
    let document = String::from_utf8(entries[document_index].1.clone())
        .context("word/document.xml 不是 UTF-8")?;
    let (document, used) = split_enclosed_runs(&document);
    if used.is_empty() {
        return Ok(source);
    }

    // 老版 runtime 可能还没生成子集字体：不写入失效字体名。
    let Some(font_dir) = crate::portable_runtime::find_font_dir() else {
        return Ok(source);
    };
    let mut embedded = BTreeMap::new();
    for font in &used {
        let path = font_dir.join(font.file);
        let Ok(bytes) = std::fs::read(&path) else {
            return Ok(source);
        };
        embedded.insert(font.family.to_owned(), (font, bytes));
    }

    let mut replacements: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    replacements.insert("word/document.xml".to_owned(), document.into_bytes());

    // fontTable：注册嵌入字体（rId 与后面的 fontTable.xml.rels 对应）。
    let mut font_table = entries
        .iter()
        .find(|(name, _)| name == "word/fontTable.xml")
        .map(|(_, bytes)| String::from_utf8(bytes.clone()).context("word/fontTable.xml 不是 UTF-8"))
        .transpose()?
        .unwrap_or_else(|| {
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:fonts xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"></w:fonts>".to_owned()
        });
    let existing_rels = entries
        .iter()
        .find(|(name, _)| name == "word/_rels/fontTable.xml.rels")
        .map(|(_, bytes)| String::from_utf8(bytes.clone()).context("fontTable.xml.rels 不是 UTF-8"))
        .transpose()?;
    let first_rel = existing_rels
        .as_deref()
        .map(max_relationship_id)
        .unwrap_or(0)
        + 1;
    let mut font_table_xml = String::new();
    let mut rels = existing_rels.unwrap_or_else(|| {
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"></Relationships>".to_owned()
    });
    let mut new_font_parts = Vec::new();
    for (offset, (family, (font, bytes))) in embedded.iter().enumerate() {
        let rel_id = format!("rId{}", first_rel + offset);
        let part = format!("word/fonts/{}", font.file.replace(".ttf", ".odttf"));
        let obfuscated = obfuscate_font(bytes, font.guid)?;
        new_font_parts.push((part.clone(), obfuscated));
        font_table_xml.push_str(&format!(
            "<w:font w:name=\"{family}\"><w:charset w:val=\"86\" /><w:family w:val=\"auto\" /><w:pitch w:val=\"variable\" /><w:embedRegular r:id=\"{rel_id}\" w:fontKey=\"{}\" w:subsetted=\"true\" /></w:font>",
            font.guid
        ));
        rels = insert_before(
            &rels,
            "</Relationships>",
            &format!(
                "<Relationship Id=\"{rel_id}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/font\" Target=\"fonts/{}\" />",
                font.file.replace(".ttf", ".odttf")
            ),
        );
    }
    font_table = insert_before(&font_table, "</w:fonts>", &font_table_xml);
    replacements.insert("word/fontTable.xml".to_owned(), font_table.into_bytes());
    replacements.insert(
        "word/_rels/fontTable.xml.rels".to_owned(),
        rels.into_bytes(),
    );
    for (part, bytes) in new_font_parts {
        replacements.insert(part, bytes);
    }

    // settings.xml：打开「嵌入 TrueType 字体」与自动断词。
    if let Some((_, bytes)) = entries.iter().find(|(name, _)| name == "word/settings.xml") {
        let settings = String::from_utf8(bytes.clone()).context("word/settings.xml 不是 UTF-8")?;
        let settings = patch_settings_xml(&settings, true);
        replacements.insert("word/settings.xml".to_owned(), settings.into_bytes());
    }

    // [Content_Types].xml：为新增的 odttf 字体部件登记内容类型。
    if let Some((_, bytes)) = entries
        .iter()
        .find(|(name, _)| name == "[Content_Types].xml")
    {
        let mut types = String::from_utf8(bytes.clone()).context("Content_Types.xml 不是 UTF-8")?;
        for (font, _) in embedded.values() {
            let part = format!("/word/fonts/{}", font.file.replace(".ttf", ".odttf"));
            if !types.contains(&format!("PartName=\"{part}\"")) {
                types = insert_before(
                    &types,
                    "</Types>",
                    &format!(
                        "<Override PartName=\"{part}\" ContentType=\"application/vnd.openxmlformats-officedocument.obfuscatedFont\" />"
                    ),
                );
            }
        }
        replacements.insert("[Content_Types].xml".to_owned(), types.into_bytes());
    }

    let output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut output = output;
    for (name, bytes) in entries {
        if name == "word/_rels/fontTable.xml.rels" || replacements.contains_key(&name) {
            continue;
        }
        output.start_file(name, options)?;
        output.write_all(&bytes)?;
    }
    for (name, bytes) in &replacements {
        if name == "word/_rels/fontTable.xml.rels" || !name.starts_with("word/fonts/") {
            output.start_file(name.as_str(), options)?;
            output.write_all(bytes)?;
        }
    }
    for (name, bytes) in &replacements {
        if name.starts_with("word/fonts/") {
            output.start_file(name.as_str(), options)?;
            output.write_all(bytes)?;
        }
    }
    Ok(output.finish()?.into_inner())
}

/// 打开 Word 的自动断词，并把断词区设成 0，让窄表格格子里也能按连字符断词。
/// 嵌入字体不是每次都需要，所以单独的设置修补也要能写回包。
fn patch_settings_xml(settings: &str, embed_fonts: bool) -> String {
    let mut out = if embed_fonts && !settings.contains("w:embedTrueTypeFonts") {
        insert_before(settings, "</w:settings>", "<w:embedTrueTypeFonts />")
    } else {
        settings.to_string()
    };
    let mut additions = String::new();
    if !out.contains("w:autoHyphenation") {
        additions.push_str("<w:autoHyphenation />");
    }
    if !out.contains("w:hyphenationZone") {
        additions.push_str("<w:hyphenationZone w:val=\"0\" />");
    }
    if !additions.is_empty() {
        let at = out.find("<w:compat").unwrap_or(out.len());
        out.insert_str(at, &additions);
    }
    out
}

/// Word 的软连字符用 OOXML 的 `<w:softHyphen />` 元素表示；直接把 U+00AD
/// 写进 `<w:t>` 在部分办公软件里会显示成可见连字符。这里把 run 文本里的
/// U+00AD 拆成文本片段与 `<w:softHyphen />` 元素。
fn expand_soft_hyphens(document: &str) -> String {
    if !document.contains('\u{00AD}') {
        return document.to_string();
    }
    static TEXT: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let text_re = TEXT
        .get_or_init(|| Regex::new(r#"<w:t([^>]*)>([^<]*\u{00AD}[^<]*)</w:t>"#).expect("文本正则"));
    text_re
        .replace_all(document, |caps: &regex::Captures<'_>| {
            let attrs = caps.get(1).map_or("", |m| m.as_str());
            let text = caps.get(2).map_or("", |m| m.as_str());
            let mut out = String::new();
            for (index, piece) in text.split('\u{00AD}').enumerate() {
                if index > 0 {
                    out.push_str("<w:softHyphen />");
                }
                if !piece.is_empty() {
                    out.push_str(&format!("<w:t{attrs}>{piece}</w:t>"));
                }
            }
            out
        })
        .into_owned()
}

/// 在默认文字属性里补英文语言，Word 才会对英文词使用英语断词词典。
fn ensure_latin_language(styles: &str) -> String {
    if styles.contains("<w:lang") {
        return styles.to_string();
    }
    let lang = r#"<w:lang w:val="en-US" w:eastAsia="zh-CN" />"#;
    let replaced = styles.replacen(
        "<w:rPrDefault><w:rPr />",
        &format!("<w:rPrDefault><w:rPr>{lang}</w:rPr>"),
        1,
    );
    if replaced != styles {
        return replaced;
    }
    styles.replacen(
        "<w:rPrDefault><w:rPr>",
        &format!("<w:rPrDefault><w:rPr>{lang}"),
        1,
    )
}

/// 统一在打包后改写若干部件：
/// - `word/document.xml`：软连字符 U+00AD 换成 `<w:softHyphen />`；
/// - `word/settings.xml`：打开自动断词、断词区设为 0；
/// - `word/styles.xml`：默认西文语言设为 en-US，供 Word 选英语断词词典。
fn rewrite_hyphenation_parts(source: Vec<u8>) -> Result<Vec<u8>> {
    let original = source.clone();
    let mut archive = zip::ZipArchive::new(Cursor::new(source)).context("读取 DOCX 读取失败")?;
    let mut entries: Vec<(String, Vec<u8>)> = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).context("读取 DOCX 成员失败")?;
        let name = entry.name()?.to_string();
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .context("读取 DOCX 成员失败")?;
        entries.push((name, bytes));
    }
    let mut changed = false;
    for (name, bytes) in &mut entries {
        match name.as_str() {
            "word/document.xml" => {
                let xml =
                    String::from_utf8(bytes.clone()).context("word/document.xml 不是 UTF-8")?;
                let updated = expand_soft_hyphens(&xml);
                if updated != xml {
                    *bytes = updated.into_bytes();
                    changed = true;
                }
            }
            "word/settings.xml" => {
                let xml =
                    String::from_utf8(bytes.clone()).context("word/settings.xml 不是 UTF-8")?;
                let updated = patch_settings_xml(&xml, false);
                if updated != xml {
                    *bytes = updated.into_bytes();
                    changed = true;
                }
            }
            "word/styles.xml" => {
                let xml = String::from_utf8(bytes.clone()).context("word/styles.xml 不是 UTF-8")?;
                let updated = ensure_latin_language(&xml);
                if updated != xml {
                    *bytes = updated.into_bytes();
                    changed = true;
                }
            }
            _ => {}
        }
    }
    if !changed {
        return Ok(original);
    }
    let output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut output = output;
    for (name, bytes) in entries {
        output.start_file(name.as_str(), options)?;
        output.write_all(&bytes)?;
    }
    Ok(output.finish()?.into_inner())
}

fn insert_before(xml: &str, marker: &str, insert: &str) -> String {
    match xml.rfind(marker) {
        Some(at) => format!("{}{}{}", &xml[..at], insert, &xml[at..]),
        None => format!("{xml}{insert}"),
    }
}

fn max_relationship_id(rels: &str) -> usize {
    static ID: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    ID.get_or_init(|| Regex::new(r#"Id=\"rId(\d+)\""#).expect("关系 ID 正则"))
        .captures_iter(rels)
        .filter_map(|caps| caps.get(1)?.as_str().parse::<usize>().ok())
        .max()
        .unwrap_or(0)
}

fn attr_value(element: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let rest = element.split_once(&needle)?.1;
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

fn base_font_of_rpr(rpr: &str) -> Option<String> {
    let start = rpr.find("<w:rFonts")?;
    let tail = &rpr[start..];
    let end = tail.find(">")?;
    let element = &tail[..=end];
    attr_value(element, "w:eastAsia")
        .or_else(|| attr_value(element, "w:ascii"))
        .or_else(|| attr_value(element, "w:hAnsi"))
        .or_else(|| attr_value(element, "w:cs"))
}

fn enclosed_rpr(rpr: &str, family: &str) -> String {
    let fonts = format!(
        "<w:rFonts w:ascii=\"{family}\" w:hAnsi=\"{family}\" w:eastAsia=\"{family}\" w:cs=\"{family}\" />"
    );
    if rpr.is_empty() || rpr.trim_end().ends_with("/>") {
        return format!("<w:rPr>{fonts}</w:rPr>");
    }
    if let Some(start) = rpr.find("<w:rFonts") {
        let tail = &rpr[start..];
        if let Some(end) = tail.find("/>") {
            let end = start + end + 2;
            return format!("{}{fonts}{}", &rpr[..start], &rpr[end..]);
        }
        if let Some(end) = tail.find("</w:rFonts>") {
            let end = start + end + "</w:rFonts>".len();
            return format!("{}{fonts}{}", &rpr[..start], &rpr[end..]);
        }
    }
    if let Some(open) = rpr.find('>') {
        return format!("{}{fonts}{}", &rpr[..=open], &rpr[open + 1..]);
    }
    format!("<w:rPr>{fonts}</w:rPr>")
}

fn split_enclosed_runs(document: &str) -> (String, BTreeSet<&'static EnclosedFont>) {
    static RUN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static RPR: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static TEXT: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let run_re =
        RUN.get_or_init(|| Regex::new(r#"(?s)<w:r(?: [^>]*)?>(.*?)</w:r>"#).expect("run 正则"));
    let rpr_re = RPR.get_or_init(|| {
        Regex::new(r#"(?s)^(<w:rPr(?: [^>]*)?(?:/>|>.*?</w:rPr>))"#).expect("rPr 正则")
    });
    let text_re = TEXT.get_or_init(|| {
        Regex::new(r#"(?s)^\s*<w:t(?: [^>]*)?>(.*?)</w:t>\s*$"#).expect("文本正则")
    });
    let mut used: BTreeSet<&'static EnclosedFont> = BTreeSet::new();
    let mut output = String::with_capacity(document.len() + 256);
    let mut last = 0;
    for caps in run_re.captures_iter(document) {
        let whole = caps.get(0).expect("run 匹配");
        let inner = caps.get(1).expect("run 内容").as_str();
        let (rpr, rest) = if let Some(rpr_caps) = rpr_re.captures(inner) {
            let m = rpr_caps.get(1).expect("rPr 匹配");
            (m.as_str().to_owned(), &inner[m.end()..])
        } else {
            (String::new(), inner)
        };
        let Some(text_caps) = text_re.captures(rest) else {
            continue;
        };
        let text = text_caps.get(1).expect("文本内容").as_str();
        if !text.chars().any(crate::circled_number::needs_embedded_font) {
            continue;
        }
        let Some(base) = base_font_of_rpr(&rpr) else {
            continue;
        };
        let font = font_for_base(&base);
        let mut segments: Vec<(bool, String)> = Vec::new();
        for ch in text.chars() {
            let enclosed = crate::circled_number::needs_embedded_font(ch);
            if let Some((last_enclosed, last_text)) = segments.last_mut()
                && *last_enclosed == enclosed
            {
                last_text.push(ch);
            } else {
                segments.push((enclosed, ch.to_string()));
            }
        }
        let plain_rpr = if rpr.is_empty() {
            "<w:rPr />".to_owned()
        } else {
            rpr.clone()
        };
        let font_rpr = enclosed_rpr(&rpr, font.family);
        let mut rebuilt = String::new();
        for (enclosed, segment) in segments {
            if enclosed {
                used.insert(font);
            }
            let properties = if enclosed { &font_rpr } else { &plain_rpr };
            rebuilt.push_str(&format!(
                "<w:r>{properties}<w:t xml:space=\"preserve\">{segment}</w:t></w:r>"
            ));
        }
        output.push_str(&document[last..whole.start()]);
        output.push_str(&rebuilt);
        last = whole.end();
    }
    if used.is_empty() {
        return (document.to_string(), used);
    }
    output.push_str(&document[last..]);
    (output, used)
}

/// 生成 OOXML 的 fontKey 密钥（Microsoft GUID 字节序：前三个字段小端）。
fn guid_key_bytes(guid: &str) -> Result<[u8; 16]> {
    let hex: String = guid
        .trim_matches(|c| c == '{' || c == '}')
        .chars()
        .filter(|c| *c != '-')
        .collect();
    anyhow::ensure!(hex.len() == 32, "非法字体 GUID：{guid}");
    let mut raw = [0u8; 16];
    for (index, byte) in raw.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16)
            .with_context(|| format!("非法字体 GUID：{guid}"))?;
    }
    // ECMA-376 / MS-OI29500 §2.8.1：把 GUID 十六进制字节序整体反转作为密钥。
    let mut key = raw;
    key.reverse();
    Ok(key)
}

fn obfuscate_font(bytes: &[u8], guid: &str) -> Result<Vec<u8>> {
    anyhow::ensure!(bytes.len() >= 32, "字体文件过小：{guid}");
    let key = guid_key_bytes(guid)?;
    let mut out = bytes.to_vec();
    for index in 0..32 {
        out[index] ^= key[index % 16];
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_enclosed_characters_into_embedded_font_runs() {
        let xml = "<w:body><w:p><w:r><w:rPr><w:rFonts w:ascii=\"仿宋_GB2312\" w:hAnsi=\"仿宋_GB2312\" w:eastAsia=\"仿宋_GB2312\" w:cs=\"仿宋_GB2312\" /><w:sz w:val=\"32\" /></w:rPr><w:t xml:space=\"preserve\">要求：①甲㊿乙\u{E940}丙</w:t></w:r></w:p></w:body>";
        let (out, used) = split_enclosed_runs(xml);
        assert!(out.contains("w:eastAsia=\"GW Enclosed FangSong\""));
        assert!(out.contains(">㊿</w:t>"));
        assert!(out.contains(">\u{E940}</w:t>"));
        assert!(out.contains("w:val=\"32\""), "原 run 属性保留");
        assert_eq!(used.len(), 1);
        assert!(
            out.contains("w:eastAsia=\"仿宋_GB2312\""),
            "原有 ① 与普通文字仍保留原字体：{out}"
        );
        // 原有圈号 ① 不切字体，只有扩展编号片段换子集字体。
        assert!(out.contains(">要求：①甲</w:t>"));
        assert!(out.contains(">乙</w:t>"));
        assert!(out.contains(">丙</w:t>"));
    }

    #[test]
    fn guid_key_matches_ooxml_byte_order() {
        let key = guid_key_bytes("{001B70DC-AA60-4AD5-90EC-18A0948E1EAE}").unwrap();
        assert_eq!(
            key,
            [
                0xAE, 0x1E, 0x8E, 0x94, 0xA0, 0x18, 0xEC, 0x90, 0xD5, 0x4A, 0x60, 0xAA, 0xDC, 0x70,
                0x1B, 0x00
            ]
        );
    }

    #[test]
    fn obfuscation_round_trips() {
        let data: Vec<u8> = (0..64u8).collect();
        let obfuscated = obfuscate_font(&data, FANGSONG.guid).unwrap();
        assert_ne!(obfuscated, data);
        let mut restored = obfuscated;
        let key = guid_key_bytes(FANGSONG.guid).unwrap();
        for index in 0..32 {
            restored[index] ^= key[index % 16];
        }
        assert_eq!(restored, data);
    }

    #[test]
    fn embeds_fonts_only_when_enclosed_characters_exist() {
        if !crate::portable_runtime::enclosed_fonts_available() {
            return;
        }
        use docx_rs::*;
        let doc = Docx::new().add_paragraph(
            Paragraph::new().add_run(
                Run::new()
                    .add_text("普通正文")
                    .fonts(crate::export::docx::chinese_fonts("仿宋_GB2312")),
            ),
        );
        let plain = pack(doc.build()).unwrap();
        let mut archive = zip::ZipArchive::new(Cursor::new(plain)).unwrap();
        assert!(
            archive
                .by_name("word/fonts/GWEnclosedFangSong.odttf")
                .is_err()
        );

        let doc = Docx::new().add_paragraph(
            Paragraph::new().add_run(
                Run::new()
                    .add_text("要求：㊿")
                    .fonts(crate::export::docx::chinese_fonts("仿宋_GB2312")),
            ),
        );
        let bytes = pack(doc.build()).unwrap();
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut font = Vec::new();
        archive
            .by_name("word/fonts/GWEnclosedFangSong.odttf")
            .unwrap()
            .read_to_end(&mut font)
            .unwrap();
        assert!(font.len() > 32);
        assert_ne!(&font[..4], b"\0\x01\0\0", "嵌入字体须已混淆");
        let key = guid_key_bytes(FANGSONG.guid).unwrap();
        for index in 0..32 {
            font[index] ^= key[index % 16];
        }
        assert_eq!(&font[..4], b"\0\x01\0\0", "按 fontKey 反混淆后应是合法 TTF");
        let mut types = String::new();
        archive
            .by_name("[Content_Types].xml")
            .unwrap()
            .read_to_string(&mut types)
            .unwrap();
        assert!(types.contains("obfuscatedFont"));
        let mut rels = String::new();
        archive
            .by_name("word/_rels/fontTable.xml.rels")
            .unwrap()
            .read_to_string(&mut rels)
            .unwrap();
        assert!(rels.contains("relationships/font"));
        let mut table = String::new();
        archive
            .by_name("word/fontTable.xml")
            .unwrap()
            .read_to_string(&mut table)
            .unwrap();
        assert!(table.contains("GW Enclosed FangSong") && table.contains("embedRegular"));
        let mut settings = String::new();
        archive
            .by_name("word/settings.xml")
            .unwrap()
            .read_to_string(&mut settings)
            .unwrap();
        assert!(settings.contains("embedTrueTypeFonts"));
    }
}
