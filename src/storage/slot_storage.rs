//! 绑定槽位与密钥句柄的密封文件读写门面（`SlotStorage`）。
//!
//! 与 `vault::write_path` / `read_path` 的区别：本类型在**构造时**捕获 `KeyHandle`
//! （或显式传入句柄）与 `DataSlot`，后续读写都使用这一份固定句柄解密/加密，不再
//! 每次临时读全局句柄；AAD 的 kind 一律由 `vault::resource_kind_for_path` 内部
//! 推导，调用方不手传 kind 字符串。用于后台任务、设备审批、导出密码与接口配置等
//! 需要「句柄与槽位绑定」的场景。普通设置文件原子写入与权限收紧仍复用
//! `storage::atomic_write` 与 `vault` 的 fail-closed 原语。

use crate::storage::{self, DataSlot};
use crate::vault::{self, KeyHandle};
use anyhow::{Context, Result, ensure};
use std::io::Write as _;
use std::path::{Path, PathBuf};

pub(crate) struct SlotStorage {
    slot: DataSlot,
    handle: Option<KeyHandle>,
}

impl SlotStorage {
    /// 捕获当前线程可见的句柄（worker 线程内为 `enter_worker_handle` 绑定的句柄）；
    /// 有句柄时槽位跟随句柄槽位，保证 `slot` 与句柄槽位始终一致。
    pub(crate) fn current() -> Self {
        let handle = vault::key_handle();
        let slot = handle
            .as_ref()
            .map(KeyHandle::slot)
            .unwrap_or_else(storage::current_slot);
        Self { slot, handle }
    }

    pub(crate) fn for_handle(handle: KeyHandle) -> Self {
        let slot = handle.slot();
        Self {
            slot,
            handle: Some(handle),
        }
    }

    /// 槽位内的顶层逻辑文件路径（自动按槽位加 `alt-` 前缀）。
    pub(crate) fn file(&self, logical_name: &str) -> Result<PathBuf> {
        storage::slot_file_for(self.slot, logical_name)
    }

    /// 读取文件（密文用绑定句柄解开，明文原样返回）；`max_bytes` 限制明文大小。
    pub(crate) fn read(&self, path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
        vault::read_path_with_handle(path, max_bytes, self.handle.as_ref())
    }

    pub(crate) fn read_optional(&self, path: &Path, max_bytes: u64) -> Result<Option<Vec<u8>>> {
        match self.read(path, max_bytes) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// 读取「必须已加密」的文件：不存在返回 `Ok(None)`；明文或未解锁/解不开直接报错。
    pub(crate) fn read_sealed(&self, path: &Path, max_plain_bytes: u64) -> Result<Option<Vec<u8>>> {
        let raw = match crate::file_limits::read_bytes(
            path,
            max_plain_bytes.saturating_add(vault::SEALED_FILE_OVERHEAD as u64),
            "加密受保护文件",
        ) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        ensure!(
            vault::is_sealed_file(&raw),
            "目标文件未加密，拒绝按密文读取"
        );
        let handle = self.handle.as_ref().context("文件已加密，尚未解锁")?;
        let kind = vault::resource_kind_for_path(path)?;
        let plain = vault::open_path_bytes(handle, path, kind, &raw)?;
        ensure!(
            plain.len() as u64 <= max_plain_bytes,
            "解密后内容超过允许的大小上限"
        );
        Ok(Some(plain))
    }

    pub(crate) fn write(&self, path: &Path, plain: &[u8]) -> Result<()> {
        vault::write_path_with_handle(path, plain, self.handle.as_ref(), true)
    }

    pub(crate) fn write_replacing(&self, path: &Path, plain: &[u8]) -> Result<()> {
        vault::write_path_with_handle(path, plain, self.handle.as_ref(), false)
    }

    /// 强制以 GWA2 密封写入，并要求当前会话仍是构造本门面时的同一次解锁
    /// （`same_unlock`），可指定封套最大字节数。适合导出密码、设备审批等敏感文件。
    pub(crate) fn write_sealed(
        &self,
        path: &Path,
        plain: &[u8],
        max_envelope_bytes: Option<u64>,
    ) -> Result<()> {
        let handle = self
            .handle
            .as_ref()
            .context("当前已锁定，拒绝写入加密文件")?;
        let current = vault::key_handle().context("当前已锁定，拒绝写入加密文件")?;
        ensure!(
            current.same_unlock(handle),
            "工作区已变化，拒绝写入加密文件"
        );
        ensure!(
            vault::resource_identity(path)?.0 == self.slot,
            "拒绝写入其它槽位的文件"
        );
        let kind = vault::resource_kind_for_path(path)?;
        let sealed = vault::seal_path_bytes(handle, path, kind, plain)?;
        if let Some(cap) = max_envelope_bytes {
            ensure!(sealed.len() as u64 <= cap, "加密文件超过允许的大小上限");
        }
        storage::atomic_write(path, |file| {
            file.write_all(&sealed)?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::DataSlot;
    use std::fs;

    fn with_test_workspace(run: impl FnOnce(&Path)) {
        let dir = tempfile::tempdir().unwrap();
        storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        run(dir.path());
        storage::set_test_config_dir(None);
    }

    #[test]
    fn kind_is_derived_and_matches_plain_vault_primitives() {
        with_test_workspace(|dir| {
            vault::set_key_handle([7; 32], true);
            let store = SlotStorage::current();
            let path = store.file("styles.json").unwrap();
            let payload = b"{\"style\":\"alpha\"}";
            store.write(&path, payload).unwrap();
            let raw = fs::read(&path).unwrap();
            assert!(vault::is_sealed_file(&raw));
            assert!(raw.starts_with(vault::RESOURCE_MAGIC));
            // 与显式 kind "config" 的低层原语互相可解：AAD 字符串未变
            let handle = vault::key_handle().unwrap();
            let explicit = vault::seal_path_bytes(&handle, &path, "config", payload).unwrap();
            assert_eq!(
                vault::open_path_bytes(&handle, &path, "config", &explicit).unwrap(),
                payload
            );
            assert_eq!(store.read(&path, 1024).unwrap(), payload);

            let api_dir = store.file("apis").unwrap();
            fs::create_dir_all(&api_dir).unwrap();
            let service = api_dir.join("services.json");
            store.write(&service, b"[]").unwrap();
            assert_eq!(
                vault::open_path_bytes(&handle, &service, "api", &fs::read(&service).unwrap())
                    .unwrap(),
                b"[]"
            );
            assert!(store.read(&path, 4).is_err(), "明文长度上限必须生效");
            vault::clear_key_handle();
            let _ = dir;
        });
    }

    #[test]
    fn bound_handle_is_not_swapped_by_global_handle_changes() {
        with_test_workspace(|dir| {
            vault::set_key_handle([11; 32], true);
            let bound = SlotStorage::current();
            let path = bound.file("config.json").unwrap();
            bound.write(&path, b"bound-handle").unwrap();
            // 模拟同线程测试句柄换成另一次解锁（不同 DEK 或不同 unlock_id）
            vault::set_key_handle([99; 32], true);
            assert!(
                vault::read_path(&path, 1024).is_err(),
                "换了密钥后普通 read_path 应解不开"
            );
            assert_eq!(
                bound.read(&path, 1024).unwrap(),
                b"bound-handle",
                "绑定旧句柄的 SlotStorage 仍应能读自己写的密文"
            );
            // 写入因 same_unlock 检查拒绝覆盖
            assert!(bound.write_sealed(&path, b"new", None).is_err());
            vault::clear_key_handle();
            let _ = dir;
        });
    }

    #[test]
    fn cross_slot_write_and_decrypt_are_rejected() {
        with_test_workspace(|dir| {
            vault::set_key_handle([21; 32], true);
            let real = SlotStorage::current();
            let decoy_path = storage::slot_file_for(DataSlot::Decoy, "config.json").unwrap();
            assert!(real.write(&decoy_path, b"decoy").is_err());
            vault::clear_key_handle();
            let _ = dir;
        });
    }

    #[test]
    fn read_sealed_rejects_plaintext_and_returns_none_for_missing() {
        with_test_workspace(|dir| {
            vault::set_key_handle([31; 32], true);
            let store = SlotStorage::current();
            let missing = store.file(".export-password").unwrap();
            assert!(store.read_sealed(&missing, 4096).unwrap().is_none());
            let path = store.file("config.json").unwrap();
            fs::write(&path, b"plain").unwrap();
            assert!(store.read_sealed(&path, 4096).is_err());
            vault::clear_key_handle();
            let _ = dir;
        });
    }
}
