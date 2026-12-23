//! 配置目录下 JSON 文件的读写（风格档案、接口配置等）。
//!
//! 从旧 `agent::api` 原样搬来：路径都在配置目录里，写入走
//! `storage::atomic_write`（同目录暂存 + 刷盘 + 原子替换，Unix 下仅本人可读写），
//! 读不到文件按空配置处理、解析失败才报错。旧 `api` 单向 re-export 这里。
//! 密封读写统一经 `SlotStorage`（绑定当前槽位与句柄、带明文体积上限）。

use serde::Serialize;
use std::path::PathBuf;

const MAX_SEALED_JSON_BYTES: u64 = 64 * 1024 * 1024;

fn store_path(name: &str) -> anyhow::Result<PathBuf> {
    // 槽位感知：真实系统用原名，诱饵系统一律 alt- 前缀——接口密钥、
    // 环境地址这类敏感文件不能跨槽位共享（见 docs/security-lock-design.md）。
    crate::storage::slot_file(name)
}

/// 应用锁启用后要 AEAD 加密的接口/风格文件。
/// 名单派生自 `storage::slot_catalog::SLOT_CATALOG` 的 `sealed_json` 字段，其全部成员
/// 同时属于 `sealed_file_names`（vault 迁移/擦除总名单），由测试保证子集关系。
fn is_sealed_name(name: &str) -> bool {
    crate::storage::slot_catalog::is_sealed_json_name(name)
}

pub(crate) fn read_json<T: serde::de::DeserializeOwned + Default>(name: &str) -> anyhow::Result<T> {
    let path = store_path(name)?;
    if !is_sealed_name(name) {
        let raw = match std::fs::read(&path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
            Err(error) => return Err(anyhow::anyhow!("读取 {} 失败：{error}", path.display())),
        };
        if crate::vault::is_sealed_file(&raw) {
            return Err(anyhow::anyhow!(
                "{} 是加密文件但不在密钥名单里",
                path.display()
            ));
        }
        return serde_json::from_slice::<T>(&raw)
            .map_err(|e| anyhow::anyhow!("{} 解析失败：{e}", path.display()));
    }
    let storage = crate::storage::SlotStorage::current();
    match storage.read_optional(&path, MAX_SEALED_JSON_BYTES)? {
        Some(bytes) => serde_json::from_slice::<T>(&bytes)
            .map_err(|e| anyhow::anyhow!("{} 解析失败：{e}", path.display())),
        None => Ok(T::default()),
    }
}

pub(crate) fn write_json<T: Serialize>(name: &str, value: &T) -> anyhow::Result<()> {
    let path = store_path(name)?;
    // 原子写 + 仅本人可读写：这里落的是接口密钥与配置，不能写到一半，
    // 也不能让同机的其他用户读到。
    let bytes = serde_json::to_vec_pretty(value)?;
    if is_sealed_name(name) {
        return crate::storage::SlotStorage::current().write(&path, &bytes);
    }
    crate::storage::atomic_write(&path, |file| {
        use std::io::Write as _;
        file.write_all(&bytes)?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn json_seal_list_is_subset_of_vault_seal_list() {
        let names = crate::storage::slot_catalog::sealed_json_names();
        assert!(!names.is_empty());
        for name in names {
            assert!(
                crate::storage::slot_catalog::is_sealed_file_name(name),
                "{name} 不在总密封名单里，会造成迁移/擦除与读写不一致"
            );
        }
    }
}
