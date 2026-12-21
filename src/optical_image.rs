//! An in-memory, single-session data-disc image for exported documents.
//!
//! ISO 9660 (ECMA-119 sections 8 and 9) provides a flat 8.3 fallback tree.
//! The Joliet supplementary volume gives the same file extents their display names.
//! Existing sessions can be read back and merged into a new session image.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, anyhow, bail, ensure};
use zeroize::Zeroizing;

const BLOCK: usize = 2048;
pub(crate) const MAX_FILES: usize = 4096;
pub(crate) const MAX_IMAGE_BYTES: usize = 512 * 1024 * 1024;
const MIN_TRACK_BLOCKS: usize = 300;
const PRIMARY_DESCRIPTOR: usize = 16;
const JOLIET_DESCRIPTOR: usize = 17;
const DESCRIPTOR_TERMINATOR: usize = 18;
const PRIMARY_PATH: usize = 19;
const JOLIET_PATH: usize = 21;
const FIRST_DIRECTORY: usize = 23;
const DIRECTORY_DATE: [u8; 7] = [100, 1, 1, 0, 0, 0, 0];
const VOLUME_DATE: &[u8; 16] = b"2000010100000000";
const MAX_DIRECTORY_BYTES: usize = 4 * 1024 * 1024;
const READ_CHUNK_BLOCKS: usize = 32;

pub(crate) struct RenamedFile {
    pub(crate) original: String,
    pub(crate) written: String,
}

pub(crate) struct BuiltImage {
    pub(crate) image: Zeroizing<Vec<u8>>,
    pub(crate) renamed: Vec<RenamedFile>,
    pub(crate) file_count: usize,
}

/// Random-access sector reader used to inspect the last session of a disc.
pub(crate) trait SectorSource {
    /// Read `buf.len() / 2048` sectors starting at absolute disc LBA `lba`.
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<()>;
}

struct File {
    primary: Vec<u8>,
    joliet: Vec<u8>,
    /// 成品字节只在内存里；复制进镜像后立即清零，避免残留释放后的堆。
    bytes: Zeroizing<Vec<u8>>,
    sector: usize,
}

/// Build a data track from new files only. Duplicate names are auto-renamed.
#[cfg(test)]
pub(crate) fn build(files: BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    Ok(build_merged(BTreeMap::new(), files)?.image.to_vec())
}

/// Build a complete new-session image from the previous session's files plus
/// the files being exported now. Existing names are preserved; colliding new
/// names are auto-renamed as `主名 (2).扩展名`, `主名 (3).扩展名`, …
pub(crate) fn build_merged(
    existing: BTreeMap<String, Zeroizing<Vec<u8>>>,
    incoming: BTreeMap<String, Vec<u8>>,
) -> Result<BuiltImage> {
    build_merged_at(0, existing, incoming)
}

/// Build a new-session image whose on-disc extent addresses start at
/// `base_lba`. 多会话 ISO 9660 的目录项、根目录记录和路径表写的是盘上绝对
/// LBA，而卷空间大小仍是本会话自身的块数；空白盘与会覆盖卷的 IS903 用 0，
/// 追加光盘用平台给出的下一可写地址。
pub(crate) fn build_merged_at(
    base_lba: u64,
    existing: BTreeMap<String, Zeroizing<Vec<u8>>>,
    incoming: BTreeMap<String, Vec<u8>>,
) -> Result<BuiltImage> {
    let base_lba = u32::try_from(base_lba).context("光盘会话起始地址超出 ISO 9660 范围")?;
    ensure!(
        !existing.is_empty() || !incoming.is_empty(),
        "光盘文件数须在 1 至 {MAX_FILES} 之间"
    );
    ensure!(
        existing.len() + incoming.len() <= MAX_FILES,
        "光盘文件数须在 1 至 {MAX_FILES} 之间"
    );

    let mut seen = BTreeSet::new();
    let mut entries: Vec<(String, Zeroizing<Vec<u8>>)> = Vec::new();
    for (name, bytes) in existing {
        validate_existing_name(&name)?;
        ensure!(
            seen.insert(name.to_uppercase()),
            "光盘已有文件名在忽略大小写或缩短后冲突，请使用空白光盘"
        );
        entries.push((name, bytes));
    }

    let mut renamed = Vec::new();
    for (name, bytes) in incoming {
        let base = joliet_name(&name)?;
        let mut written = base.clone();
        let mut counter = 2u32;
        while seen.contains(&written.to_uppercase()) {
            written = renamed_joliet_name(&base, counter)?;
            counter = counter
                .checked_add(1)
                .context("光盘同名文件过多，无法自动重命名")?;
            ensure!(counter < 100_000, "光盘同名文件过多，无法自动重命名");
        }
        if written != base {
            renamed.push(RenamedFile {
                original: name.clone(),
                written: written.clone(),
            });
        }
        seen.insert(written.to_uppercase());
        entries.push((written, Zeroizing::new(bytes)));
    }

    let mut files = Vec::with_capacity(entries.len());
    for (index, (name, bytes)) in entries.into_iter().enumerate() {
        let joliet = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let extension: String = name
            .rsplit_once('.')
            .into_iter()
            .flat_map(|(_, suffix)| suffix.chars())
            .filter(char::is_ascii_alphanumeric)
            .take(3)
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let primary = if extension.is_empty() {
            format!("F{index:07};1")
        } else {
            format!("F{index:07}.{extension};1")
        };
        files.push(File {
            primary: primary.into_bytes(),
            joliet,
            bytes,
            sector: 0,
        });
    }

    let primary = tree(FIRST_DIRECTORY, files.iter().map(|f| f.primary.len()));
    let mut joliet_order = (0..files.len()).collect::<Vec<_>>();
    joliet_order.sort_unstable_by(|&left, &right| files[left].joliet.cmp(&files[right].joliet));
    let joliet = tree(
        primary.sector + primary.blocks,
        joliet_order.iter().map(|&index| files[index].joliet.len()),
    );

    let mut next_sector = joliet.sector + joliet.blocks;
    for file in &mut files {
        file.sector = next_sector;
        // Distinct extents also for empty files, with a reserved block to keep
        // each extent within the volume even when the last file is empty.
        let blocks = file.bytes.len().div_ceil(BLOCK).max(1);
        next_sector = next_sector
            .checked_add(blocks)
            .context("光盘镜像大小超限")?;
        ensure!(
            next_sector <= MAX_IMAGE_BYTES / BLOCK,
            "光盘镜像超过 {} MiB，请拆分导出",
            MAX_IMAGE_BYTES / (1024 * 1024)
        );
    }

    let volume_blocks = next_sector.max(MIN_TRACK_BLOCKS);
    let mut image = Zeroizing::new(Vec::new());
    image
        .try_reserve_exact(volume_blocks * BLOCK)
        .context("无法为光盘镜像分配内存")?;
    image.resize(volume_blocks * BLOCK, 0);

    write_volume(&mut image, primary, false, volume_blocks, base_lba);
    write_volume(&mut image, joliet, true, volume_blocks, base_lba);
    descriptor_header(sector(&mut image, DESCRIPTOR_TERMINATOR), 255);
    write_directory(
        &mut image,
        primary,
        base_lba,
        files.iter().map(|f| (f.primary.as_slice(), f)),
    );
    write_directory(
        &mut image,
        joliet,
        base_lba,
        joliet_order.iter().map(|&index| {
            let file = &files[index];
            (file.joliet.as_slice(), file)
        }),
    );
    let file_count = files.len();
    for file in files {
        let start = file.sector * BLOCK;
        image[start..start + file.bytes.len()].copy_from_slice(&file.bytes[..]);
    }

    Ok(BuiltImage {
        image,
        renamed,
        file_count,
    })
}

/// Read the flat-root files from the last session whose first track starts at
/// `session_lba`. Addresses inside the volume descriptors are session-relative.
pub(crate) fn read_session(
    source: &mut dyn SectorSource,
    session_lba: u64,
) -> Result<BTreeMap<String, Zeroizing<Vec<u8>>>> {
    let mut pvd = [0u8; BLOCK];
    source.read(
        offset_lba(session_lba, PRIMARY_DESCRIPTOR as u64)?,
        &mut pvd,
    )?;
    ensure!(
        pvd[0] == 1 && &pvd[1..6] == b"CD001" && pvd[6] == 1,
        "光盘已有数据不是 ISO 9660 格式，暂不支持追加写入，请使用空白光盘"
    );
    ensure!(
        read_both16(&pvd[128..132])? == BLOCK as u16,
        "光盘已有数据扇区大小不受支持"
    );
    let volume_blocks = read_both32(&pvd[80..88])?;
    ensure!(
        volume_blocks > 0 && volume_blocks <= (MAX_IMAGE_BYTES / BLOCK) as u32,
        "光盘已有内容超过 {} MiB，暂不支持追加写入，请使用空白光盘",
        MAX_IMAGE_BYTES / (1024 * 1024)
    );

    let mut svd = [0u8; BLOCK];
    source.read(offset_lba(session_lba, JOLIET_DESCRIPTOR as u64)?, &mut svd)?;
    let joliet = svd[0] == 2
        && &svd[1..6] == b"CD001"
        && svd[6] == 1
        && &svd[88..90] == b"%/"
        && matches!(svd[90], b'@' | b'C' | b'E');
    let volume = if joliet { &svd } else { &pvd };

    let root = &volume[156..190];
    ensure!(root[0] as usize >= 34, "光盘已有目录记录损坏");
    ensure!(root[25] & 0x02 != 0, "光盘已有根目录记录无效");
    let root_extent = read_both32(&root[2..10])?;
    let root_len = read_both32(&root[10..18])?;
    ensure!(root_len > 0, "光盘已有目录为空");
    let root_blocks = root_len.div_ceil(BLOCK as u32);
    let root_bytes = usize::try_from(root_blocks)
        .ok()
        .and_then(|blocks| blocks.checked_mul(BLOCK))
        .context("光盘已有目录过大")?;
    ensure!(
        root_bytes <= MAX_DIRECTORY_BYTES,
        "光盘已有目录过大，暂不支持追加写入"
    );
    let end = u64::from(root_extent)
        .checked_add(u64::from(root_blocks))
        .context("光盘已有目录范围无效")?;
    ensure!(
        u64::from(root_extent) >= session_lba
            && end <= offset_lba(session_lba, u64::from(volume_blocks))?,
        "光盘已有目录超出卷范围"
    );
    let mut directory = Zeroizing::new(vec![0u8; root_bytes]);
    source.read(u64::from(root_extent), &mut directory)?;

    let mut files = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut total_bytes = 0usize;
    let mut position = 0usize;
    let mut chunk = Zeroizing::new(vec![0u8; READ_CHUNK_BLOCKS * BLOCK]);
    while position < directory.len() {
        let length = directory[position] as usize;
        if length == 0 {
            position = (position / BLOCK + 1) * BLOCK;
            continue;
        }
        ensure!(
            length >= 34
                && position % BLOCK + length <= BLOCK
                && position + length <= directory.len(),
            "光盘已有目录记录损坏"
        );
        let record = &directory[position..position + length];
        position += length;

        let id_len = record[32] as usize;
        ensure!(33 + id_len <= length, "光盘已有目录记录损坏");
        let id = &record[33..33 + id_len];
        if id == [0] || id == [1] {
            continue;
        }
        let flags = record[25];
        if flags & 0x02 != 0 {
            bail!("光盘已有数据包含目录结构，暂不支持追加写入，请使用空白光盘");
        }
        ensure!(
            flags & !0x01 == 0,
            "光盘已有文件属性不受支持，请使用空白光盘"
        );
        ensure!(
            record[26] == 0 && record[27] == 0,
            "光盘已有文件使用交错存储，暂不支持追加写入"
        );
        ensure!(read_both16(&record[28..32])? == 1, "光盘已有文件卷序号异常");

        let extent = read_both32(&record[2..10])?;
        let length = read_both32(&record[10..18])?;
        let raw_name = if joliet {
            decode_joliet(id)?
        } else {
            decode_primary(id)?
        };
        // 有些软件会把 ISO 9660 版本后缀也写进 Joliet 名。
        let name = raw_name
            .strip_suffix(";1")
            .map(str::to_owned)
            .unwrap_or(raw_name);
        validate_existing_name(&name)?;
        ensure!(
            seen.insert(name.to_uppercase()),
            "光盘已有文件名在忽略大小写或缩短后冲突，请使用空白光盘"
        );
        ensure!(
            files.len() < MAX_FILES,
            "光盘已有文件数超过 {MAX_FILES} 个，暂不支持追加写入"
        );
        files.insert(
            name,
            read_extent(
                source,
                session_lba,
                volume_blocks,
                extent,
                length,
                &mut total_bytes,
                &mut chunk,
            )?,
        );
    }
    ensure!(!files.is_empty(), "光盘已有会话为空");
    Ok(files)
}

fn read_extent(
    source: &mut dyn SectorSource,
    session_lba: u64,
    volume_blocks: u32,
    extent: u32,
    length: u32,
    total_bytes: &mut usize,
    chunk: &mut [u8],
) -> Result<Zeroizing<Vec<u8>>> {
    let length = usize::try_from(length).context("光盘已有文件过大")?;
    *total_bytes = total_bytes
        .checked_add(length)
        .context("光盘已有文件总大小超限")?;
    ensure!(
        *total_bytes <= MAX_IMAGE_BYTES,
        "光盘已有文件超过 {} MiB，暂不支持追加写入，请使用空白光盘",
        MAX_IMAGE_BYTES / (1024 * 1024)
    );
    let blocks = u32::try_from(length.div_ceil(BLOCK)).context("光盘已有文件过大")?;
    let end = u64::from(extent)
        .checked_add(u64::from(blocks))
        .context("光盘已有文件范围无效")?;
    ensure!(
        end <= offset_lba(session_lba, u64::from(volume_blocks))?,
        "光盘已有文件超出卷范围"
    );
    let mut data = Zeroizing::new(Vec::new());
    data.try_reserve_exact(length)
        .context("无法为读取光盘文件分配内存")?;
    data.resize(length, 0);
    let mut done = 0usize;
    let mut lba = u64::from(extent);
    while done < length {
        let remaining = length - done;
        let blocks = remaining.div_ceil(BLOCK).min(chunk.len() / BLOCK);
        let read_bytes = blocks * BLOCK;
        let target = &mut chunk[..read_bytes];
        source.read(lba, target)?;
        let copy = remaining.min(read_bytes);
        data[done..done + copy].copy_from_slice(&target[..copy]);
        done += copy;
        lba = lba.checked_add(blocks as u64).context("光盘文件地址溢出")?;
    }
    Ok(data)
}

fn offset_lba(base: u64, offset: u64) -> Result<u64> {
    base.checked_add(offset).context("光盘地址溢出")
}

fn read_both16(bytes: &[u8]) -> Result<u16> {
    let little = u16::from_le_bytes(bytes[..2].try_into()?);
    let big = u16::from_be_bytes(bytes[2..4].try_into()?);
    ensure!(little == big, "光盘卷信息前后端不一致");
    Ok(little)
}

fn read_both32(bytes: &[u8]) -> Result<u32> {
    let little = u32::from_le_bytes(bytes[..4].try_into()?);
    let big = u32::from_be_bytes(bytes[4..8].try_into()?);
    ensure!(little == big, "光盘卷信息前后端不一致");
    Ok(little)
}

fn decode_joliet(id: &[u8]) -> Result<String> {
    ensure!(id.len().is_multiple_of(2), "光盘已有文件名编码无效");
    let mut name = String::new();
    for pair in id.as_chunks::<2>().0 {
        let unit = u16::from_be_bytes(*pair);
        let ch =
            char::from_u32(u32::from(unit)).ok_or_else(|| anyhow!("光盘已有文件名编码无效"))?;
        name.push(ch);
    }
    ensure!(!name.is_empty(), "光盘已有文件名为空");
    Ok(name)
}

fn decode_primary(id: &[u8]) -> Result<String> {
    let text = std::str::from_utf8(id).context("光盘已有 8.3 文件名编码不受支持")?;
    let name = text.split(';').next().unwrap_or(text);
    let name = name.trim_end_matches('.');
    ensure!(!name.is_empty(), "光盘已有文件名为空");
    Ok(name.to_owned())
}

fn validate_joliet_encoding(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.trim() == name
            && !name.ends_with('.')
            && name.chars().all(|c| {
                u32::from(c) <= 0xFFFF
                    && !c.is_control()
                    && !matches!(
                        c,
                        '\u{fffe}'
                            | '\u{ffff}'
                            | '"'
                            | '*'
                            | '/'
                            | ':'
                            | ';'
                            | '<'
                            | '>'
                            | '?'
                            | '\\'
                            | '|'
                    )
            }),
        "光盘文件名含 Joliet 不支持的字符，请改名后重试"
    );
    Ok(())
}

fn validate_existing_name(name: &str) -> Result<()> {
    validate_joliet_encoding(name)
        .with_context(|| format!("光盘已有文件名不符合 Joliet 要求：{name}"))?;
    ensure!(
        name.chars().count() <= 64,
        "光盘已有文件名超过 Joliet 长度上限：{name}"
    );
    Ok(())
}

pub(crate) fn joliet_name(name: &str) -> Result<String> {
    validate_joliet_encoding(name)?;
    let name = if name.chars().count() > 64 {
        let (stem, extension) = name
            .rsplit_once('.')
            .filter(|(stem, suffix)| !stem.is_empty() && suffix.chars().count() <= 16)
            .map_or((name, ""), |(stem, _)| (stem, &name[stem.len()..]));
        let shortened: String = stem.chars().take(64 - extension.chars().count()).collect();
        format!("{}{extension}", shortened.trim_end_matches([' ', '.']))
    } else {
        name.to_owned()
    };
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let legacy_port = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        });
    ensure!(
        !legacy_port && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL"),
        "文件名为系统保留名称，请改名后重试"
    );
    Ok(name)
}

pub(crate) fn renamed_joliet_name(base: &str, counter: u32) -> Result<String> {
    let suffix = format!(" ({counter})");
    let (stem, extension) = match base.rsplit_once('.') {
        Some((stem, suffix)) if !stem.is_empty() && !suffix.is_empty() => {
            let ext = format!(".{suffix}");
            if ext.chars().count() <= 17 {
                (stem, ext)
            } else {
                (base, String::new())
            }
        }
        _ => (base, String::new()),
    };
    let fixed = suffix.chars().count() + extension.chars().count();
    ensure!(fixed < 64, "光盘文件名过长，无法自动重命名");
    let available = 64 - fixed;
    let shortened: String = stem.chars().take(available).collect();
    let shortened = shortened.trim_end_matches([' ', '.']).trim_end();
    ensure!(!shortened.is_empty(), "光盘文件名过长，无法自动重命名");
    let candidate = format!("{shortened}{suffix}{extension}");
    validate_joliet_encoding(&candidate)?;
    let stem = candidate
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let legacy_port = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        });
    ensure!(
        !legacy_port && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL"),
        "文件名为系统保留名称，请改名后重试"
    );
    Ok(candidate)
}

#[derive(Clone, Copy)]
struct Directory {
    sector: usize,
    blocks: usize,
}

fn record_size(identifier: usize) -> usize {
    (33 + identifier).next_multiple_of(2)
}

fn entry_offset(offset: usize, len: usize) -> usize {
    if offset % BLOCK + len > BLOCK {
        offset.next_multiple_of(BLOCK)
    } else {
        offset
    }
}

fn tree(sector: usize, names: impl Iterator<Item = usize>) -> Directory {
    let bytes = names.fold(2 * record_size(1), |offset, name| {
        let len = record_size(name);
        entry_offset(offset, len) + len
    });
    Directory {
        sector,
        blocks: bytes.div_ceil(BLOCK),
    }
}

fn both16(dst: &mut [u8], value: u16) {
    dst[..2].copy_from_slice(&value.to_le_bytes());
    dst[2..4].copy_from_slice(&value.to_be_bytes());
}

fn both32(dst: &mut [u8], value: usize) {
    // Layout and byte lengths are bounded by MAX_IMAGE_BYTES.
    let value = value as u32;
    dst[..4].copy_from_slice(&value.to_le_bytes());
    dst[4..8].copy_from_slice(&value.to_be_bytes());
}

fn sector(image: &mut [u8], index: usize) -> &mut [u8] {
    &mut image[index * BLOCK..(index + 1) * BLOCK]
}

fn descriptor_header(dst: &mut [u8], kind: u8) {
    dst[..7].copy_from_slice(&[kind, b'C', b'D', b'0', b'0', b'1', 1]);
}

fn write_volume(image: &mut [u8], root: Directory, joliet: bool, blocks: usize, base_lba: u32) {
    let (descriptor, path, kind) = if joliet {
        (JOLIET_DESCRIPTOR, JOLIET_PATH, 2)
    } else {
        (PRIMARY_DESCRIPTOR, PRIMARY_PATH, 1)
    };
    let path_lba = base_lba as usize + path;
    let root_lba = base_lba as usize + root.sector;
    let dst = sector(image, descriptor);
    descriptor_header(dst, kind);
    for field in [
        8..40,
        40..72,
        190..318,
        318..446,
        446..574,
        574..702,
        702..739,
        739..776,
        776..813,
    ] {
        if joliet {
            for pair in dst[field].as_chunks_mut::<2>().0 {
                pair[1] = b' ';
            }
        } else {
            dst[field].fill(b' ');
        }
    }
    let label = "GONGWEN";
    if joliet {
        for (pair, unit) in dst[40..72]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(label.encode_utf16())
        {
            pair.copy_from_slice(&unit.to_be_bytes());
        }
        dst[88..91].copy_from_slice(b"%/E");
    } else {
        dst[40..40 + label.len()].copy_from_slice(label.as_bytes());
    }
    both32(&mut dst[80..88], blocks);
    both16(&mut dst[120..124], 1);
    both16(&mut dst[124..128], 1);
    both16(&mut dst[128..132], BLOCK as u16);
    both32(&mut dst[132..140], 10); // Root is the only path table entry.
    dst[140..144].copy_from_slice(&(path_lba as u32).to_le_bytes());
    dst[148..152].copy_from_slice(&((path_lba + 1) as u32).to_be_bytes());
    record(
        &mut dst[156..190],
        &[0],
        root_lba,
        root.blocks * BLOCK,
        true,
    );
    dst[813..829].copy_from_slice(VOLUME_DATE);
    dst[830..846].copy_from_slice(VOLUME_DATE);
    dst[847..863].fill(b'0'); // No expiration.
    dst[864..880].copy_from_slice(VOLUME_DATE);
    dst[881] = 1;

    let little = sector(image, path);
    little[0] = 1;
    little[2..6].copy_from_slice(&(root_lba as u32).to_le_bytes());
    little[6..8].copy_from_slice(&1u16.to_le_bytes());

    let big = sector(image, path + 1);
    big[0] = 1;
    big[2..6].copy_from_slice(&(root_lba as u32).to_be_bytes());
    big[6..8].copy_from_slice(&1u16.to_be_bytes());
}

fn record(dst: &mut [u8], name: &[u8], start: usize, size: usize, directory: bool) {
    dst[0] = dst.len() as u8;
    both32(&mut dst[2..10], start);
    both32(&mut dst[10..18], size);
    dst[18..25].copy_from_slice(&DIRECTORY_DATE);
    dst[25] = if directory { 2 } else { 0 };
    both16(&mut dst[28..32], 1);
    dst[32] = name.len() as u8;
    dst[33..33 + name.len()].copy_from_slice(name);
}

fn write_directory<'a>(
    image: &mut [u8],
    root: Directory,
    base_lba: u32,
    files: impl Iterator<Item = (&'a [u8], &'a File)>,
) {
    let start = root.sector * BLOCK;
    let size = root.blocks * BLOCK;
    let dst = &mut image[start..start + size];
    let special = record_size(1);
    let root_lba = base_lba as usize + root.sector;
    record(&mut dst[..special], &[0], root_lba, size, true);
    record(&mut dst[special..2 * special], &[1], root_lba, size, true);

    let mut offset = 2 * special;
    for (name, file) in files {
        let len = record_size(name.len());
        offset = entry_offset(offset, len);
        record(
            &mut dst[offset..offset + len],
            name,
            base_lba as usize + file.sector,
            file.bytes.len(),
            false,
        );
        offset += len;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SliceSource<'a>(&'a [u8]);

    impl SectorSource for SliceSource<'_> {
        fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<()> {
            ensure!(
                !buf.is_empty() && buf.len().is_multiple_of(BLOCK),
                "读取缓冲区无效"
            );
            let start = usize::try_from(lba)
                .ok()
                .and_then(|lba| lba.checked_mul(BLOCK))
                .context("读取地址溢出")?;
            let end = start.checked_add(buf.len()).context("读取地址溢出")?;
            ensure!(end <= self.0.len(), "读取超出镜像范围");
            buf.copy_from_slice(&self.0[start..end]);
            Ok(())
        }
    }

    fn parse(image: &[u8], session_lba: u64) -> Result<BTreeMap<String, Zeroizing<Vec<u8>>>> {
        let mut source = SliceSource(image);
        read_session(&mut source, session_lba)
    }

    #[test]
    fn joliet_directory_crosses_block_boundaries_and_shares_file_extents() {
        let inputs: BTreeMap<_, _> = (0u8..48)
            .map(|index| {
                (
                    format!("{index:02}号文件.pdf"),
                    vec![index; usize::from(index) * 111],
                )
            })
            .collect();
        let image = build(inputs.clone()).unwrap();

        let pvd = &image[PRIMARY_DESCRIPTOR * BLOCK..][..BLOCK];
        let svd = &image[JOLIET_DESCRIPTOR * BLOCK..][..BLOCK];
        assert_eq!(&svd[..7], b"\x02CD001\x01");
        assert_eq!(&svd[88..91], b"%/E");
        let read32 = |bytes: &[u8]| u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        assert_eq!(read32(&svd[80..]), image.len() / BLOCK);
        let file_records = |volume: &[u8]| {
            let root = read32(&volume[158..]) * BLOCK;
            let end = root + read32(&volume[166..]);
            let mut offset = root + 68; // "." and ".."
            let mut entries = Vec::new();
            while offset < end {
                let length = usize::from(image[offset]);
                if length == 0 {
                    offset = (offset + 1).next_multiple_of(BLOCK);
                    continue;
                }
                assert!((offset % BLOCK) + length <= BLOCK);
                let entry = &image[offset..offset + length];
                entries.push((
                    read32(&entry[2..]),
                    read32(&entry[10..]),
                    &entry[33..33 + usize::from(entry[32])],
                ));
                offset += length;
            }
            entries
        };
        let primary = file_records(pvd);
        let joliet = file_records(svd);
        assert_eq!(primary.len(), inputs.len());
        assert_eq!(joliet.len(), inputs.len());
        for (((p_start, p_len, _), (j_start, j_len, id)), (name, bytes)) in
            primary.into_iter().zip(joliet).zip(inputs)
        {
            assert_eq!((p_start, p_len), (j_start, j_len));
            assert!(
                name.encode_utf16()
                    .flat_map(u16::to_be_bytes)
                    .eq(id.iter().copied())
            );
            assert_eq!(&image[j_start * BLOCK..][..j_len], &bytes);
        }
    }

    #[test]
    fn shortens_long_names_and_auto_renames_collisions() {
        let long = format!("{}.docx", "文".repeat(80));
        let expected = format!("{}.docx", "文".repeat(59));
        assert_eq!(joliet_name(&long).unwrap(), expected);
        let built = build_merged(
            BTreeMap::new(),
            BTreeMap::from([(expected.clone(), vec![1]), (long.clone(), vec![2])]),
        )
        .unwrap();
        assert_eq!(built.renamed.len(), 1);
        assert_eq!(built.renamed[0].original, long);
        let parsed = parse(&built.image, 0).unwrap();
        assert_eq!(parsed.len(), 2);
        assert!(parsed.contains_key(&expected));
        let renamed = &built.renamed[0].written;
        assert!(renamed.chars().count() <= 64);
        assert!(renamed.ends_with(" (2).docx"));
        assert_eq!(&parsed[renamed][..], &[2]);
        assert!(
            build_merged(
                BTreeMap::new(),
                BTreeMap::from([("draft.pdf".into(), vec![]), ("DRAFT.PDF".into(), vec![]),]),
            )
            .unwrap()
            .renamed
            .len()
                == 1
        );
        assert!(
            build_merged(
                BTreeMap::new(),
                BTreeMap::from([("../稿件.pdf".into(), vec![])]),
            )
            .is_err()
        );
    }

    #[test]
    fn merges_existing_files_and_renames_colliding_new_names() {
        let existing = BTreeMap::from([
            (
                "报告.pdf".to_owned(),
                Zeroizing::new(b"old-report".to_vec()),
            ),
            (
                "报告 (2).pdf".to_owned(),
                Zeroizing::new(b"old-report-2".to_vec()),
            ),
        ]);
        let built = build_merged(
            existing,
            BTreeMap::from([
                ("报告.pdf".into(), b"new-report".to_vec()),
                ("通知.txt".into(), b"notice".to_vec()),
            ]),
        )
        .unwrap();
        assert_eq!(built.file_count, 4);
        assert_eq!(built.renamed.len(), 1);
        assert_eq!(built.renamed[0].original, "报告.pdf");
        assert_eq!(built.renamed[0].written, "报告 (3).pdf");
        let parsed = parse(&built.image, 0).unwrap();
        assert_eq!(&parsed["报告.pdf"][..], b"old-report");
        assert_eq!(&parsed["报告 (2).pdf"][..], b"old-report-2");
        assert_eq!(&parsed["报告 (3).pdf"][..], b"new-report");
        assert_eq!(&parsed["通知.txt"][..], b"notice");
    }

    #[test]
    fn reads_a_session_at_a_nonzero_lba_with_absolute_extents() {
        let inputs = BTreeMap::from([
            ("空文件.txt".to_owned(), Vec::new()),
            (
                "多块.bin".to_owned(),
                (0..9000u32).map(|n| n as u8).collect(),
            ),
        ]);
        let session_lba = 123u64;
        let built = build_merged_at(session_lba, BTreeMap::new(), inputs.clone()).unwrap();
        let mut disc = vec![0u8; (session_lba as usize + built.image.len() / BLOCK) * BLOCK];
        let start = session_lba as usize * BLOCK;
        disc[start..start + built.image.len()].copy_from_slice(&built.image);
        let pvd = &disc[(session_lba as usize + PRIMARY_DESCRIPTOR) * BLOCK..][..BLOCK];
        let root_extent = u32::from_le_bytes(pvd[158..162].try_into().unwrap());
        assert!(root_extent as u64 > session_lba);
        let parsed = parse(&disc, session_lba).unwrap();
        assert_eq!(parsed.len(), inputs.len());
        for (name, bytes) in inputs {
            assert_eq!(&parsed[&name][..], &bytes[..]);
        }
    }

    #[test]
    fn reader_rejects_wrong_magic_and_corrupt_volume() {
        let mut bad = SliceSource(&[0u8; 18 * BLOCK]);
        assert!(read_session(&mut bad, 0).is_err());
        let image = build(BTreeMap::from([("a.txt".into(), vec![1])])).unwrap();
        let mut corrupt = image.clone();
        corrupt[PRIMARY_DESCRIPTOR * BLOCK + 80] ^= 0xff;
        assert!(parse(&corrupt, 0).is_err());
    }
}
