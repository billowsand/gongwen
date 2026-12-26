//! Pi 标准技能：内置只读默认 + 配置目录里的用户技能，供管理页、侧栏与工作区快照共用。
//!
//! 技能是标准 Markdown（YAML frontmatter + 自然语言步骤），**不是流程 DSL**。
//! 权限、事实来源与交付闸门都在 Rust 程序里判定；这里只负责发现、解析、保存与
//! 复制文件，不执行脚本，也不扩大 host 权限。
//!
//! 代码分组：
//! - `parser`：frontmatter 与名称校验，识别旧流程字段；
//! - `catalog`：内置 / 用户覆盖 / 停用合并后的有效目录；
//! - `store`：`配置目录/pi/skills/<name>/` 的读写、导入导出；
//! - `snapshot`：每轮任务的技能快照与 `input/skills.json`。
//!
//! 旧 `配置目录/skills/` 仍保留旧流程技能数据，但 Pi 不读取、不迁移、不执行。

mod catalog;
mod parser;
mod snapshot;
pub(crate) mod store;

pub(crate) use catalog::{Catalog, Entry};
pub(crate) use parser::valid_name;
pub(crate) use snapshot::SkillSnapshot;
pub(crate) use snapshot::content_digest;

use std::sync::atomic::{AtomicU64, Ordering};

macro_rules! skill_file {
    ($skill:literal, $path:literal) => {
        (
            $skill,
            $path,
            include_str!(concat!("../../../assets/pi-skills/", $skill, "/", $path)),
        )
    };
}

/// 内置技能的全部文件：（技能名，包内相对路径，内容）。
///
/// 整包编进二进制：新建工作区、复制为用户副本、导出技能包都从这里取，
/// 不依赖安装目录里恰好带着 `assets/pi-skills/`。新增文件必须登记在这里，
/// `every_builtin_file_on_disk_is_embedded` 会核对两边一致。
pub(crate) const FILES: &[(&str, &str, &str)] = &[
    skill_file!("gongwen-style-learn", "SKILL.md"),
    skill_file!("gongwen-style-learn", "references/style-profile.md"),
    skill_file!("gongwen-draft", "SKILL.md"),
    skill_file!("gongwen-draft", "references/material-drafting.md"),
    skill_file!("gongwen-draft", "references/phased-writing.md"),
    skill_file!("gongwen-revise", "SKILL.md"),
    skill_file!("gongwen-revise", "references/condense.md"),
    skill_file!("gongwen-revise", "references/normalize.md"),
    skill_file!("gongwen-revise", "references/polish.md"),
    skill_file!("gongwen-revise", "references/tone.md"),
    skill_file!("gongwen-review", "SKILL.md"),
    skill_file!("gongwen-review", "references/fact-check.md"),
    skill_file!("gongwen-imitate", "SKILL.md"),
    skill_file!("gongwen-imitate", "references/style-analysis.md"),
    skill_file!("gongwen-research", "SKILL.md"),
    skill_file!(
        "gongwen-research",
        "references/argumentation-and-sources.md"
    ),
    skill_file!("gongwen-reply", "SKILL.md"),
    skill_file!("gongwen-reply", "references/incoming-letter.md"),
    skill_file!("gongwen-extract", "SKILL.md"),
    skill_file!("gongwen-extract", "references/extraction-checklist.md"),
    skill_file!("gongwen-task-extract", "SKILL.md"),
    skill_file!("gongwen-task-extract", "references/candidate-kinds.md"),
    skill_file!("gongwen-task-fill", "SKILL.md"),
    skill_file!("gongwen-task-fill", "references/form-fields.md"),
    skill_file!("gongwen-wiki-frame", "SKILL.md"),
    skill_file!("gongwen-wiki-frame", "references/frame-granularity.md"),
    skill_file!("gongwen-wiki-write", "SKILL.md"),
    skill_file!("gongwen-wiki-write", "references/page-rules.md"),
    skill_file!("gongwen-wiki-update", "SKILL.md"),
    skill_file!("gongwen-wiki-update", "references/update-rules.md"),
    skill_file!("gongwen-policy-check", "SKILL.md"),
    skill_file!("gongwen-policy-check", "references/citation-check.md"),
];

/// 内置技能目录名，同时是 frontmatter 的 name。顺序就是管理页里的固定顺序。
pub(crate) const STYLE_SKILL: &str = "gongwen-style-learn";
/// 任务助手的两份作业技能：材料整理与单任务填写。
///
/// 它们不是写作技能，不进侧栏写作下拉；由任务助手页面直接指定，交付走
/// `submit_task`（JSON 回执，`kind = task`），不写公文正文。
pub(crate) const TASK_EXTRACT_SKILL: &str = "gongwen-task-extract";
pub(crate) const TASK_FILL_SKILL: &str = "gongwen-task-fill";
/// 维基知识库的作业技能：框架归纳与页面整编 / 更新。
///
/// 由知识库页面直接指定发起，自阶段 3 起与正文写作一样纳入 `begin_writing` 门禁，
/// 交付走 `submit_task`（JSON 回执，`kind = task`），框架/页面只有用户确认后才写库。
pub(crate) const WIKI_FRAME_SKILL: &str = "gongwen-wiki-frame";
pub(crate) const WIKI_WRITE_SKILL: &str = "gongwen-wiki-write";
pub(crate) const WIKI_UPDATE_SKILL: &str = "gongwen-wiki-update";

pub(crate) fn is_task_skill(name: &str) -> bool {
    matches!(
        crate::pi_agent::job_spec::classify_skill(Some(name)),
        crate::pi_agent::job_spec::PiJobKind::TaskExtract
            | crate::pi_agent::job_spec::PiJobKind::TaskFill
    )
}

pub(crate) fn is_wiki_skill(name: &str) -> bool {
    crate::pi_agent::job_spec::classify_skill(Some(name)).is_wiki()
}

/// 作业类技能（任务 / 维基）：各有自己的页面入口，不进写作下拉；恢复策略各自独立。
pub(crate) fn is_job_skill(name: &str) -> bool {
    is_task_skill(name) || is_wiki_skill(name)
}

/// 内置技能单表：管理页固定顺序、中文显示名与是否仍对新任务开放集中在这里，
/// 不再分散在 `BUILTINS` / `RETIRED` / `builtin_label` 三处平行维护。
pub(crate) struct BuiltinSkill {
    pub(crate) name: &'static str,
    pub(crate) label: &'static str,
    /// 是否列入可执行目录。已退出新任务的审校技能为 false，只保留历史副本显示名。
    pub(crate) active: bool,
}

pub(crate) const BUILTIN_SKILLS: &[BuiltinSkill] = &[
    BuiltinSkill {
        name: "gongwen-draft",
        label: "起草",
        active: true,
    },
    BuiltinSkill {
        name: "gongwen-revise",
        label: "修改",
        active: true,
    },
    BuiltinSkill {
        name: "gongwen-imitate",
        label: "仿写",
        active: true,
    },
    BuiltinSkill {
        name: "gongwen-research",
        label: "研究报告",
        active: true,
    },
    BuiltinSkill {
        name: "gongwen-reply",
        label: "复函",
        active: true,
    },
    BuiltinSkill {
        name: "gongwen-extract",
        label: "要点提炼",
        active: true,
    },
    BuiltinSkill {
        name: TASK_EXTRACT_SKILL,
        label: "任务材料整理",
        active: true,
    },
    BuiltinSkill {
        name: TASK_FILL_SKILL,
        label: "任务表单填写",
        active: true,
    },
    BuiltinSkill {
        name: WIKI_FRAME_SKILL,
        label: "维基框架归纳",
        active: true,
    },
    BuiltinSkill {
        name: WIKI_WRITE_SKILL,
        label: "维基页面整编",
        active: true,
    },
    BuiltinSkill {
        name: WIKI_UPDATE_SKILL,
        label: "维基页面更新",
        active: true,
    },
    BuiltinSkill {
        name: STYLE_SKILL,
        label: "风格学习",
        active: true,
    },
    BuiltinSkill {
        name: "gongwen-review",
        label: "审核",
        active: false,
    },
    BuiltinSkill {
        name: "gongwen-policy-check",
        label: "政策依据核对",
        active: false,
    },
];

pub(crate) fn active_builtin_names() -> impl Iterator<Item = &'static str> {
    BUILTIN_SKILLS
        .iter()
        .filter(|skill| skill.active)
        .map(|skill| skill.name)
}

pub(crate) fn is_active_builtin(name: &str) -> bool {
    BUILTIN_SKILLS
        .iter()
        .any(|skill| skill.active && skill.name == name)
}

pub(crate) fn is_retired_builtin(name: &str) -> bool {
    BUILTIN_SKILLS
        .iter()
        .any(|skill| !skill.active && skill.name == name)
}

/// 内置技能的中文显示名（含已退役技能）。用户副本没有写 metadata 显示名时沿用。
pub(crate) fn builtin_label(name: &str) -> Option<&'static str> {
    BUILTIN_SKILLS
        .iter()
        .find(|skill| skill.name == name)
        .map(|skill| skill.label)
}

/// 内置技能包里的一个文件；没有登记就返回 `None`。
pub(crate) fn builtin_file(name: &str, relative: &str) -> Option<&'static str> {
    FILES
        .iter()
        .find(|(skill, path, _)| *skill == name && *path == relative)
        .map(|(_, _, text)| *text)
}

pub(crate) fn builtin_text(name: &str) -> Option<&'static str> {
    builtin_file(name, "SKILL.md")
}

/// 目录变化计数：管理页保存 / 启停 / 导入后加一，侧栏据此刷新缓存，不每帧读盘。
static REVISION: AtomicU64 = AtomicU64::new(1);

pub(crate) fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

fn bump_revision() {
    REVISION.fetch_add(1, Ordering::Relaxed);
}

/// 读有效目录。单技能损坏只记在条目与提示里，不影响整页。
pub(crate) fn load_catalog() -> Catalog {
    catalog::load()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn source_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("pi-skills")
    }

    fn files_under(dir: &std::path::Path, base: &std::path::Path, out: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).expect("技能目录可读") {
            let path = entry.expect("目录项").path();
            if path.is_dir() {
                files_under(&path, base, out);
            } else {
                let relative = path.strip_prefix(base).expect("在技能目录内");
                out.insert(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }

    #[test]
    fn active_builtin_skills_are_valid_standard_skills() {
        let names: Vec<&str> = active_builtin_names().collect();
        assert_eq!(names.len(), 12);
        for name in names {
            let text = builtin_text(name).unwrap_or_else(|| panic!("{name} 缺 SKILL.md"));
            let parsed = parser::parse(name, text).unwrap_or_else(|error| panic!("{error}"));
            assert_eq!(parsed.name, name);
            assert!(!parsed.description.is_empty());
            assert!(!text.contains("```flow"));
            assert!(!text.contains("{{"));
            assert!(
                text.contains("submit_document")
                    || text.contains("finish_report")
                    || text.contains("submit_task")
                    || text.contains("submit_style")
            );
            assert!(builtin_label(name).is_some());
        }
    }

    #[test]
    fn retired_builtins_keep_labels_but_cannot_be_used_as_builtin_packages() {
        for name in ["gongwen-review", "gongwen-policy-check"] {
            assert!(is_retired_builtin(name));
            assert!(!is_active_builtin(name));
            assert!(builtin_label(name).is_some());
            assert!(store::builtin_package(name).is_err());
        }
        assert_eq!(BUILTIN_SKILLS.len(), 14);
    }

    #[test]
    fn every_builtin_file_on_disk_is_embedded() {
        let dir = source_dir();
        let mut on_disk = BTreeSet::new();
        files_under(&dir, &dir, &mut on_disk);
        let embedded = FILES
            .iter()
            .map(|(skill, path, _)| format!("{skill}/{path}"))
            .collect::<BTreeSet<_>>();
        assert_eq!(on_disk, embedded, "assets/pi-skills/ 与 FILES 登记不一致");
    }

    #[test]
    fn every_builtin_skill_has_its_skill_md_and_registered_references() {
        for name in active_builtin_names() {
            assert!(builtin_text(name).is_some(), "{name} 缺 SKILL.md");
            assert!(
                FILES
                    .iter()
                    .any(|(skill, path, _)| *skill == name && *path != "SKILL.md"),
                "{name} 没有任何参考文件"
            );
        }
        // SKILL.md 里点名的 references/... 必须真的在包里，否则模型会读空气。
        for name in active_builtin_names() {
            let text = builtin_text(name).unwrap();
            for relative in referenced_files(text) {
                assert!(
                    builtin_file(name, &relative).is_some(),
                    "{name}/SKILL.md 引用了不存在的 {relative}"
                );
            }
        }
    }

    /// 从正文里扫出 `references/xxx.md` 形式的相对引用（只认代码标记里的，
    /// `skills/gongwen-markdown/references/...` 这类跨包路径不算本包文件）。
    fn referenced_files(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut rest = text;
        while let Some(index) = rest.find("`references/") {
            rest = &rest[index + 1..];
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/')))
                .unwrap_or(rest.len());
            let candidate = &rest[..end];
            if candidate.ends_with(".md") && !out.iter().any(|seen| seen == candidate) {
                out.push(candidate.to_string());
            }
            rest = &rest[end..];
        }
        out
    }

    #[test]
    fn revision_only_moves_when_a_skill_changes() {
        let before = revision();
        assert_eq!(revision(), before);
        crate::pi_agent::pi_skills::bump_revision();
        assert!(revision() > before);
    }
}
