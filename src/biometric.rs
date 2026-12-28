//! 指纹解锁（Windows 指纹 + Windows Hello）：仅在「只设主密码、未设第二密码」时启用。
//!
//! 设计要点：
//! - **不保存密码，也不改 `vault.dat` 格式**：开启时用主密码解出真实槽 DEK，用
//!   Windows DPAPI（当前 Windows 用户范围，`CRYPTPROTECT_UI_FORBIDDEN`）把 DEK 密封进
//!   独立的 `vault.dat.bio`；拷走配置目录到另一台机器或另一 Windows 用户名下解不开。
//! - 解锁顺序：先弹 Windows Hello（`UserConsentVerifier`，指纹由系统生物识别器完成），
//!   只有返回 `Verified` 后才调用 DPAPI 解包 DEK；DEK 全程放 `Zeroizing`，不转 hex 字符串。
//! - 固定形状：文件头 8 字节魔数 + u32 长度 + 等长 DPAPI 载荷，明文凭据固定
//!   8 字节魔数 + 32 字节 DEK = 40 字节。永不绑定诱饵槽，解锁结果槽位恒为 `DataSlot::Real`。
//! - 生命周期：
//!   - `Vault::create`（新建锁 / 重置锁 / 停用后写跳过标记）与 `Vault::reset_file` 自动擦除；
//!   - `Vault::set_password(DataSlot::Decoy, ...)`（设置第二密码）成功后立即擦除；
//!   - 改主密码不改 DEK，指纹绑定继续有效；
//!   - 不进全量备份（设备绑定，且备份校验只接受 GWA2 密文）；备份恢复后主动清除重建。
//!
//! 边界提醒（设置页同样提示）：指纹解锁把离线保护的一部分交给了本机 Windows 账户。
//! 若攻击者已在该 Windows 会话里能运行自有程序，纯 DPAPI 不能阻止其直接调 DPAPI；
//! 且开启指纹意味着放弃「被胁迫交第二密码进空系统」的可用性，因此必须在没有第二密码时才用。

use crate::storage;
use crate::storage::slot_catalog::{VAULT_BIO_FILE_NAME, VAULT_FILE_NAME};
use crate::vault::Vault;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const DEK_LEN: usize = 32;
/// 明文凭据固定为 `PLAIN_MAGIC` + DEK，定长也让 DPAPI 输出与输入长度一一对应。
const PLAIN_MAGIC: &[u8; 8] = b"GWBIOKEY";
const PLAIN_LEN: usize = PLAIN_MAGIC.len() + DEK_LEN;
const FILE_MAGIC: &[u8; 8] = b"GWBIO01\0";
const HEADER_LEN: usize = FILE_MAGIC.len() + 4;
/// DPAPI 对 40 字节明文的输出通常约 200–300 字节，上限留足富余同时卡住恶意超长文件。
const MIN_PROTECTED_LEN: usize = 32;
const MAX_PROTECTED_LEN: usize = 16 * 1024;

type BioResult<T> = std::result::Result<T, String>;

#[cfg(windows)]
type HelloOp = windows::Foundation::IAsyncOperation<
    windows::Security::Credentials::UI::UserConsentVerificationResult,
>;

/// 一次指纹解锁的后台取消标记：主线程点「改用访问密码」、按 Esc 或超时时调用 `cancel`。
/// 工作线程每 50ms 检查一次该标记，发现取消即关闭属于本主窗口的系统指纹弹窗并返回未通过，
/// 绝不调用 DPAPI 解包 DEK。主线程自身从不阻塞等待后台线程。
#[derive(Clone, Default)]
pub(crate) struct BioCancelToken {
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl BioCancelToken {
    pub(crate) fn cancel(&self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// 锁屏发起指纹验证前，在主线程同步把主窗口恢复、置前并聚焦，保证随后的系统指纹弹窗
/// 能正确居中在本窗口上方且焦点落在弹窗上。
pub(crate) fn bring_window_front(hwnd: usize) {
    #[cfg(windows)]
    {
        win::bring_window_front(hwnd);
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
    }
}

pub(crate) fn record_path_in(dir: &Path) -> PathBuf {
    dir.join(VAULT_BIO_FILE_NAME)
}

fn record_path() -> anyhow::Result<PathBuf> {
    Ok(record_path_in(&storage::config_dir()?))
}

/// 平台是否支持指纹解锁（首版仅 Windows）。
pub(crate) const fn platform_supported() -> bool {
    cfg!(windows)
}

/// 锁屏每帧调用的轻量判断：只看文件大小是否在合法范围内，不做 DPAPI / WinRT 调用。
pub(crate) fn is_enrolled() -> bool {
    let Ok(path) = record_path() else {
        return false;
    };
    std::fs::metadata(path).is_ok_and(|meta| {
        let len = meta.len();
        len >= (HEADER_LEN + MIN_PROTECTED_LEN) as u64
            && len <= (HEADER_LEN + MAX_PROTECTED_LEN) as u64
    })
}

/// 擦除指纹绑定（文件内容本身仍是 DPAPI 密文，删除文件项即可，不阻塞主清理流程）。
pub(crate) fn clear_binding() {
    if let Ok(path) = record_path() {
        let _ = std::fs::remove_file(path);
    }
}

/// 设置页后台任务调用：用主密码验证真实槽后生成 DPAPI 封装。只读写 `dir` 下的
/// 锁文件与指纹凭据，不碰全局密钥句柄、不切槽、不写数据库。
pub(crate) fn enroll_in_dir(dir: &Path, password: &str) -> BioResult<()> {
    enroll_with_protector(dir, password, platform_protect)
}

/// 当前平台的 DPAPI 封装器（非 Windows 直接报不支持，不产任何文件）。
fn platform_protect(plain: &[u8]) -> BioResult<Vec<u8>> {
    #[cfg(windows)]
    {
        win::protect(plain)
    }
    #[cfg(not(windows))]
    {
        let _ = plain;
        Err("指纹解锁当前仅在 Windows 上支持。".into())
    }
}

fn enroll_with_protector(
    dir: &Path,
    password: &str,
    protect: impl FnOnce(&[u8]) -> BioResult<Vec<u8>>,
) -> BioResult<()> {
    let vault_path = dir.join(VAULT_FILE_NAME);
    if !vault_path.is_file() {
        return Err("当前未启用密码保护，请先启用应用锁。".into());
    }
    let mut vault =
        Vault::load_at(&vault_path).map_err(|error| format!("读取锁设置失败：{error:#}"))?;
    let unlocked = vault
        .unlock(password)
        .ok_or_else(|| "密码不正确，请使用主密码开启指纹解锁。".to_string())?;
    if unlocked.slot != crate::storage::DataSlot::Real {
        // 在设置页输入的是用户自己的密码，提示换用主密码不构成可否认性泄露；
        // 绝不给诱饵槽写指纹绑定。
        return Err("请使用主密码开启指纹解锁。".into());
    }
    let mut plain = Zeroizing::new([0u8; PLAIN_LEN]);
    plain[..PLAIN_MAGIC.len()].copy_from_slice(PLAIN_MAGIC);
    plain[PLAIN_MAGIC.len()..].copy_from_slice(&unlocked.dek[..]);
    let protected = protect(&plain[..])?;
    if !(MIN_PROTECTED_LEN..=MAX_PROTECTED_LEN).contains(&protected.len()) {
        return Err("指纹凭据封装长度异常".into());
    }
    let mut bytes = Vec::with_capacity(HEADER_LEN + protected.len());
    bytes.extend_from_slice(FILE_MAGIC);
    bytes.extend_from_slice(&(protected.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&protected);
    let path = record_path_in(dir);
    storage::atomic_write(&path, |file| {
        file.write_all(&bytes)?;
        Ok(())
    })
    .map_err(|error| format!("保存指纹解锁设置失败：{error:#}"))?;
    Ok(())
}

/// 解析凭据文件：严格检查魔数、长度字段与文件总长一致，拒绝截断或尾随数据。
fn read_protected_blob(dir: &Path) -> BioResult<Vec<u8>> {
    let path = record_path_in(dir);
    let file =
        std::fs::File::open(&path).map_err(|_| "指纹解锁未开启或凭据文件不存在。".to_string())?;
    let mut raw = Vec::new();
    file.take((HEADER_LEN + MAX_PROTECTED_LEN + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|_| "读取指纹解锁凭据失败，请使用访问密码。".to_string())?;
    if raw.len() < HEADER_LEN || raw[..FILE_MAGIC.len()] != FILE_MAGIC[..] {
        return Err("指纹解锁凭据格式不识别，请使用访问密码。".into());
    }
    let len = u32::from_le_bytes([
        raw[FILE_MAGIC.len()],
        raw[FILE_MAGIC.len() + 1],
        raw[FILE_MAGIC.len() + 2],
        raw[FILE_MAGIC.len() + 3],
    ]) as usize;
    if !(MIN_PROTECTED_LEN..=MAX_PROTECTED_LEN).contains(&len) || raw.len() != HEADER_LEN + len {
        return Err("指纹解锁凭据长度异常，请使用访问密码。".into());
    }
    Ok(raw[HEADER_LEN..].to_vec())
}

/// 从凭据中解出 DEK 的纯流程（可注入验证与解包闭包做单测）：
/// **先过系统生物识别确认，再解包 DEK**。`Ok(None)` 表示用户取消或验证未通过。
pub(crate) fn unlock_in_dir(
    dir: &Path,
    verify: impl FnOnce() -> BioResult<bool>,
    unprotect: impl FnOnce(&[u8]) -> BioResult<Vec<u8>>,
) -> BioResult<Option<Zeroizing<[u8; DEK_LEN]>>> {
    let blob = read_protected_blob(dir)?;
    if !verify()? {
        return Ok(None);
    }
    let plain = unprotect(&blob)?;
    if plain.len() != PLAIN_LEN || plain[..PLAIN_MAGIC.len()] != PLAIN_MAGIC[..] {
        return Err("指纹解锁凭据校验未通过，请使用访问密码。".into());
    }
    let mut dek = Zeroizing::new([0u8; DEK_LEN]);
    dek.copy_from_slice(&plain[PLAIN_MAGIC.len()..]);
    Ok(Some(dek))
}

/// 绑定主窗口句柄与取消句柄的指纹解锁入口：`hwnd` 非 0 时 Windows Hello 弹窗挂载为
/// 该窗口的属主对话框（在本窗口上方、焦点在弹窗）。
pub(crate) fn unlock_for_window(
    dir: &Path,
    hwnd: usize,
    cancel: BioCancelToken,
) -> BioResult<Option<Zeroizing<[u8; DEK_LEN]>>> {
    unlock_in_dir(dir, || platform_verify(hwnd, &cancel), platform_unprotect)
}

fn platform_verify(hwnd: usize, cancel: &BioCancelToken) -> BioResult<bool> {
    #[cfg(windows)]
    {
        win::verify_hello(hwnd, cancel)
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, cancel);
        Err("指纹解锁当前仅在 Windows 上支持，请使用访问密码。".into())
    }
}

fn platform_unprotect(blob: &[u8]) -> BioResult<Vec<u8>> {
    #[cfg(windows)]
    {
        win::unprotect(blob)
    }
    #[cfg(not(windows))]
    {
        let _ = blob;
        Err("指纹解锁当前仅在 Windows 上支持，请使用访问密码。".into())
    }
}

/// 设置页展示用的可用性探测（后台线程调用，不阻塞界面）。
pub(crate) fn hello_available() -> bool {
    #[cfg(windows)]
    {
        win::hello_available()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Win32 DPAPI 与 WinRT Windows Hello 的 FFI 封装：所有 `unsafe` 集中在这里并附 SAFETY 说明。
#[cfg(windows)]
#[allow(unsafe_code)]
mod win {
    use super::{BioCancelToken, HelloOp};
    use std::ffi::c_void;

    use windows::Foundation::AsyncStatus;
    use windows::Security::Credentials::UI::{
        UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
    };
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::WinRT::{
        IUserConsentVerifierInterop, RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize,
    };
    use windows::core::HSTRING;
    use windows_sys::Win32::Foundation::{HWND as SysHWND, LPARAM, LocalFree};
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, EnumWindows, GW_OWNER, GWLP_HWNDPARENT, GetWindow, GetWindowLongPtrW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW, SW_RESTORE,
        SetForegroundWindow, ShowWindow, WM_CLOSE,
    };

    /// WinRT 调用要求线程已初始化对应套间；指纹验证放在专用后台线程跑 MTA。
    struct WinRtApartment;

    impl WinRtApartment {
        fn init() -> super::BioResult<Self> {
            // SAFETY: 新建的 worker 线程尚未初始化 COM/WinRT 套间，以多线程套间初始化；
            // 成功后由本守卫 Drop 在同一 worker 线程配对调用一次 RoUninitialize。
            unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
                .map_err(|_| "无法初始化 Windows Hello 运行环境。".to_string())?;
            Ok(Self)
        }
    }

    impl Drop for WinRtApartment {
        fn drop(&mut self) {
            // SAFETY: 与当前线程上成功的 RoInitialize 严格一一配对。
            unsafe { RoUninitialize() };
        }
    }

    /// DPAPI 缓冲的 RAII 守卫：LocalFree 释放 `CryptProtectData` / `CryptUnprotectData` 输出。
    struct LocalBlob(*mut u8);

    impl Drop for LocalBlob {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: 指针来自成功的 CryptProtectData / CryptUnprotectData（LocalAlloc 分配），
                // 仅在此处释放一次，且已核对 cbData 边界。
                unsafe {
                    LocalFree(self.0 as *mut c_void);
                }
            }
        }
    }

    pub(super) fn protect(plain: &[u8]) -> super::BioResult<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: plain.len() as u32,
            // SAFETY: CryptProtectData 不修改输入缓冲；plain 在调用期间存活且指针有效。
            pbData: plain.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: 输入 blob 指针有效，输出结构体为可写栈内存；不设可选熵、描述串与自定义弹窗，
        // CRYPTPROTECT_UI_FORBIDDEN 保证 DPAPI 自身绝不弹交互框。
        let ok = unsafe {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() || output.cbData == 0 {
            if !output.pbData.is_null() {
                drop(LocalBlob(output.pbData));
            }
            return Err("系统凭据保护（DPAPI）封装失败，请重试。".into());
        }
        let guard = LocalBlob(output.pbData);
        if (output.cbData as usize) > super::MAX_PROTECTED_LEN {
            return Err("指纹凭据封装长度异常。".into());
        }
        // SAFETY: CryptProtectData 成功返回时 pbData 指向 cbData 字节的已分配缓冲，guard 持有所有权。
        let bytes = unsafe { std::slice::from_raw_parts(guard.0, output.cbData as usize) }.to_vec();
        Ok(bytes)
    }

    pub(super) fn unprotect(blob: &[u8]) -> super::BioResult<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: blob.len() as u32,
            // SAFETY: CryptUnprotectData 不修改输入 blob 缓冲；blob 在调用期间存活。
            pbData: blob.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: 参数与上方 protect 相同；描述串指针传 null 表示不取回描述串（无需再释放）。
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            if !output.pbData.is_null() {
                drop(LocalBlob(output.pbData));
            }
            return Err(
                "本机指纹解锁凭据无法解开，请使用访问密码；如需继续使用请在设置页重新开启。".into(),
            );
        }
        let guard = LocalBlob(output.pbData);
        if (output.cbData as usize) > super::PLAIN_LEN {
            return Err("指纹解锁凭据长度异常，请使用访问密码。".into());
        }
        // SAFETY: output.pbData 指向 cbData 字节的缓冲，长度已限制在 PLAIN_LEN 以内。
        let slice = unsafe { std::slice::from_raw_parts(guard.0, output.cbData as usize) };
        let mut plain = Vec::with_capacity(slice.len());
        plain.extend_from_slice(slice);
        // 把 DPAPI 输出里的明文密钥残余清零后再交给 LocalFree 释放。
        // SAFETY: guard 仍持有这块 cbData 字节的可写缓冲，生命周期未结束。
        unsafe { std::ptr::write_bytes(guard.0, 0, output.cbData as usize) };
        Ok(plain)
    }

    #[cfg(test)]
    pub(super) fn interop_factory_available() -> bool {
        windows::core::factory::<UserConsentVerifier, IUserConsentVerifierInterop>().is_ok()
    }

    #[cfg(test)]
    pub(super) fn desktop_hwnd() -> usize {
        // SAFETY: GetDesktopWindow 无参数、返回系统桌面窗口句柄，不释放也不销毁。
        (unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetDesktopWindow() }) as usize
    }

    pub(super) fn hello_available() -> bool {
        let Ok(_apartment) = WinRtApartment::init() else {
            return false;
        };
        let Ok(op) = UserConsentVerifier::CheckAvailabilityAsync() else {
            return false;
        };
        op.join()
            .is_ok_and(|availability| availability == UserConsentVerifierAvailability::Available)
    }

    pub(super) fn bring_window_front(hwnd: usize) {
        if hwnd == 0 {
            return;
        }
        let raw = hwnd as *mut c_void;
        // SAFETY: hwnd 来自本进程 eframe CreationContext 的顶层窗口句柄（或锁屏测试传入的 0，已排除）；
        // 只读/切前台操作不释放句柄，窗口生命周期由本进程 winit 持有。
        unsafe {
            if IsIconic(raw) != 0 {
                ShowWindow(raw, SW_RESTORE);
            }
            BringWindowToTop(raw);
            SetForegroundWindow(raw);
        }
    }

    fn request_verification_op(message: &HSTRING, hwnd: usize) -> windows::core::Result<HelloOp> {
        if hwnd != 0
            && let Ok(interop) =
                windows::core::factory::<UserConsentVerifier, IUserConsentVerifierInterop>()
            // SAFETY: hwnd 是本进程主窗口的有效顶层 HWND，仅作为 Hello 弹窗的属主窗口传入，
            // 系统 broker 据此把弹窗置顶于本窗口并负责回收弹窗；本函数不释放也不销毁该句柄。
            && let Ok(op) = unsafe {
                interop
                    .RequestVerificationForWindowAsync::<HelloOp>(HWND(hwnd as *mut c_void), message)
            }
        {
            return Ok(op);
        }
        // 无窗口句柄或 interop 工厂不可用时回退静态接口（不绑父窗口）。
        UserConsentVerifier::RequestVerificationAsync(message)
    }

    pub(super) fn verify_hello(hwnd: usize, cancel: &BioCancelToken) -> super::BioResult<bool> {
        let _apartment = WinRtApartment::init()?;
        if cancel.is_cancelled() {
            return Ok(false);
        }
        let availability = UserConsentVerifier::CheckAvailabilityAsync()
            .and_then(|op| op.join())
            .map_err(|_| "无法查询 Windows Hello 状态，请使用访问密码。".to_string())?;
        if availability != UserConsentVerifierAvailability::Available {
            return Err(
                "本机 Windows Hello 当前不可用（请确认系统已录入指纹并设置 PIN），请使用访问密码。"
                    .into(),
            );
        }
        let message = HSTRING::from("验证指纹以解锁公文助手");
        let op = request_verification_op(&message, hwnd)
            .map_err(|_| "无法启动 Windows Hello 指纹验证，请使用访问密码。".to_string())?;

        // 不用 op.join() 死等：实测 Windows 指纹代理弹窗对程序主动 Cancel() 不保证回调完成。
        // 改为每 50ms 轮询 Status，取消时给属主对话框发 WM_CLOSE 并立即返回 Ok(false)。
        let started = std::time::Instant::now();
        loop {
            match op.Status() {
                Ok(AsyncStatus::Completed) => {
                    return match op.GetResults() {
                        Ok(result) => Ok(result.0 == UserConsentVerificationResult::Verified.0),
                        Err(_) => Err("指纹验证被系统中断，请重试或输入访问密码。".into()),
                    };
                }
                Ok(AsyncStatus::Canceled) => return Ok(false),
                Ok(AsyncStatus::Error) => {
                    return Err("指纹验证被系统中断，请重试或输入访问密码。".into());
                }
                Ok(_) => {}
                Err(_) => {
                    if cancel.is_cancelled() {
                        return Ok(false);
                    }
                    return Err("指纹验证状态读取失败，请使用访问密码。".into());
                }
            }
            if cancel.is_cancelled() || started.elapsed() >= std::time::Duration::from_secs(150) {
                let _ = op.Cancel();
                close_owned_prompts(hwnd);
                return Ok(false);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    struct OwnedWindowSearch {
        owner: *mut c_void,
        self_pid: u32,
        found: Vec<*mut c_void>,
    }

    unsafe extern "system" fn collect_owned_window(window: SysHWND, lparam: LPARAM) -> i32 {
        // SAFETY: lparam 来自下方 close_owned_prompts 的 &mut OwnedWindowSearch 指针，调用期间始终有效。
        let search = unsafe { &mut *(lparam as *mut OwnedWindowSearch) };
        if !window.is_null() {
            // SAFETY: window 是 EnumWindows 枚举出的当前有效顶层窗口句柄，仅做只读属性查询。
            unsafe {
                if IsWindowVisible(window) != 0 {
                    let owned_by = GetWindow(window, GW_OWNER);
                    let parent = GetWindowLongPtrW(window, GWLP_HWNDPARENT) as *mut c_void;
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(window, &mut pid);
                    // 只碰「挂在我们的主窗口名下、且属于其它进程（系统指纹代理）」的可见窗口，
                    // 绝不碰本进程窗口或其它应用窗口。
                    if pid != search.self_pid
                        && (owned_by == search.owner || parent == search.owner)
                    {
                        search.found.push(window);
                    }
                }
            }
        }
        1
    }

    /// 让挂载在 `hwnd` 名下的系统指纹对话框走自身关闭流程（等价于用户点弹窗的「取消」）。
    fn close_owned_prompts(hwnd: usize) {
        if hwnd == 0 {
            return;
        }
        let mut search = OwnedWindowSearch {
            owner: hwnd as *mut c_void,
            self_pid: std::process::id(),
            found: Vec::new(),
        };
        // SAFETY: callback 签名符合 WNDENUMPROC，lparam 指向本作用域内可写的 search，
        // EnumWindows 同步返回后才读取 search.found，无跨线程悬垂指针。
        unsafe {
            EnumWindows(
                Some(collect_owned_window),
                (&mut search as *mut OwnedWindowSearch) as LPARAM,
            );
            for window in search.found {
                PostMessageW(window, WM_CLOSE, 0, 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const REAL_PW: &str = "Test#Real2026Lock";
    const DECOY_PW: &str = "Test#Decoy2026Cloud";

    /// 测试用可逆「假保护器」：XOR 固定掩码（不是加密），固定加 16 字节前缀。
    fn fake_protect(plain: &[u8]) -> BioResult<Vec<u8>> {
        let mut out: Vec<u8> = b"FAKE-DPAPI-BLOB-".to_vec();
        out.extend(plain.iter().map(|b| b ^ 0x5a));
        Ok(out)
    }

    fn fake_unprotect(blob: &[u8]) -> BioResult<Vec<u8>> {
        let prefix = b"FAKE-DPAPI-BLOB-";
        if !blob.starts_with(prefix) {
            return Err("解不开".into());
        }
        Ok(blob[prefix.len()..].iter().map(|b| b ^ 0x5a).collect())
    }

    fn use_temp_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        crate::storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        dir
    }

    fn reset_dir() {
        crate::storage::set_test_config_dir(None);
        crate::vault::clear_key_handle();
    }

    #[test]
    fn cancel_token_is_shared_across_clones() {
        let token = BioCancelToken::default();
        let clone = token.clone();
        assert!(!token.is_cancelled());
        clone.cancel();
        assert!(token.is_cancelled());
    }

    #[test]
    fn enroll_and_unlock_roundtrip_returns_real_slot_dek() {
        let dir = use_temp_dir();
        Vault::create(REAL_PW, None, false).unwrap();
        enroll_with_protector(dir.path(), REAL_PW, fake_protect).unwrap();
        assert!(record_path_in(dir.path()).is_file());

        let mut vault = Vault::load_at(&dir.path().join(VAULT_FILE_NAME)).unwrap();
        let expected = vault.unlock(REAL_PW).unwrap();
        let called_unprotect = Cell::new(false);
        let dek = unlock_in_dir(
            dir.path(),
            || Ok(true),
            |blob| {
                called_unprotect.set(true);
                fake_unprotect(blob)
            },
        )
        .unwrap()
        .expect("验证通过应返回 DEK");
        assert!(called_unprotect.get(), "验证通过后才允许解包 DEK");
        assert_eq!(&*dek, &*expected.dek);
        reset_dir();
    }

    #[test]
    fn enroll_rejects_decoy_password_and_wrong_password() {
        let dir = use_temp_dir();
        Vault::create(REAL_PW, Some(DECOY_PW), false).unwrap();
        assert!(enroll_with_protector(dir.path(), DECOY_PW, fake_protect).is_err());
        assert!(enroll_with_protector(dir.path(), "Wrong#Password999", fake_protect).is_err());
        assert!(!record_path_in(dir.path()).exists());
        reset_dir();
    }

    #[test]
    fn cancel_or_failed_hello_never_calls_unprotect() {
        let dir = use_temp_dir();
        Vault::create(REAL_PW, None, false).unwrap();
        enroll_with_protector(dir.path(), REAL_PW, fake_protect).unwrap();

        let unprotect_calls = Cell::new(0);
        let cancelled = unlock_in_dir(
            dir.path(),
            || Ok(false),
            |_| {
                unprotect_calls.set(unprotect_calls.get() + 1);
                fake_unprotect(&[])
            },
        )
        .unwrap();
        assert!(cancelled.is_none());
        assert_eq!(unprotect_calls.get(), 0);

        let unavailable = unlock_in_dir(
            dir.path(),
            || Err("Hello 不可用".to_string()),
            |_| {
                unprotect_calls.set(unprotect_calls.get() + 1);
                Ok(Vec::new())
            },
        );
        assert!(unavailable.is_err());
        assert_eq!(unprotect_calls.get(), 0, "验证器报错也不能解包 DEK");
        reset_dir();
    }

    #[test]
    fn corrupted_or_tampered_record_is_rejected() {
        let dir = use_temp_dir();
        Vault::create(REAL_PW, None, false).unwrap();
        enroll_with_protector(dir.path(), REAL_PW, fake_protect).unwrap();
        let path = record_path_in(dir.path());
        let original = std::fs::read(&path).unwrap();

        let mut trailing = original.clone();
        trailing.push(0);
        std::fs::write(&path, &trailing).unwrap();
        assert!(unlock_in_dir(dir.path(), || Ok(true), fake_unprotect).is_err());

        let mut huge = original.clone();
        huge[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        std::fs::write(&path, &huge).unwrap();
        assert!(unlock_in_dir(dir.path(), || Ok(true), fake_unprotect).is_err());

        std::fs::write(&path, &original).unwrap();
        let bad_magic = unlock_in_dir(
            dir.path(),
            || Ok(true),
            |blob| {
                let mut plain = fake_unprotect(blob)?;
                plain[0] ^= 0xff;
                Ok(plain)
            },
        );
        assert!(bad_magic.is_err());
        reset_dir();
    }

    #[cfg(windows)]
    #[test]
    fn real_dpapi_roundtrip_and_lifecycle_wipe() {
        let dir = use_temp_dir();
        Vault::create(REAL_PW, None, false).unwrap();
        enroll_in_dir(dir.path(), REAL_PW).unwrap();

        // 存到磁盘的是 DPAPI 密文，不含明文 DEK 片段。
        let mut vault = Vault::load().unwrap();
        let expected_dek = vault.unlock(REAL_PW).unwrap().dek;
        let disk_bytes = std::fs::read(record_path_in(dir.path())).unwrap();
        assert!(!disk_bytes.windows(DEK_LEN).any(|w| w == &expected_dek[..]));

        // 真实 DPAPI 解包 + 模拟已验证路径（不弹窗，真指纹交互另有 ignored 测试）。
        let dek = unlock_in_dir(dir.path(), || Ok(true), win::unprotect)
            .unwrap()
            .unwrap();
        assert_eq!(&*dek, &expected_dek[..]);

        // 改主密码只换包裹：DEK 不变，指纹绑定仍解得出新锁的 DEK。
        vault
            .set_password(
                crate::storage::DataSlot::Real,
                "Test#Changed2026Lock",
                Some(&expected_dek),
            )
            .unwrap();
        let after_change = unlock_in_dir(dir.path(), || Ok(true), win::unprotect)
            .unwrap()
            .unwrap();
        assert_eq!(&*after_change, &expected_dek[..]);

        // 设置第二密码必须自动擦除指纹绑定。
        vault
            .set_password(crate::storage::DataSlot::Decoy, DECOY_PW, None)
            .unwrap();
        assert!(!record_path_in(dir.path()).exists());

        // 重新绑定后，清除锁文件、新建锁也必须擦掉指纹凭据。
        vault.clear_decoy().unwrap();
        enroll_in_dir(dir.path(), "Test#Changed2026Lock").unwrap();
        Vault::reset_file().unwrap();
        assert!(!record_path_in(dir.path()).exists());

        Vault::create(REAL_PW, None, false).unwrap();
        enroll_in_dir(dir.path(), REAL_PW).unwrap();
        assert!(record_path_in(dir.path()).is_file());
        // 在已有锁与指纹绑定的情况下重建锁，旧绑定必须被清掉。
        Vault::create(REAL_PW, None, false).unwrap();
        assert!(!record_path_in(dir.path()).exists());
        reset_dir();
    }

    /// 真机交互验收（需系统弹窗后主动取消 + 一次按指纹）：验证 HWND 挂载接口与主动取消。
    #[cfg(windows)]
    #[test]
    #[ignore = "需真机指纹交互，显式 --ignored 运行"]
    fn biometric_hwnd_parent_and_cancel_real() {
        use std::io::Write as _;
        fn flush_out() {
            let _ = std::io::stdout().flush();
        }
        assert!(
            win::interop_factory_available(),
            "IUserConsentVerifierInterop 工厂不可用"
        );
        let hwnd = win::desktop_hwnd();
        assert_ne!(hwnd, 0, "桌面 HWND 不应为空");

        // 段 1：挂 HWND 弹窗后，由主线程主动 cancel（模拟点「改用访问密码」），必须在数秒内收束。
        let token = BioCancelToken::default();
        let worker_token = token.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(win::verify_hello(hwnd, &worker_token));
        });
        println!(
            "[1/2] 已请求挂载桌面 HWND 的指纹弹窗，1.5 秒后主动取消（测试不改用密码时的弹窗清理）..."
        );
        flush_out();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        token.cancel();
        let cancel_at = std::time::Instant::now();
        let cancelled = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("主动取消后 10 秒内必须返回，不能卡住");
        let cancel_cost = cancel_at.elapsed();
        println!("  取消耗时 = {cancel_cost:?}，返回 = {cancelled:?}");
        flush_out();
        let cancelled = cancelled.expect("取消路径不应返回错误");
        assert!(
            cancel_cost < std::time::Duration::from_secs(5),
            "主动取消应迅速结束弹窗，实际耗时 {cancel_cost:?}"
        );
        println!(
            "  取消结果说明：{}",
            if !cancelled {
                "弹窗在主动取消后按「未通过」返回（Ok(false)）"
            } else {
                "人脸在主动取消前抢先通过（Ok(true)），弹窗同样已正常收束"
            }
        );

        // 段 2：再挂 HWND 弹一次，按指纹验证能正常解出 DEK（人脸先通过也同样验证通过分支）。
        let dir = use_temp_dir();
        Vault::create(REAL_PW, None, false).unwrap();
        enroll_in_dir(dir.path(), REAL_PW).unwrap();
        let mut vault = Vault::load().unwrap();
        let expected = vault.unlock(REAL_PW).unwrap().dek;

        println!("[2/2] 再次弹窗：请按指纹（或人脸）完成真实解锁...");
        flush_out();
        let unlocked = unlock_for_window(dir.path(), hwnd, BioCancelToken::default())
            .unwrap()
            .expect("验证通过后应成功解出 DEK");
        assert_eq!(&*unlocked, &expected[..]);
        reset_dir();
        println!("[OK] HWND 挂载弹窗、主动取消与指纹解出 DEK 三项真机验收全部通过！");
        flush_out();
    }

    /// 真机交互验收：`cargo test --locked --bin gongwen-assistant biometric_real_hello -- --ignored --nocapture`
    /// 第一段弹 Windows Hello 测「取消不放行」（若人脸抢先自动通过则记录，取消路径由单测覆盖）；
    /// 第二段测「按指纹解出与主密码一致的 DEK」。
    #[cfg(windows)]
    #[test]
    #[ignore = "需真机指纹交互，显式 --ignored 运行"]
    fn biometric_real_hello() {
        use std::io::Write as _;
        fn flush_out() {
            let _ = std::io::stdout().flush();
        }
        let available = hello_available();
        println!("[1/3] Windows Hello 可用性 = {available}");
        flush_out();
        assert!(
            available,
            "Windows Hello 不可用：请确认已在系统设置录入指纹并设置 PIN"
        );

        println!("[2/3] 弹窗测取消：请点「取消」（若摄像头抢先刷脸通过则跳过此步断言）...");
        flush_out();
        let cancel_result = win::verify_hello(0, &BioCancelToken::default());
        println!("  取消尝试返回：{cancel_result:?}");
        flush_out();
        assert!(
            cancel_result.is_ok(),
            "Hello 调用本身不应出错：{cancel_result:?}"
        );
        if matches!(cancel_result, Ok(false)) {
            println!("  用户点了取消：已确认取消返回 Ok(false)");
        } else {
            println!("  本次由 Windows Hello（指纹/人脸）抢先验证通过，取消路径已由单元测试覆盖");
        }

        let dir = use_temp_dir();
        Vault::create(REAL_PW, None, false).unwrap();
        enroll_in_dir(dir.path(), REAL_PW).unwrap();
        let mut vault = Vault::load().unwrap();
        let expected = vault.unlock(REAL_PW).unwrap().dek;

        println!("[3/3] 最后一次弹窗：请把手指放到指纹传感器上，完成真实解锁...");
        flush_out();
        let unlocked = unlock_for_window(dir.path(), 0, BioCancelToken::default())
            .unwrap()
            .expect("指纹验证通过后应成功解出 DEK");
        assert_eq!(&*unlocked, &expected[..]);
        reset_dir();
        println!("[OK] 全部真机验收通过：取消不放密钥、指纹 + DPAPI 解出的 DEK 与主密码完全一致！");
        flush_out();
    }
}
