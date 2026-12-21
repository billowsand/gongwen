use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use windows::Win32::Foundation::{VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, QueryDosDeviceW};
use windows::Win32::Storage::Imapi::{
    IBurnVerification, IDiscFormat2Data, IDiscMaster2, IDiscRecorder2, IDiscRecorder2Ex,
    IMAPI_BURN_VERIFICATION_FULL, IMAPI_FORMAT2_DATA_MEDIA_STATE_APPENDABLE,
    IMAPI_FORMAT2_DATA_MEDIA_STATE_BLANK, IMAPI_FORMAT2_DATA_MEDIA_STATE_FINALIZED,
    IMAPI_FORMAT2_DATA_MEDIA_STATE_UNSUPPORTED_MEDIA, IMAPI_MEDIA_TYPE_CDR,
    IMAPI_MEDIA_TYPE_DVDDASHR, IMAPI_MEDIA_TYPE_DVDPLUSR, MsftDiscFormat2Data, MsftDiscMaster2,
    MsftDiscRecorder2,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{BSTR, Interface, PCWSTR};
use zeroize::Zeroizing;

use super::{DiscState, Drive, Media};

const DRIVE_CDROM: u32 = 5;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Com;

impl Com {
    fn initialize() -> Result<Self> {
        // SAFETY: scan and burn run on worker threads. Every successful COM initialization
        // (including S_FALSE) gets matched by one CoUninitialize on the same thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }
            .context("无法初始化 Windows 刻录接口")?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: The successful initialization represented by this guard was on this same thread.
        unsafe { CoUninitialize() }
    }
}

fn recorder(id: &BSTR) -> Result<IDiscRecorder2> {
    // SAFETY: Caller initialized COM and passes the ID obtained from IDiscMaster2.
    unsafe {
        let recorder: IDiscRecorder2 =
            CoCreateInstance(&MsftDiscRecorder2, None, CLSCTX_INPROC_SERVER)?;
        recorder.InitializeDiscRecorder(id)?;
        Ok(recorder)
    }
}

fn writer(recorder: &IDiscRecorder2) -> Result<IDiscFormat2Data> {
    // SAFETY: COM is live and recorder is an initialized IMAPI2 object.
    unsafe {
        let writer: IDiscFormat2Data =
            CoCreateInstance(&MsftDiscFormat2Data, None, CLSCTX_INPROC_SERVER)?;
        ensure!(
            writer.IsRecorderSupported(recorder)? == VARIANT_TRUE,
            "设备不支持实体数据光盘刻录"
        );
        ensure!(
            writer.IsCurrentMediaSupported(recorder)? == VARIANT_TRUE,
            "刻录机中的介质不可用"
        );
        writer.SetRecorder(recorder)?;
        Ok(writer)
    }
}

fn inspect(recorder: &IDiscRecorder2, writer: &IDiscFormat2Data) -> Result<Drive> {
    // SAFETY: Both objects are initialized and refer to the same recorder.
    unsafe {
        let status = writer.CurrentMediaStatus()?.0;
        ensure!(
            status & IMAPI_FORMAT2_DATA_MEDIA_STATE_UNSUPPORTED_MEDIA.0 == 0,
            "刻录机中的介质不受支持"
        );
        ensure!(
            status & IMAPI_FORMAT2_DATA_MEDIA_STATE_FINALIZED.0 == 0,
            "光盘已封盘，无法继续写入，请使用空白光盘"
        );
        let blank = writer.MediaHeuristicallyBlank()? == VARIANT_TRUE
            || status & IMAPI_FORMAT2_DATA_MEDIA_STATE_BLANK.0 != 0;
        let state = if blank {
            DiscState::Blank
        } else {
            ensure!(
                status & IMAPI_FORMAT2_DATA_MEDIA_STATE_APPENDABLE.0 != 0,
                "请插入空白或可追加的一次写入光盘"
            );
            DiscState::Appendable
        };
        let media = match writer.CurrentPhysicalMediaType()? {
            IMAPI_MEDIA_TYPE_CDR => Media::CdR,
            IMAPI_MEDIA_TYPE_DVDDASHR => Media::DvdR,
            IMAPI_MEDIA_TYPE_DVDPLUSR => Media::DvdPlusR,
            _ => anyhow::bail!("只接受 CD-R、DVD-R 或 DVD+R"),
        };
        let sectors = writer.FreeSectorsOnMedia()?;
        ensure!(
            sectors > 0,
            if state == DiscState::Blank {
                "无法确认空白光盘容量"
            } else {
                "光盘没有剩余可写空间"
            }
        );
        let next_lba = match state {
            DiscState::Blank => 0,
            DiscState::Appendable => {
                let next = writer.NextWritableAddress()?;
                ensure!(next >= 0, "无法取得光盘下一可写地址");
                next as u64
            }
        };
        let id = recorder.ActiveDiscRecorder()?.display().to_string();
        ensure!(!id.is_empty(), "无法取得刻录机标识");
        let vendor = recorder.VendorId()?.display().to_string();
        let product = recorder.ProductId()?.display().to_string();
        let revision = recorder.ProductRevision()?.display().to_string();
        let number = recorder.LegacyDeviceNumber()?;
        ensure!(number >= 0, "无法取得刻录机编号");
        let label = match state {
            DiscState::Blank => format!(
                "{} {} {} · {} · CD-ROM {number}",
                vendor.trim(),
                product.trim(),
                revision.trim(),
                media.label()
            ),
            DiscState::Appendable => format!(
                "{} {} {} · {} · 可追加（剩余 {} MiB） · CD-ROM {number}",
                vendor.trim(),
                product.trim(),
                revision.trim(),
                media.label(),
                (sectors as u64 * 2048) / (1024 * 1024)
            ),
        };
        Ok(Drive {
            label,
            id,
            connection: number as u64,
            media,
            sectors: sectors as u64,
            state,
            next_lba,
        })
    }
}

pub(super) fn read_existing(target: &Drive) -> Result<BTreeMap<String, Zeroizing<Vec<u8>>>> {
    let _com = Com::initialize()?;
    let recorder = recorder(&BSTR::from(target.id.as_str())).context("找不到之前选定的刻录机")?;
    let writer = writer(&recorder)?;
    // SAFETY: COM and recorder/writer are live.
    unsafe {
        ensure!(
            inspect(&recorder, &writer)? == *target,
            "刻录机或光盘状态已变化"
        );
        let number = recorder.LegacyDeviceNumber()?;
        ensure!(number >= 0, "无法取得刻录机编号");
        let expected = format!(r"\Device\CdRom{number}");
        // SAFETY: GetLogicalDrives takes no arguments.
        let mask = GetLogicalDrives();
        let mut root = None;
        for index in 0..26u32 {
            if mask & (1 << index) == 0 {
                continue;
            }
            let disk = format!("{}:", char::from(b'A' + index as u8));
            let root_path = wide(&format!("{disk}\\"));
            // SAFETY: root_path is a live NUL-terminated UTF-16 string.
            if GetDriveTypeW(PCWSTR(root_path.as_ptr())) != DRIVE_CDROM {
                continue;
            }
            let device = wide(&disk);
            let mut buffer = [0u16; 512];
            // SAFETY: device is NUL-terminated and buffer is a valid writable slice.
            let length = QueryDosDeviceW(PCWSTR(device.as_ptr()), Some(&mut buffer));
            if length < 2 {
                continue;
            }
            let name = String::from_utf16_lossy(&buffer[..length as usize - 1]);
            if name.eq_ignore_ascii_case(&expected) {
                root = Some(PathBuf::from(format!("{disk}\\")));
                break;
            }
        }
        let root =
            root.context("无法找到已挂载的可追加光盘卷；请确认系统已挂载该光盘，或改用空白光盘")?;
        super::read_directory_files(&root)
    }
}

pub(super) fn scan() -> Result<Vec<Drive>> {
    let _com = Com::initialize()?;
    // SAFETY: COM is live; the master and each recorder are dropped before _com.
    unsafe {
        let master: IDiscMaster2 = CoCreateInstance(&MsftDiscMaster2, None, CLSCTX_INPROC_SERVER)?;
        ensure!(
            master.IsSupportedEnvironment()? == VARIANT_TRUE,
            "Windows 刻录接口不可用"
        );
        let mut drives = Vec::new();
        for index in 0..master.Count()? {
            let id = master.get_Item(index)?;
            if let Ok(recorder) = recorder(&id)
                && let Ok(writer) = writer(&recorder)
                && let Ok(drive) = inspect(&recorder, &writer)
            {
                drives.push(drive);
            }
        }
        Ok(drives)
    }
}

struct Exclusive<'a>(&'a IDiscRecorder2);

impl Drop for Exclusive<'_> {
    fn drop(&mut self) {
        // SAFETY: The successful acquisition represented by this guard has not been released.
        let _ = unsafe { self.0.ReleaseExclusiveAccess() };
    }
}

struct MediaNotifications<'a>(&'a IDiscRecorder2);

impl Drop for MediaNotifications<'_> {
    fn drop(&mut self) {
        // SAFETY: This guard owns one outstanding DisableMcn reference on the live recorder.
        let _ = unsafe { self.0.EnableMcn() };
    }
}

struct TrayLock(IDiscRecorder2Ex);

impl TrayLock {
    fn acquire(recorder: &IDiscRecorder2) -> Result<Self> {
        let device = recorder.cast::<IDiscRecorder2Ex>()?;
        set_tray_lock(&device, true)?;
        Ok(Self(device))
    }
}

impl Drop for TrayLock {
    fn drop(&mut self) {
        let _ = set_tray_lock(&self.0, false);
    }
}

fn set_tray_lock(device: &IDiscRecorder2Ex, locked: bool) -> Result<()> {
    // Standard MMC PREVENT ALLOW MEDIUM REMOVAL. Some failed requests return
    // a successful HRESULT carrying sense data, so inspect the buffer as well.
    let command = [0x1e, 0, 0, 0, u8::from(locked), 0];
    let mut sense = [0; 18];
    // SAFETY: Both buffers remain valid through the synchronous MMC request.
    unsafe { device.SendCommandNoData(&command, &mut sense, 10) }
        .context("无法设置刻录机托盘锁")?;
    ensure!(sense.iter().all(|byte| *byte == 0), "刻录机拒绝设置托盘锁");
    Ok(())
}

pub(super) fn burn(target: &Drive, iso: &[u8], authorize: &dyn Fn() -> Result<()>) -> Result<()> {
    let _com = Com::initialize()?;
    let recorder = recorder(&BSTR::from(target.id.as_str())).context("找不到之前选定的刻录机")?;
    let client = BSTR::from("Gongwen");
    // SAFETY: COM and recorder are live for the entire synchronous write and automatic verify.
    unsafe {
        recorder
            .AcquireExclusiveAccess(VARIANT_FALSE, &client)
            .context("无法独占刻录机")?;
        let _lock = Exclusive(&recorder);
        let _tray = TrayLock::acquire(&recorder)?;
        recorder.DisableMcn().context("无法暂停介质变更通知")?;
        let _notifications = MediaNotifications(&recorder);
        let writer = writer(&recorder)?;
        writer.SetClientName(&client)?;
        writer.SetForceOverwrite(VARIANT_FALSE)?;
        writer.SetForceMediaToBeClosed(VARIANT_FALSE)?;
        let verification = writer
            .cast::<IBurnVerification>()
            .context("刻录环境不支持回读校验")?;
        verification.SetBurnVerificationLevel(IMAPI_BURN_VERIFICATION_FULL)?;
        ensure!(
            u32::try_from(iso.len()).is_ok(),
            "光盘镜像超过 Windows 内存流上限"
        );
        let stream = SHCreateMemStream(Some(iso)).context("无法创建刻录内存流")?;
        ensure!(
            inspect(&recorder, &writer)? == *target,
            "刻录机或光盘状态已变化"
        );
        authorize()?;
        // Write 是同步的：返回成功时 IStream 已录制完成；IBurnVerification=FULL
        // 的写后校验失败会以 E_IMAPI_BURN_VERIFICATION_FAILED 返回。这才是
        // 刻录成功的判据。不要再要求 CurrentMediaStatus 含 FINALIZED 位：
        // 已封盘的盘常只报 WRITE_PROTECTED(0x2000)（多会话盘还会带 0x8000），
        // 有的驱动器要弹出/重新上电后才刷新状态，按 0x4000 判断会把成功误报失败。
        writer
            .Write(&stream)
            .context("光盘刻录或回读校验失败，请将此光盘按可能含明文处置")?;
    }
    Ok(())
}
