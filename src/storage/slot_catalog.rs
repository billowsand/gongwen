//! 槽位目录（SlotCatalog）单表：配置目录下应用自有文件与子目录的唯一清单。
//!
//! 过去以下名单各自手抄一份，靠注释互相提醒同步，历史上漏过 `api-envs.json`、
//! `api-tests.json`，副本判定与 `.bak` 判定宽度也各不相同：
//! - 密封文件总名单 / `sealed_json` JSON 子集 / 停用时安全擦除名单；
//! - 清除槽位时的整批文件、WAL 侧车与目录清单；
//! - 「是否已有工作区数据」的应用自管文件 / 目录名单与权限收紧目录；
//! - vault 迁移、加密探测与停用解封覆盖的目录集合；
//! - 全量备份的数据库名、sidecar、排除目录、`alt-` 前缀与权限收紧目录。
//!
//! 这里只维护一张 [`SLOT_CATALOG`]，各名单与谓词全部按字段派生；槽位物理名
//! （`alt-` 前缀）统一由 [`slot_physical_name`] 生成。新增敏感文件或目录时只改这张表，
//! 并用本模块测试核对各派生集合的关系。

use super::{DECOY_PREFIX, DataSlot};
use std::path::Path;

pub(crate) const DB_FILE_NAME: &str = "manuscripts.db";
pub(crate) const VAULT_FILE_NAME: &str = "vault.dat";
/// 指纹解锁的本机凭据文件：与 `vault.dat` 一样是全局单文件（只绑真实槽 DEK），
/// 不走槽位前缀、不进 `SLOT_CATALOG`（它不是 GWA2 密封文件），不进全量备份。
pub(crate) const VAULT_BIO_FILE_NAME: &str = "vault.dat.bio";
pub(crate) const CONFIG_FILE_NAME: &str = "config.json";
pub(crate) const LOGS_DIR_NAME: &str = "logs";
pub(crate) const API_DIR_NAME: &str = "apis";

/// GUI Mermaid 缓存目录名（相对配置目录）。目录内的图与警告 sidecar 都是用户正文
/// 派生物，按槽位隔离并随资源一起加密。`storage::MERMAID_CACHE_DIR` 转出本常量。
pub(crate) const MERMAID_CACHE_DIR: &str = "mermaid-cache";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CatalogEntryKind {
    /// 根目录普通文件（不含数据库）。
    File,
    /// 槽位 SQLCipher 主库（随文件清理 `-wal`/`-shm`）。
    Database,
    /// 槽位子目录。
    Dir,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SealPolicy {
    /// 非整文件 GWA2 密封对象（目录或 SQLCipher 库）。
    None,
    /// 启用应用锁后整文件密封，停用应用锁时解回明文。
    SealAndUnseal,
    /// 启用应用锁后整文件密封，停用应用锁时安全擦除（不还原明文凭据）。
    SealAndEraseOnDisable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CatalogEntry {
    pub logical_name: &'static str,
    pub kind: CatalogEntryKind,
    pub seal: SealPolicy,
    /// 属于 `sealed_json` 模块读写的 JSON 子集。
    pub sealed_json: bool,
    /// 迁移 / 加密探测 / 停用解封时跳过旧版随包公开「使用帮助」截图。
    pub skip_public_help: bool,
    /// 全量备份恢复后按「路径任一段」收紧 0600 权限的目录（`logs` 不收紧文件内容）。
    pub backup_tighten_dir: bool,
}

impl CatalogEntry {
    const fn dir(logical_name: &'static str) -> Self {
        Self {
            logical_name,
            kind: CatalogEntryKind::Dir,
            seal: SealPolicy::None,
            sealed_json: false,
            skip_public_help: false,
            backup_tighten_dir: true,
        }
    }

    const fn sealed(logical_name: &'static str, sealed_json: bool) -> Self {
        Self {
            logical_name,
            kind: CatalogEntryKind::File,
            seal: SealPolicy::SealAndUnseal,
            sealed_json,
            skip_public_help: false,
            backup_tighten_dir: false,
        }
    }

    const fn sealed_erase(logical_name: &'static str) -> Self {
        Self {
            seal: SealPolicy::SealAndEraseOnDisable,
            ..Self::sealed(logical_name, false)
        }
    }
}

/// 单表：文件顺序即派生密封文件名单的顺序；目录顺序不影响任何语义（均为集合遍历）。
pub(crate) const SLOT_CATALOG: &[CatalogEntry] = &[
    CatalogEntry {
        logical_name: DB_FILE_NAME,
        kind: CatalogEntryKind::Database,
        seal: SealPolicy::None,
        sealed_json: false,
        skip_public_help: false,
        backup_tighten_dir: false,
    },
    CatalogEntry::sealed(CONFIG_FILE_NAME, false),
    CatalogEntry::sealed("apis.json", true),
    CatalogEntry::sealed_erase(".zip-password"),
    CatalogEntry::sealed_erase(".export-password"),
    CatalogEntry::sealed_erase(".export-devices"),
    CatalogEntry::sealed("api-secrets.json", true),
    CatalogEntry::sealed("api-envs.json", true),
    CatalogEntry::sealed("api-tests.json", true),
    CatalogEntry::sealed("styles.json", true),
    CatalogEntry::sealed("metrics.json", true),
    CatalogEntry::dir(API_DIR_NAME),
    CatalogEntry {
        skip_public_help: true,
        ..CatalogEntry::dir(crate::images::IMAGE_DIR)
    },
    CatalogEntry::dir(MERMAID_CACHE_DIR),
    CatalogEntry::dir("pi"),
    CatalogEntry::dir("ime"),
    CatalogEntry::dir("skills"),
    CatalogEntry {
        backup_tighten_dir: false,
        ..CatalogEntry::dir(LOGS_DIR_NAME)
    },
];

/// 把逻辑名映射到指定槽位的物理相对名：真实槽原名，诱饵槽加 `alt-` 前缀。
/// 这是 `alt-` 前缀拼装的唯一入口（`storage::slot_file_for` 也调用它）。
pub(crate) fn slot_physical_name(slot: DataSlot, logical_name: &str) -> String {
    match slot {
        DataSlot::Real => logical_name.to_owned(),
        DataSlot::Decoy => format!("{DECOY_PREFIX}{logical_name}"),
    }
}

/// 去掉诱饵槽 `alt-` 前缀；用于把配置目录单个条目名还原为逻辑名比较。
pub(crate) fn strip_slot_prefix(name: &str) -> &str {
    name.strip_prefix(DECOY_PREFIX).unwrap_or(name)
}

/// 启用应用锁后必须整文件 GWA2 密封的固定文件名（10 项）。
pub(crate) fn sealed_file_names() -> Vec<&'static str> {
    SLOT_CATALOG
        .iter()
        .filter(|entry| entry.seal != SealPolicy::None)
        .map(|entry| entry.logical_name)
        .collect()
}

/// `name` 为**逻辑名**（调用方已按槽位处理前缀）时是否在总密封名单里。
pub(crate) fn is_sealed_file_name(logical_name: &str) -> bool {
    SLOT_CATALOG
        .iter()
        .any(|entry| entry.seal != SealPolicy::None && entry.logical_name == logical_name)
}

/// `sealed_json` 读写的 JSON 子集（6 项）。
#[cfg(test)]
pub(crate) fn sealed_json_names() -> Vec<&'static str> {
    SLOT_CATALOG
        .iter()
        .filter(|entry| entry.sealed_json)
        .map(|entry| entry.logical_name)
        .collect()
}

pub(crate) fn is_sealed_json_name(logical_name: &str) -> bool {
    SLOT_CATALOG
        .iter()
        .any(|entry| entry.sealed_json && entry.logical_name == logical_name)
}

/// 停用应用锁时不解回明文、而是安全擦除的凭据文件（逻辑名）。
pub(crate) fn is_disable_erased_name(logical_name: &str) -> bool {
    SLOT_CATALOG.iter().any(|entry| {
        entry.seal == SealPolicy::SealAndEraseOnDisable && entry.logical_name == logical_name
    })
}

/// 清除槽位（`wipe_slot_files`）时要连 `-wal`/`-shm` 一起删的根文件逻辑名（11 项）。
pub(crate) fn wipe_root_file_names() -> Vec<&'static str> {
    SLOT_CATALOG
        .iter()
        .filter(|entry| entry.kind != CatalogEntryKind::Dir)
        .map(|entry| entry.logical_name)
        .collect()
}

/// 槽位目录逻辑名（7 项）：擦除与权限收紧共用。
pub(crate) fn managed_dir_names() -> Vec<&'static str> {
    SLOT_CATALOG
        .iter()
        .filter(|entry| entry.kind == CatalogEntryKind::Dir)
        .map(|entry| entry.logical_name)
        .collect()
}

/// vault 迁移 / 加密探测 / 停用解封统一的目录清单：`(逻辑名, 是否跳过公开帮助截图)`。
/// 三类目录（资源、接口定义、私有树）必须走同一遍历（递归、不跟随符号链接、跳过瞬时文件），
/// 否则会出现「加密探测递归判有密文、迁移/解封只扫顶层」的死循环。
pub(crate) fn vault_managed_dirs() -> Vec<(&'static str, bool)> {
    SLOT_CATALOG
        .iter()
        .filter(|entry| entry.kind == CatalogEntryKind::Dir)
        .map(|entry| (entry.logical_name, entry.skip_public_help))
        .collect()
}

pub(crate) fn is_app_managed_dir(logical_name: &str) -> bool {
    SLOT_CATALOG
        .iter()
        .any(|entry| entry.kind == CatalogEntryKind::Dir && entry.logical_name == logical_name)
}

/// `config.json` 本身存在就是「配置还在」的证据，不算应用自管兜底文件。
pub(crate) fn is_app_managed_file(logical_name: &str) -> bool {
    logical_name != CONFIG_FILE_NAME && is_sealed_file_name(logical_name)
}

/// 槽位根目录里的配置 / 旧接口副本（逻辑名，已过滤槽位归属）。
pub(crate) fn is_config_or_api_copy_name(logical_name: &str) -> bool {
    logical_name.starts_with("config.json.") || logical_name.ends_with("apis.json.bak")
}

/// 顶层相对路径是否是任一槽位的数据库文件（`manuscripts.db` / `alt-manuscripts.db`）。
pub(crate) fn is_slot_db_rel_path(rel: &Path) -> bool {
    rel.components().count() == 1
        && rel
            .to_str()
            .is_some_and(|name| strip_slot_prefix(name) == DB_FILE_NAME)
}

/// 文件名是否是任一槽位数据库的 WAL / SHM / journal 侧车（不含目录部分）。
pub(crate) fn is_db_sidecar_name(name: &str) -> bool {
    for suffix in ["-wal", "-shm", "-journal"] {
        if let Some(base) = name.strip_suffix(suffix) {
            return strip_slot_prefix(base) == DB_FILE_NAME;
        }
    }
    false
}

/// `part` 是否属于备份恢复后需要收紧 0600 权限的目录名（含 `alt-` 形式，不含 `logs`）。
#[cfg(any(unix, test))]
pub(crate) fn is_backup_tighten_dir_part(part: &str) -> bool {
    let logical = strip_slot_prefix(part);
    SLOT_CATALOG.iter().any(|entry| {
        entry.kind == CatalogEntryKind::Dir
            && entry.backup_tighten_dir
            && entry.logical_name == logical
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_lists_match_legacy_snapshots() {
        assert_eq!(
            sealed_file_names(),
            [
                "config.json",
                "apis.json",
                ".zip-password",
                ".export-password",
                ".export-devices",
                "api-secrets.json",
                "api-envs.json",
                "api-tests.json",
                "styles.json",
                "metrics.json",
            ]
        );
        assert_eq!(
            sealed_json_names(),
            [
                "apis.json",
                "api-secrets.json",
                "api-envs.json",
                "api-tests.json",
                "styles.json",
                "metrics.json",
            ]
        );
        for name in sealed_json_names() {
            assert!(is_sealed_file_name(name), "{name} 必须同时进总密封名单");
        }
        assert_eq!(
            wipe_root_file_names().len(),
            sealed_file_names().len() + 1,
            "擦除文件 = 密封文件 + 主库"
        );
        assert_eq!(wipe_root_file_names()[0], DB_FILE_NAME);
    }

    #[test]
    fn erase_and_app_managed_subsets_are_exact() {
        let erased: Vec<&str> = SLOT_CATALOG
            .iter()
            .filter(|e| is_disable_erased_name(e.logical_name))
            .map(|e| e.logical_name)
            .collect();
        assert_eq!(
            erased,
            [".zip-password", ".export-password", ".export-devices"]
        );
        assert!(!is_disable_erased_name(CONFIG_FILE_NAME));

        assert!(is_app_managed_file("metrics.json"));
        assert!(!is_app_managed_file(CONFIG_FILE_NAME));
        assert!(!is_app_managed_file("manuscripts.db"));

        let mut dirs = managed_dir_names();
        dirs.sort_unstable();
        assert_eq!(
            dirs,
            [
                "apis",
                "images",
                "ime",
                "logs",
                "mermaid-cache",
                "pi",
                "skills",
            ]
        );
        for dir in &dirs {
            assert!(is_app_managed_dir(dir));
        }
        assert!(!is_app_managed_dir("recovery"));
    }

    #[test]
    fn vault_dirs_cover_all_seven_and_public_help_only_for_images() {
        let mut skip_flags = vault_managed_dirs();
        assert_eq!(skip_flags.len(), 7);
        skip_flags.sort_unstable_by_key(|(name, _)| *name);
        assert_eq!(
            skip_flags,
            [
                ("apis", false),
                ("images", true),
                ("ime", false),
                ("logs", false),
                ("mermaid-cache", false),
                ("pi", false),
                ("skills", false),
            ]
        );
    }

    #[test]
    fn physical_name_and_copy_and_sidecar_predicates() {
        assert_eq!(
            slot_physical_name(DataSlot::Real, "config.json"),
            "config.json"
        );
        assert_eq!(slot_physical_name(DataSlot::Decoy, "images"), "alt-images");
        assert_eq!(strip_slot_prefix("alt-logs"), "logs");
        assert_eq!(strip_slot_prefix("config.json"), "config.json");

        assert!(is_config_or_api_copy_name("config.json.身份迁移前备份"));
        assert!(is_config_or_api_copy_name("apis.json.bak"));
        assert!(is_config_or_api_copy_name("old-apis.json.bak"));
        assert!(!is_config_or_api_copy_name("config.json"));

        assert!(is_slot_db_rel_path(Path::new("manuscripts.db")));
        assert!(is_slot_db_rel_path(Path::new("alt-manuscripts.db")));
        assert!(!is_slot_db_rel_path(Path::new("sub/manuscripts.db")));
        assert!(!is_slot_db_rel_path(Path::new("x-manuscripts.db")));

        assert!(is_db_sidecar_name("manuscripts.db-wal"));
        assert!(is_db_sidecar_name("alt-manuscripts.db-shm"));
        assert!(is_db_sidecar_name("alt-manuscripts.db-journal"));
        assert!(!is_db_sidecar_name("manuscripts.db.bak"));

        assert!(is_backup_tighten_dir_part("images"));
        assert!(is_backup_tighten_dir_part("alt-images"));
        assert!(is_backup_tighten_dir_part("apis"));
        assert!(!is_backup_tighten_dir_part("logs"));
        assert!(!is_backup_tighten_dir_part("alt-logs"));
    }
}
