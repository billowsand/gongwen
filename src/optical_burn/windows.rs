use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use windows::Win32::Foundation::{VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::Storage::Imapi::{
    FsiFileSystemUDF, IBurnVerification, IDiscFormat2Data, IDiscMaster2, IDiscRecorder2,
    IDiscRecorder2Ex, IFileSystemImage, IFsiDirectoryItem, IFsiFileItem, IFsiItem,
    IMAPI_BURN_VERIFICATION_FULL, IMAPI_FORMAT2_DATA_MEDIA_STATE_APPENDABLE,
    IMAPI_FORMAT2_DATA_MEDIA_STATE_BLANK, IMAPI_FORMAT2_DATA_MEDIA_STATE_FINALIZED,
    IMAPI_FORMAT2_DATA_MEDIA_STATE_UNSUPPORTED_MEDIA, IMAPI_MEDIA_TYPE_CDR,
    IMAPI_MEDIA_TYPE_DVDDASHR, IMAPI_MEDIA_TYPE_DVDPLUSR, MsftDiscFormat2Data, MsftDiscMaster2,
    MsftDiscRecorder2, MsftFileSystemImage,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    ISequentialStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{BSTR, Interface};
use zeroize::Zeroizing;

use super::{BurnOutcome, DiscFormat, DiscState, Drive, Media};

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
        let format = match state {
            DiscState::Blank => None,
            DiscState::Appendable => {
                let session = writer.StartAddressOfPreviousSession()?;
                ensure!(session >= 0, "无法取得光盘已有会话的起始地址");
                let device = recorder.cast::<IDiscRecorder2Ex>()?;
                let mut source = SectorReader(&device);
                Some(super::detect_format(&mut source, session as u64)?)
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
                "{} {} {} · {} · 可追加（{}，剩余 {} MiB） · CD-ROM {number}",
                vendor.trim(),
                product.trim(),
                revision.trim(),
                media.label(),
                format.map(DiscFormat::label).unwrap_or("未知格式"),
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
            format,
            next_lba,
        })
    }
}

struct SectorReader<'a>(&'a IDiscRecorder2Ex);

impl crate::optical_image::SectorSource for SectorReader<'_> {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<()> {
        ensure!(
            !buf.is_empty() && buf.len().is_multiple_of(2048),
            "光盘扇区读取长度无效"
        );
        let blocks = u16::try_from(buf.len() / 2048).context("光盘扇区读取长度过大")?;
        let lba = u32::try_from(lba).context("光盘扇区地址超出范围")?;
        let mut cdb = [0u8; 10];
        cdb[0] = 0x28; // READ(10)
        cdb[2..6].copy_from_slice(&lba.to_be_bytes());
        cdb[7..9].copy_from_slice(&blocks.to_be_bytes());
        let mut sense = [0u8; 18];
        let mut fetched = 0u32;
        // SAFETY: The recorder is live and all buffers remain valid for this synchronous
        // SCSI data-in request; READ(10) writes exactly blocks * 2048 bytes into buf.
        unsafe {
            self.0
                .SendCommandGetDataFromDevice(&cdb, &mut sense, 30, buf, &mut fetched)
                .context("读取光盘已有会话失败")?;
        }
        ensure!(sense.iter().all(|byte| *byte == 0), "光盘读取返回错误状态");
        ensure!(fetched as usize == buf.len(), "光盘读取返回的字节数不足");
        Ok(())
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
        let session = writer.StartAddressOfPreviousSession()?;
        ensure!(session >= 0, "无法取得光盘已有会话的起始地址");
        let device = recorder.cast::<IDiscRecorder2Ex>()?;
        let mut source = SectorReader(&device);
        crate::optical_image::read_session(&mut source, session as u64)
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
        let mut errors = Vec::new();
        for index in 0..master.Count()? {
            let id = master.get_Item(index)?;
            let detected = recorder(&id).and_then(|recorder| {
                let writer = writer(&recorder)?;
                inspect(&recorder, &writer)
            });
            match detected {
                Ok(drive) => drives.push(drive),
                Err(error) => errors.push(format!("{error:#}")),
            }
        }
        if drives.is_empty() && !errors.is_empty() {
            anyhow::bail!("{}", errors.join("；"));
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

fn read_istream(stream: &windows::Win32::System::Com::IStream) -> Result<Zeroizing<Vec<u8>>> {
    // SAFETY: stream is a live COM stream.
    unsafe {
        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME)?;
        let len = usize::try_from(stat.cbSize).context("流大小超限")?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut data = Zeroizing::new(vec![0u8; len]);
        let mut done = 0usize;
        while done < len {
            let mut read = 0u32;
            let chunk = (len - done).min(u32::MAX as usize);
            ISequentialStream::Read(
                stream,
                data[done..].as_mut_ptr().cast(),
                chunk as u32,
                Some(&mut read),
            )
            .ok()
            .context("读取光盘文件流失败")?;
            ensure!(read > 0, "光盘文件流提前结束");
            done += read as usize;
        }
        Ok(data)
    }
}

fn udf_open_imported(writer: &IDiscFormat2Data) -> Result<(IFileSystemImage, IFsiDirectoryItem)> {
    // SAFETY: COM and writer are live for the whole import.
    unsafe {
        let image: IFileSystemImage =
            CoCreateInstance(&MsftFileSystemImage, None, CLSCTX_INPROC_SERVER)
                .context("无法创建 UDF 文件系统镜像")?;
        image.SetFileSystemsToCreate(FsiFileSystemUDF)?;
        image.SetStageFiles(VARIANT_FALSE)?;
        let multisession = writer.MultisessionInterfaces()?;
        image.SetMultisessionInterfaces(multisession)?;
        image
            .ImportSpecificFileSystem(FsiFileSystemUDF)
            .context("无法导入光盘已有 UDF 文件系统")?;
        let imported_name = image.ImportedVolumeName()?.display().to_string();
        let imported_name = imported_name.trim();
        let volume = if !imported_name.is_empty()
            && imported_name.chars().count() <= 32
            && imported_name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-'))
        {
            imported_name
        } else {
            "GONGWEN"
        };
        image.SetVolumeName(&BSTR::from(volume))?;
        let root = image.Root()?;
        Ok((image, root))
    }
}

fn udf_root_files(root: &IFsiDirectoryItem) -> Result<Vec<(String, IFsiFileItem)>> {
    let mut files = Vec::new();
    // SAFETY: root is a live IFsiDirectoryItem.
    let iter = unsafe { root.EnumFsiItems() }?;
    loop {
        let mut batch: [Option<IFsiItem>; 1] = [None];
        let mut fetched = 0u32;
        // SAFETY: iter and batch are live.
        unsafe { iter.Next(&mut batch, &mut fetched) }.context("无法枚举光盘已有文件列表")?;
        if fetched == 0 {
            break;
        }
        let item = batch[0].take().context("光盘目录项为空")?;
        // SAFETY: item is a live IFsiItem.
        let name = unsafe { item.Name() }?.display().to_string();
        ensure!(!name.is_empty(), "光盘已有文件名无效");
        let file = item.cast::<IFsiFileItem>().map_err(|_| {
            anyhow::anyhow!("光盘已有数据包含目录结构，暂不支持追加写入，请使用空白光盘")
        })?;
        files.push((name, file));
    }
    Ok(files)
}

fn udf_add_files(
    root: &IFsiDirectoryItem,
    written: &[(String, String)],
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<Vec<windows::Win32::System::Com::IStream>> {
    let mut streams = Vec::with_capacity(written.len());
    for (original, target) in written {
        let bytes = files
            .get(original)
            .with_context(|| format!("缺少待写入文件：{original}"))?;
        // SAFETY: The memory stream is valid until CreateResultImage completes.
        let stream =
            unsafe { SHCreateMemStream(Some(bytes.as_slice())) }.context("无法创建文件内存流")?;
        // SAFETY: root and stream are live.
        unsafe { root.AddFile(&BSTR::from(target.as_str()), &stream) }
            .with_context(|| format!("无法向 UDF 镜像添加文件：{target}"))?;
        streams.push(stream);
    }
    Ok(streams)
}

fn udf_image_bytes(image: &IFileSystemImage) -> Result<Zeroizing<Vec<u8>>> {
    // SAFETY: image is live.
    let result = unsafe { image.CreateResultImage() }.context("无法生成 UDF 会话镜像")?;
    // SAFETY: result is live.
    let stream = unsafe { result.ImageStream() }.context("无法取得 UDF 会话镜像流")?;
    let image = read_istream(&stream)?;
    ensure!(
        !image.is_empty() && image.len().is_multiple_of(super::SECTOR_SIZE),
        "UDF 会话镜像长度无效"
    );
    Ok(image)
}

pub(super) fn read_existing_udf(target: &Drive) -> Result<BTreeMap<String, Zeroizing<Vec<u8>>>> {
    let _com = Com::initialize()?;
    let recorder = recorder(&BSTR::from(target.id.as_str())).context("找不到之前选定的刻录机")?;
    let writer = writer(&recorder)?;
    ensure!(
        inspect(&recorder, &writer)? == *target,
        "刻录机或光盘状态已变化"
    );
    let (_image, root) = udf_open_imported(&writer)?;
    let mut files = BTreeMap::new();
    for (name, file) in udf_root_files(&root)? {
        // SAFETY: file is a live IFsiFileItem.
        let data = unsafe { file.Data() }.context("无法读取光盘已有文件")?;
        files.insert(name, read_istream(&data)?);
    }
    Ok(files)
}

pub(super) fn append_udf(
    target: &Drive,
    files: BTreeMap<String, Vec<u8>>,
    authorize: &dyn Fn() -> Result<()>,
) -> Result<BurnOutcome> {
    ensure!(
        target.format == Some(DiscFormat::Udf),
        "光盘不是 UDF 可追加会话"
    );
    let (image_bytes, existing_count, renamed) = {
        let _com = Com::initialize()?;
        let recorder =
            recorder(&BSTR::from(target.id.as_str())).context("找不到之前选定的刻录机")?;
        let writer = writer(&recorder)?;
        ensure!(
            inspect(&recorder, &writer)? == *target,
            "刻录机或光盘状态已变化"
        );
        let (image, root) = udf_open_imported(&writer)?;
        let existing_names = udf_root_files(&root)?
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>();
        let (written, renamed) = super::udf_name_plan(&existing_names, &files)?;
        let streams = udf_add_files(&root, &written, &files)?;
        let image_bytes = udf_image_bytes(&image)?;
        drop(streams);
        (image_bytes, existing_names.len(), renamed)
    };
    super::burn(target, &image_bytes, authorize)?;
    Ok(BurnOutcome {
        file_count: existing_count + files.len(),
        renamed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{DraftInput, ExportSelection, FontConfig};
    use crate::optical_burn::{append_files, burn, read_existing};
    use crate::optical_image::{RenamedFile, build_merged_at};
    use std::collections::BTreeMap;
    use std::io::Read;
    use std::time::{Duration, Instant};

    #[test]
    #[ignore = "需要真实刻录机与可写的一次写入光盘；会写入测试会话"]
    fn real_drive_incremental_roundtrip() {
        let first = scan()
            .expect("扫描刻录机")
            .into_iter()
            .next()
            .expect("需要插入空白或可追加的一次写入光盘");
        if first.state == DiscState::Appendable {
            assert_eq!(
                first.format(),
                Some(DiscFormat::Iso9660Joliet),
                "需要插入空白光盘或 ISO 9660 / Joliet 可追加光盘"
            );
        }
        let existing = read_existing(&first).unwrap();
        println!(
            "initial state={:?} next_lba={} existing={} files",
            first.state,
            first.next_lba(),
            existing.len()
        );
        for (name, bytes) in &existing {
            println!(
                "  existing {:?} len={}",
                name.escape_debug().to_string(),
                bytes.len()
            );
        }
        let collision = existing
            .keys()
            .next()
            .cloned()
            .unwrap_or_else(|| "测试一.txt".to_string());
        let unique = format!(
            "测试新增-{}.txt",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis()
        );
        let incoming = BTreeMap::from([
            (collision.clone(), b"second session".to_vec()),
            (unique.clone(), "第二会话".as_bytes().to_vec()),
        ]);
        let built = build_merged_at(first.next_lba(), existing.clone(), incoming).unwrap();
        println!(
            "built image sectors={} files={} renamed={:?}",
            built.image.len() / 2048,
            built.file_count,
            built
                .renamed
                .iter()
                .map(|r| (
                    r.original.escape_debug().to_string(),
                    r.written.escape_debug().to_string()
                ))
                .collect::<Vec<_>>()
        );
        let collision_written = built
            .renamed
            .iter()
            .find(|r| r.original == collision)
            .map(|r| r.written.clone())
            .unwrap_or(collision.clone());
        burn(&first, &built.image, || Ok(())).unwrap();
        println!("burn ok");

        let deadline = Instant::now() + Duration::from_secs(30);
        let second = loop {
            std::thread::sleep(Duration::from_millis(500));
            if let Ok(drives) = scan()
                && let Some(drive) = drives.into_iter().find(|drive| drive.id == first.id)
                && drive.next_lba() > first.next_lba()
            {
                break drive;
            }
            assert!(Instant::now() < deadline, "等待光盘状态刷新超时");
        };
        println!(
            "after burn state={:?} next_lba={}",
            second.state,
            second.next_lba()
        );
        assert_eq!(second.state, DiscState::Appendable);
        let files = read_existing(&second).unwrap();
        println!("read back {} files", files.len());
        for (name, bytes) in &existing {
            assert_eq!(
                files.get(name).map(|value| &value[..]),
                Some(&bytes[..]),
                "旧文件丢失或被改动: {}",
                name.escape_debug()
            );
        }
        assert_eq!(
            files.get(&collision_written).map(|value| &value[..]),
            Some(&b"second session"[..])
        );
        assert_eq!(
            files.get(&unique).map(|value| &value[..]),
            Some("第二会话".as_bytes())
        );
        if collision_written != collision {
            assert_eq!(
                files.get(&collision).map(|value| &value[..]),
                existing.get(&collision).map(|value| &value[..])
            );
        }
        assert_eq!(files.len(), existing.len() + 2);
    }

    fn wait_for_next_lba(previous: &Drive) -> Drive {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            std::thread::sleep(Duration::from_millis(500));
            if let Ok(drives) = scan()
                && let Some(drive) = drives.into_iter().find(|drive| drive.id == previous.id)
                && drive.next_lba() > previous.next_lba()
            {
                return drive;
            }
            assert!(Instant::now() < deadline, "等待光盘状态刷新超时");
        }
    }

    fn renamed_pairs_to_items(renamed: &[(String, String)]) -> Vec<RenamedFile> {
        renamed
            .iter()
            .map(|(original, written)| RenamedFile {
                original: original.clone(),
                written: written.clone(),
            })
            .collect()
    }

    fn written_name(renamed: &[RenamedFile], original: &str) -> String {
        renamed
            .iter()
            .find(|item| item.original == original)
            .map(|item| item.written.clone())
            .unwrap_or_else(|| original.to_string())
    }

    fn check_disc_layer(
        previous: &BTreeMap<String, Zeroizing<Vec<u8>>>,
        read_back: &BTreeMap<String, Zeroizing<Vec<u8>>>,
        incoming: &BTreeMap<String, Vec<u8>>,
        renamed: &[RenamedFile],
    ) {
        for (name, bytes) in previous {
            let actual = read_back
                .get(name)
                .unwrap_or_else(|| panic!("旧文件丢失: {}", name.escape_debug()));
            assert_eq!(
                &actual[..],
                &bytes[..],
                "旧文件内容变化: {}",
                name.escape_debug()
            );
        }
        for (name, bytes) in incoming {
            let written = written_name(renamed, name);
            let actual = read_back
                .get(&written)
                .unwrap_or_else(|| panic!("新文件丢失: {}", written.escape_debug()));
            assert_eq!(
                &actual[..],
                bytes.as_slice(),
                "新文件内容不一致: {}",
                written.escape_debug()
            );
        }
        assert_eq!(read_back.len(), previous.len() + incoming.len());
    }

    fn validate_exported_on_disc(
        read_back: &BTreeMap<String, Zeroizing<Vec<u8>>>,
        incoming: &BTreeMap<String, Vec<u8>>,
        renamed: &[RenamedFile],
        title: &str,
    ) {
        for name in incoming.keys() {
            let written = written_name(renamed, name);
            let bytes = &read_back[&written];
            if name.ends_with(".pdf") {
                assert!(bytes.starts_with(b"%PDF-"), "PDF 头无效: {written}");
                assert!(
                    bytes.windows(5).any(|window| window == b"%%EOF"),
                    "PDF 尾无效: {written}"
                );
            } else if name.ends_with(".docx") || name.ends_with(".wps") {
                let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes[..])).unwrap();
                let mut xml = String::new();
                archive
                    .by_name("word/document.xml")
                    .unwrap()
                    .read_to_string(&mut xml)
                    .unwrap();
                assert!(xml.contains(title), "Word 正文缺少标题: {written}");
            } else if name.ends_with("-源码包.zip") {
                let stem = name.strip_suffix("-源码包.zip").unwrap();
                let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes[..])).unwrap();
                let mut markdown = String::new();
                archive
                    .by_name(&format!("{stem}.md"))
                    .unwrap()
                    .read_to_string(&mut markdown)
                    .unwrap();
                assert!(
                    markdown.contains(title),
                    "Markdown 源码包缺少标题: {written}"
                );
            }
        }
    }

    #[test]
    #[ignore = "需要真实刻录机与可写的一次写入光盘；会写入公文导出文档两次"]
    #[allow(clippy::field_reassign_with_default)]
    fn real_drive_exported_documents_incremental_roundtrip() {
        let title = "关于光盘追加导出测试的函";
        let mut input = DraftInput::default();
        input.profile.issuing_unit = "某某单位".into();
        input.profile.recipient = "某某部门".into();
        input.profile.responsible_unit = "办公室".into();
        input.profile.contact_person = "张三".into();
        input.profile.contact_phone = "010-12345678".into();
        let markdown = format!(
            "# {title}\n\n某某部门：\n\n为确保公文助手导出文档能够正常追加写入已有数据光盘，现就有关事项函告如下。\n\n一、请核对导出文件内容与文件名。\n\n二、追加写入不得覆盖光盘原有文件。\n\n特此函告。\n\n某某单位\n\n2026年12月21日"
        );
        let selection = ExportSelection {
            markdown: true,
            docx: true,
            wps: true,
            pdf: true,
            ..Default::default()
        };
        // 与界面「刻录」相同的导出路径：内存捕获、不落输出目录。
        let (result, captured) = mdx::memory_files::capture_outputs(|| {
            crate::app::widgets::export_and_compile(
                std::path::Path::new("media-export"),
                &input,
                &markdown,
                &selection,
                &[],
                &FontConfig::default(),
                &crate::models::NumberingConfig::default(),
                &crate::models::TransmitDefaults::default(),
                None,
                |_| {},
            )
        });
        let outcome = result.unwrap();
        assert!(
            outcome.compile_error.is_none(),
            "{:?}",
            outcome.compile_error
        );
        assert!(!captured.is_empty());
        let mut incoming = BTreeMap::new();
        for (path, bytes) in captured {
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            assert!(!bytes.is_empty(), "导出文件为空: {name}");
            assert!(
                name.chars().count() <= 64,
                "导出文件名超过 Joliet 上限: {name}"
            );
            println!(
                "exported {:?} len={}",
                name.escape_debug().to_string(),
                bytes.len()
            );
            assert!(incoming.insert(name, bytes).is_none(), "导出文件名重复");
        }
        assert!(incoming.keys().any(|name| name.ends_with(".pdf")));
        assert!(incoming.keys().any(|name| name.ends_with(".docx")));
        assert!(incoming.keys().any(|name| name.ends_with(".wps")));
        assert!(incoming.keys().any(|name| name.ends_with("-源码包.zip")));

        let first = scan()
            .expect("扫描刻录机")
            .into_iter()
            .next()
            .expect("需要插入空白或可追加的一次写入光盘");
        let existing = read_existing(&first).unwrap();
        println!(
            "initial state={:?} next_lba={} existing={} files",
            first.state,
            first.next_lba(),
            existing.len()
        );

        let first_built =
            build_merged_at(first.next_lba(), existing.clone(), incoming.clone()).unwrap();
        println!(
            "append #1 sectors={} files={} renamed={:?}",
            first_built.image.len() / 2048,
            first_built.file_count,
            first_built
                .renamed
                .iter()
                .map(|item| (
                    item.original.escape_debug().to_string(),
                    item.written.escape_debug().to_string()
                ))
                .collect::<Vec<_>>()
        );
        burn(&first, &first_built.image, || Ok(())).unwrap();
        let second = wait_for_next_lba(&first);
        assert_eq!(second.state, DiscState::Appendable);
        assert_eq!(second.format(), Some(DiscFormat::Iso9660Joliet));
        let after_first = read_existing(&second).unwrap();
        check_disc_layer(&existing, &after_first, &incoming, &first_built.renamed);
        validate_exported_on_disc(&after_first, &incoming, &first_built.renamed, title);
        println!(
            "append #1 read back {} files from disc, next_lba={}",
            after_first.len(),
            second.next_lba()
        );
        for (name, bytes) in &after_first {
            println!(
                "  disc {:?} len={}",
                name.escape_debug().to_string(),
                bytes.len()
            );
        }

        let second_built =
            build_merged_at(second.next_lba(), after_first.clone(), incoming.clone()).unwrap();
        assert_eq!(second_built.renamed.len(), incoming.len());
        println!(
            "append #2 sectors={} files={} renamed={:?}",
            second_built.image.len() / 2048,
            second_built.file_count,
            second_built
                .renamed
                .iter()
                .map(|item| (
                    item.original.escape_debug().to_string(),
                    item.written.escape_debug().to_string()
                ))
                .collect::<Vec<_>>()
        );
        burn(&second, &second_built.image, || Ok(())).unwrap();
        let third = wait_for_next_lba(&second);
        assert_eq!(third.state, DiscState::Appendable);
        let after_second = read_existing(&third).unwrap();
        check_disc_layer(
            &after_first,
            &after_second,
            &incoming,
            &second_built.renamed,
        );
        validate_exported_on_disc(&after_second, &incoming, &second_built.renamed, title);
        println!(
            "append #2 read back {} files from disc, next_lba={}",
            after_second.len(),
            third.next_lba()
        );
    }

    #[test]
    #[ignore = "需要已有 UDF 可追加光盘；会追加公文导出文档两次"]
    #[allow(clippy::field_reassign_with_default)]
    fn real_drive_udf_exported_documents_incremental_roundtrip() {
        let title = "关于 UDF 光盘追加导出测试的函";
        let mut input = DraftInput::default();
        input.profile.issuing_unit = "某某单位".into();
        input.profile.recipient = "某某部门".into();
        input.profile.responsible_unit = "办公室".into();
        input.profile.contact_person = "张三".into();
        input.profile.contact_phone = "010-12345678".into();
        let markdown = format!(
            "# {title}\n\n某某部门：\n\n为验证 UDF 可追加光盘的导出文档追加写入，现就有关事项函告如下。\n\n一、已有一会话文件必须保留。\n\n二、同名文件自动改名，不覆盖旧文件。\n\n特此函告。\n\n某某单位\n\n2026年12月21日"
        );
        let selection = ExportSelection {
            markdown: true,
            docx: true,
            wps: true,
            pdf: true,
            ..Default::default()
        };
        let (result, captured) = mdx::memory_files::capture_outputs(|| {
            crate::app::widgets::export_and_compile(
                std::path::Path::new("media-export"),
                &input,
                &markdown,
                &selection,
                &[],
                &FontConfig::default(),
                &crate::models::NumberingConfig::default(),
                &crate::models::TransmitDefaults::default(),
                None,
                |_| {},
            )
        });
        let outcome = result.unwrap();
        assert!(
            outcome.compile_error.is_none(),
            "{:?}",
            outcome.compile_error
        );
        let mut incoming = BTreeMap::new();
        for (path, bytes) in captured {
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            assert!(!bytes.is_empty(), "导出文件为空: {name}");
            println!(
                "exported {:?} len={}",
                name.escape_debug().to_string(),
                bytes.len()
            );
            assert!(incoming.insert(name, bytes).is_none(), "导出文件名重复");
        }

        let first = scan()
            .expect("扫描刻录机")
            .into_iter()
            .next()
            .expect("需要插入 UDF 可追加光盘");
        assert_eq!(first.state, DiscState::Appendable);
        assert_eq!(
            first.format(),
            Some(DiscFormat::Udf),
            "需要插入已有 UDF 会话的可追加光盘"
        );
        println!(
            "initial udf next_lba={} label={}",
            first.next_lba(),
            first.label()
        );
        let existing = read_existing(&first).unwrap();
        println!(
            "existing udf files={:?}",
            existing
                .keys()
                .map(|name| name.escape_debug().to_string())
                .collect::<Vec<_>>()
        );

        let outcome1 = append_files(&first, incoming.clone(), || Ok(())).unwrap();
        println!(
            "udf append #1 renamed={:?}",
            outcome1
                .renamed
                .iter()
                .map(|(o, w)| (o.escape_debug().to_string(), w.escape_debug().to_string()))
                .collect::<Vec<_>>()
        );
        let second = wait_for_next_lba(&first);
        assert_eq!(second.state, DiscState::Appendable);
        assert_eq!(second.format(), Some(DiscFormat::Udf));
        let after_first = read_existing(&second).unwrap();
        let renamed1 = renamed_pairs_to_items(&outcome1.renamed);
        check_disc_layer(&existing, &after_first, &incoming, &renamed1);
        validate_exported_on_disc(&after_first, &incoming, &renamed1, title);
        assert_eq!(after_first.len(), existing.len() + incoming.len());
        println!(
            "udf append #1 read back {} files from disc, next_lba={}",
            after_first.len(),
            second.next_lba()
        );
        for (name, bytes) in &after_first {
            println!(
                "  disc {:?} len={}",
                name.escape_debug().to_string(),
                bytes.len()
            );
        }

        let outcome2 = append_files(&second, incoming.clone(), || Ok(())).unwrap();
        assert_eq!(outcome2.renamed.len(), incoming.len());
        println!(
            "udf append #2 renamed={:?}",
            outcome2
                .renamed
                .iter()
                .map(|(o, w)| (o.escape_debug().to_string(), w.escape_debug().to_string()))
                .collect::<Vec<_>>()
        );
        let third = wait_for_next_lba(&second);
        assert_eq!(third.state, DiscState::Appendable);
        assert_eq!(third.format(), Some(DiscFormat::Udf));
        let after_second = read_existing(&third).unwrap();
        let renamed2 = renamed_pairs_to_items(&outcome2.renamed);
        check_disc_layer(&after_first, &after_second, &incoming, &renamed2);
        validate_exported_on_disc(&after_second, &incoming, &renamed2, title);
        assert_eq!(after_second.len(), after_first.len() + incoming.len());
        println!(
            "udf append #2 read back {} files from disc, next_lba={}",
            after_second.len(),
            third.next_lba()
        );
    }

    #[test]
    #[ignore = "需要已有 UDF 可追加光盘；只读取不写入"]
    fn real_drive_udf_detection_read() {
        let drive = scan()
            .expect("扫描刻录机")
            .into_iter()
            .next()
            .expect("需要插入已有 UDF 会话的可追加光盘");
        println!(
            "state={:?} format={:?} label={}",
            drive.state,
            drive.format(),
            drive.label()
        );
        assert_eq!(drive.state, DiscState::Appendable);
        assert_eq!(drive.format(), Some(DiscFormat::Udf));
        let files = read_existing(&drive).unwrap();
        println!(
            "udf files={:?}",
            files
                .keys()
                .map(|name| name.escape_debug().to_string())
                .collect::<Vec<_>>()
        );
        assert!(!files.is_empty());
    }
}
