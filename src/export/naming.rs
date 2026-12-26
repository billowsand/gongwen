//! 对外成品命名：固定目录、两种纸面状态、42 字符、中间省略。
use super::clean_filename as safe_filename;
use crate::models::{DraftInput, LetterVersion, TemplateKind};
use crate::platform::doc::{DocNumber, UnitCodes};
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(super) const MAX_EXPORT_FILENAME_CHARS: usize = 42;
pub(super) const EXPORT_FILE_SUFFIXES: [&str; 8] = [
    "-源码包.zip",
    ".docx",
    ".pdf",
    ".份号清单.txt",
    "-Typst包.zip",
    "_签收记录单.docx",
    "_签收记录单.pdf",
    super::vocabulary::FILE_SUFFIX,
];

pub(super) fn shorten(value: &str, budget: usize) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() <= budget {
        return value.into();
    }
    if budget == 0 {
        return String::new();
    }
    let left = budget / 2;
    let right = budget - left - 1;
    format!(
        "{}…{}",
        chars[..left].iter().collect::<String>(),
        chars[chars.len() - right..].iter().collect::<String>()
    )
}

fn version(input: &DraftInput) -> &'static str {
    match input.kind {
        TemplateKind::PlainDocument | TemplateKind::PhoneRecord | TemplateKind::ResearchReport => {
            ""
        }
        _ => match input.profile.letter_version {
            LetterVersion::Preview => "-签字版",
            LetterVersion::Formal => "-盖章版",
        },
    }
}

fn prefix(input: &DraftInput, numbered: bool) -> String {
    let kind = match input.kind {
        TemplateKind::RedHeadApproval => "红头呈批件",
        TemplateKind::WhitePaper => "白头件",
        _ => input.kind.label(),
    };
    if matches!(
        input.kind,
        TemplateKind::OfficialLetter | TemplateKind::RedHeadApproval | TemplateKind::MeetingMinutes
    ) {
        let code = input.profile.department_code.trim();
        let serial = input.profile.document_number.trim();
        let number = if numbered && !serial.is_empty() {
            DocNumber::from_draft(input, &UnitCodes::default())
                .map(|number| number.display())
                .unwrap_or_default()
        } else {
            code.to_string()
        };
        if !number.is_empty() {
            return format!("{kind}-{}-", safe_filename(&number));
        }
    }
    format!("{kind}-")
}

pub(crate) fn document_stem_prefix(input: &DraftInput, title: &str) -> String {
    let before = prefix(input, false);
    let budget = MAX_EXPORT_FILENAME_CHARS.saturating_sub(before.chars().count());
    // 极长机关代字由文件名校验给出明确错误；目录也始终遵守长度上限。
    shorten(
        &format!("{before}{}", shorten(&safe_filename(title), budget)),
        MAX_EXPORT_FILENAME_CHARS,
    )
}

pub(super) fn export_file_stem(
    input: &DraftInput,
    title: &str,
    _version_name: Option<&str>,
    _unique: &str,
) -> Result<String> {
    let before = prefix(input, input.profile.letter_version == LetterVersion::Formal);
    let tail = version(input);
    let reserved = EXPORT_FILE_SUFFIXES
        .iter()
        .map(|s| s.chars().count())
        .max()
        .unwrap();
    let fixed = before.chars().count() + tail.chars().count() + reserved;
    anyhow::ensure!(
        fixed + 3 <= MAX_EXPORT_FILENAME_CHARS,
        "文类、机关代字或文号过长，无法在 42 字符内保留标题首尾，请缩短机关代字或文号"
    );
    Ok(format!(
        "{before}{}{tail}",
        shorten(&safe_filename(title), MAX_EXPORT_FILENAME_CHARS - fixed)
    ))
}

const TRANSMIT_FILE_PREFIX: &str = "传发任务单-";

/// 是否为签收记录单成品（`<主干名>_签收记录单.docx` / `<主干名>_签收记录单.pdf`）。
pub(crate) fn is_receipt_file_name(name: &str) -> bool {
    name.ends_with("_签收记录单.docx") || name.ends_with("_签收记录单.pdf")
}

/// 是否为传发任务单成品（`传发任务单-<单位>.pdf`）。
pub(crate) fn is_transmit_file_name(name: &str) -> bool {
    name.starts_with(TRANSMIT_FILE_PREFIX) && name.ends_with(".pdf")
}

/// 两类随行单据的总判据：识别主成品时排除它们，归集随行件时只收它们。
/// 不用 `contains` 宽松子串，免得标题里带「传发任务单-」或「_签收记录单.」的正文被误伤。
pub(crate) fn is_supporting_form_file_name(name: &str) -> bool {
    is_receipt_file_name(name) || is_transmit_file_name(name)
}

pub(super) fn transmit_file_name(unit: &str) -> String {
    format!(
        "{TRANSMIT_FILE_PREFIX}{}.pdf",
        shorten(
            &safe_filename(unit),
            MAX_EXPORT_FILENAME_CHARS - TRANSMIT_FILE_PREFIX.chars().count() - 4
        )
    )
}

// 只清理本程序登记过的同一纸面状态的旧名字，保留另一状态和用户自行放入的文件。
// 文件名限制为单个路径组件，不能从清单逃逸到目录之外。
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Outputs {
    stem: String,
    files: Vec<String>,
}

pub(super) fn record_outputs(
    dir: &Path,
    input: &DraftInput,
    stem: &str,
    files: &[PathBuf],
    receipt: bool,
    complete: bool,
) -> Result<()> {
    let path = dir.join(".gongwen-exports.json");
    let mut entries: BTreeMap<String, Outputs> = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).context("导出文件清单损坏，未清理旧成品")?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
        Err(error) => return Err(error.into()),
    };
    let mut names: Vec<String> = files
        .iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .filter(|n| n.starts_with(stem))
        .collect();
    let roster = format!("{stem}.份号清单.txt");
    if dir.join(&roster).is_file() {
        names.push(roster);
    }
    update_slot(
        dir,
        entries.entry(version(input).into()).or_default(),
        stem,
        names,
        false,
        complete,
    )?;
    if receipt {
        let names = files
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .filter(|n| n.starts_with(TRANSMIT_FILE_PREFIX))
            .collect();
        update_slot(
            dir,
            entries.entry("传发任务单".into()).or_default(),
            "传发任务单",
            names,
            true,
            complete,
        )?;
    }
    crate::storage::atomic_write(&path, |file| {
        serde_json::to_writer(file, &entries)?;
        Ok(())
    })
}

fn update_slot(
    dir: &Path,
    current: &mut Outputs,
    stem: &str,
    names: Vec<String>,
    replace: bool,
    complete: bool,
) -> Result<()> {
    if complete && (replace || current.stem != stem) {
        for old in &current.files {
            if !names.contains(old)
                && Path::new(old).components().count() == 1
                && !old.starts_with('.')
            {
                let path = dir.join(old);
                match std::fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => {
                        return Err(e)
                            .with_context(|| format!("无法清理旧导出文件：{}", path.display()));
                    }
                }
            }
        }
        current.files.clear();
    }
    if complete {
        current.stem = stem.into();
    } else {
        // 部分成功的名字也登记，下一次完整成功后统一收掉残留。
        current.stem.clear();
    }
    for name in names {
        if !current.files.contains(&name) {
            current.files.push(name);
        }
    }
    Ok(())
}

/// 加密导出把某个成品换成新文件名（如 `.zip` / `.txt` → `.7z`）时，上一次明文
/// 导出留下的同名旧文件要一起删掉。只处理清单里登记过、确属本程序产物的名字，
/// 不碰用户自己的文件。
pub(super) fn remove_replaced_plaintext(
    dir: &Path,
    final_paths: &std::collections::HashMap<PathBuf, PathBuf>,
) -> Result<()> {
    let path = dir.join(".gongwen-exports.json");
    let Ok(bytes) = std::fs::read(&path) else {
        return Ok(());
    };
    let mut entries: BTreeMap<String, Outputs> =
        serde_json::from_slice(&bytes).context("导出文件清单损坏，未清理旧成品")?;
    let mut changed = false;
    for (logical_path, final_path) in final_paths {
        if logical_path.file_name() == final_path.file_name() {
            continue;
        }
        let Some(name) = logical_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            continue;
        };
        let mut tracked = false;
        for slot in entries.values_mut() {
            if let Some(index) = slot.files.iter().position(|old| old == &name) {
                slot.files.remove(index);
                tracked = true;
                changed = true;
            }
        }
        if tracked {
            let old = dir.join(&name);
            match std::fs::remove_file(&old) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("无法清理旧导出文件：{}", old.display()));
                }
            }
        }
    }
    if changed {
        crate::storage::atomic_write(&path, |file| {
            serde_json::to_writer(file, &entries)?;
            Ok(())
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supporting_form_file_name_matches_canonical_patterns_only() {
        assert!(is_supporting_form_file_name(
            "某函〔2026〕1号-标题_签收记录单.pdf"
        ));
        assert!(is_supporting_form_file_name("某函-标题_签收记录单.docx"));
        assert!(is_supporting_form_file_name("传发任务单-某某单位.pdf"));

        assert!(!is_supporting_form_file_name("传发任务单-某某单位.docx"));
        assert!(!is_supporting_form_file_name(
            "关于规范传发任务单-流程的通知-签字版.pdf"
        ));
        assert!(!is_supporting_form_file_name(
            "附件_签收记录单.样式说明.pdf"
        ));
    }

    #[test]
    fn minutes_filename_prefix_matches_letter_and_approval_rule() {
        let mut input = DraftInput {
            kind: TemplateKind::MeetingMinutes,
            ..Default::default()
        };
        input.profile.department_code = "某纪".into();
        input.profile.document_number = "12".into();
        input.date = "2026年11月6日".into();
        input.profile.letter_version = LetterVersion::Preview;
        let dir = document_stem_prefix(&input, "例会纪要");
        assert_eq!(dir, "会议纪要-某纪-例会纪要");
        assert_eq!(
            export_file_stem(&input, "例会纪要", None, "").unwrap(),
            "会议纪要-某纪-例会纪要-签字版"
        );
        input.profile.letter_version = LetterVersion::Formal;
        assert_eq!(document_stem_prefix(&input, "例会纪要"), dir);
        assert_eq!(
            export_file_stem(&input, "例会纪要", None, "").unwrap(),
            "会议纪要-某纪〔2026〕12号-例会纪要-盖章版"
        );
        let formal_stem = export_file_stem(&input, "例会纪要", None, "").unwrap();
        for suffix in EXPORT_FILE_SUFFIXES {
            assert!(
                formal_stem.chars().count() + suffix.chars().count() <= MAX_EXPORT_FILENAME_CHARS
            );
        }

        // 纪要代字可空：预览用标题主干，盖章版带〔年〕序号。
        input.profile.department_code.clear();
        assert_eq!(
            document_stem_prefix(&input, "例会纪要"),
            "会议纪要-例会纪要"
        );
        assert_eq!(
            export_file_stem(&input, "例会纪要", None, "").unwrap(),
            "会议纪要-〔2026〕12号-例会纪要-盖章版"
        );
    }

    #[test]
    fn middle_elision_preserves_unicode_ends_including_titles_longer_than_eighty() {
        assert_eq!(shorten("中文ABC结尾", 5), "中文…结尾");
        assert_eq!(shorten("短题名", 5), "短题名");
        assert_eq!(shorten("长标题", 1), "…");
        let name = transmit_file_name(&format!("某市{}管理局", "专项事务".repeat(30)));
        assert!(name.starts_with("传发任务单-某市"));
        assert!(name.ends_with("管理局.pdf"));
        assert_eq!(name.chars().count(), 42);
    }

    #[test]
    fn partial_output_is_tracked_and_cleaned_after_success() {
        let dir = tempfile::tempdir().unwrap();
        let input = DraftInput::default();
        let a = dir.path().join("原名.docx");
        let b = dir.path().join("中间名.docx");
        for p in [&a, &b] {
            std::fs::write(p, "内容").unwrap();
        }
        record_outputs(
            dir.path(),
            &input,
            "原名",
            std::slice::from_ref(&a),
            false,
            true,
        )
        .unwrap();
        record_outputs(
            dir.path(),
            &input,
            "中间名",
            std::slice::from_ref(&b),
            false,
            false,
        )
        .unwrap();
        assert!(a.exists() && b.exists());
        record_outputs(
            dir.path(),
            &input,
            "原名",
            std::slice::from_ref(&a),
            false,
            true,
        )
        .unwrap();
        assert!(a.exists());
        assert!(!b.exists());
    }
}
