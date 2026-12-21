# 已有数据光盘的增量写入设计

## 实施状态

- 已完成共享核心：最后一会话 ISO 9660 / Joliet 读取、文件合并、重名自动改名（`名称 (2).扩展名`
  递增，保持 Joliet 64 字符上限）、按盘上绝对 LBA 构建新会话镜像（`optical_image::build_merged_at`）。
- 已完成 Linux（libburn）：扫描空白/可追加盘、`burn_disc_get_msc1` 定位旧会话、`burn_read_data`
  读取旧文件、`disc_track_lba_nwa` 取下一会话地址、`multi = 1` 追加保持可追加状态、从新会话
  起始 LBA 回读校验。2026-12-21 已用真实刻录机 + DVD+R 验证：多次追加、合并旧文件与自动改名，
  并用 xorriso 读取最后一会话核对文件与绝对 LBA。
- 已完成 Windows（IMAPI2）扫描可追加盘、`NextWritableAddress`、`ForceMediaToBeClosed(false)`、
  用 `IDiscRecorder2Ex::SendCommandGetDataFromDevice` 发 READ(10) 原始扇区读取最后一会话
  （`StartAddressOfPreviousSession` + `optical_image::read_session`），全程内存、不依赖
  挂载卷；随后扩展为按最后一会话自动识别 ISO 9660 / Joliet 与 UDF 并选择追加方式。2026-12-21 已用真实刻录机（Lenovo GP70 Pro
  USB DVD 刻录机）+ DVD+R 真机验证：多次追加、保留旧文件、同名自动改名、写后保持可追加，
  并从新会话起始 LBA 回读校验全部文件；另用界面同一条内存导出链生成的公函 PDF / DOCX /
  WPS / Markdown 源码包连续追加两次，逐字节回读并由盘上数据验证 PDF 头尾、Word 正文标题与
  源码包内容，重名副本依次生成 `(2)`、`(3)`。2026-12-21 又用空白 DVD+R 验证首次写入保持可追加、
  再用同一条导出链追加一次：盘上六个会话依次衔接，Windows 资源管理器挂载最后一会话后能直接列出
  8 个文件，PDF 头尾、Word 正文与 Markdown 源码包内容均正确。另发现外来 UDF 多会话盘若被追加
  ISO 9660 会话，Windows 资源管理器仍挂载旧 UDF 会话；因此改为按最后一会话文件系统类型追加
  （UDF 盘继续写 UDF 会话），不再混写文件系统。自动识别落地后又用一张新的空白 CD-R 验证：
  首次写入被识别为 ISO 9660 / Joliet 可追加盘，连续追加两次共 8 个导出文件，Windows 资源管理器
  挂载 CDFS（卷标 `GONGWEN`）后全部可见，PDF / Word / Markdown 源码包内容校验通过。
- 已完成自动识别已有光盘类型：追加前读取最后一会话的卷描述符，区分 ISO 9660 / Joliet 与 UDF
  （同时存在时按 UDF 处理），设备标签显示文件系统类型，再选择对应追加方式。Linux 检测到 UDF
  会明确拒绝；Windows 走下面的 UDF 追加路径。
- 已完成 Windows UDF 追加（IMAPI2FS）：自动导入最后一会话 UDF 文件树，已有文件原样保留；
  新文件通过内存 `IStream` 添加，忽略大小写重名时自动改名为 `主名 (2).扩展名`；
  `IFileSystemImage` 以 `StageFiles(false)` 生成增量新会话镜像（不重写旧文件数据、不落暂存
  文件），再交给现有 IMAPI2 保持可追加写入与 FULL 回读校验。2026-12-21 真机用 UDF 可追加
  CD-R 验证：原有 UDF 文件保留，公函 PDF / DOCX / WPS / Markdown 源码包连续追加两次，第二次
  全部自动改名 `(2)`，应用内回读 12 个文件内容一致，Windows 资源管理器直接挂载最新会话并
  全部可见，盘上导出的 PDF 头尾、Word 正文与源码包内容均通过独立校验。Linux / macOS 暂不支持
  UDF 追加，遇到 UDF 盘会提示改用空白光盘。
- macOS 暂保持空白盘单会话写入，读取旧会话与追加待接入（需真机确认下一可写地址获取与校验回调地址）。
- 多会话 ISO 的重要格式点：新会话卷描述符里的目录/文件 extent 与路径表位置必须是**盘上绝对
  LBA**（新会话起始地址 + 会话内偏移），卷空间大小仍是本会话块数；已用 `xorriso -as mkisofs
  -C 0,2352` 与真实追加会话核对。

## 结论：原始实现不支持

当前实体光盘导出只接受空白一次写入介质（CD-R、DVD-R、DVD+R），并且每次写入都按单会话封盘：

- 平台扫描阶段直接淘汰非空白盘：
  - Windows `src/optical_burn/windows.rs` 要求 `MediaPhysicallyBlank == VARIANT_TRUE`；
  - Linux `src/optical_burn/linux.rs` 要求 `burn_disc_get_status == BURN_DISC_BLANK`；
  - macOS `src/optical_burn/macos.rs` 要求 `kDRDeviceMediaIsBlankKey == true`。
- 刻录阶段固定封盘：Windows `SetForceMediaToBeClosed(VARIANT_TRUE)`、Linux
  `burn_write_opts_set_multi(0)` 并在写后要求 `BURN_DISC_FULL`、macOS
  `kDRBurnAppendableKey = false`。
- 镜像生成 `src/optical_image.rs` 只接收一组平铺文件名，遇到忽略大小写或 Joliet 缩短后的重名
  直接报错，没有读取已有光盘内容、合并文件或自动重命名的能力；也没有 ISO 9660 / Joliet 读取器。
- 文档 `docs/optical-export.md` 已写明「实体盘目前支持空白 CD-R、DVD-R、DVD+R，单会话封盘」。

因此，**已经烧过数据（包括本程序以前烧录并封盘）的光盘目前不会被列为可用设备，也无法追加新文件**。
另外，以前由本程序写出的盘全部是封盘状态，即使盘上还有剩余容量也无法再追加；要支持增量，
第一会话起就必须把盘留在可追加状态。

## 目标与边界

目标：对尚未封盘、还有可写空间的一次写入光盘（CD-R / DVD-R / DVD+R），允许在保留原有文件的
前提下继续写入本次导出的文件；新文件与已有文件（以及同批新文件）重名时自动重命名，不覆盖旧文件。

边界：

- 只处理 ISO 9660 / Joliet 数据盘；优先用于本程序写出的平铺根目录盘。最后一会话若包含子目录、
  多区段文件、UDF-only、未知文件系统或不可读会话，增量写入直接拒绝并提示换空白盘，**不能把旧文件
  悄悄丢掉或把目录拍平**。目录树支持可作为后续独立阶段。
- 仅支持一次写入介质（不要把 DVD-RW / CD-RW 的擦写语义混进来）；已封盘、只读、损坏或容量不足的盘
  拒绝写入。
- 一次写入光盘不可真正修改或删除旧文件：追加同名文件等于新增一个自动改名后的副本；旧会话数据
  仍物理留在盘上（只是通常挂载最后一会话）。
- 不改变「明文出口」风险口径和「写入开始后失败按可能已有明文处置」的口径。

## 总体流程

1. **扫描**：平台层返回三种状态之一：空白可写、已有数据且可追加（带已有会话标识/剩余空间）、
   不可写（已封盘/不兼容/无介质）。设备列表保留可追加盘，并在标签上标出「可追加 · 已有 N 个文件」
   或剩余容量；不可写原因进入提示。
2. **读取最后一会话**：写入前在内存中读出最后一会话的 ISO 9660 / Joliet 文件树与文件内容
   （全部走内存，不落明文临时文件；缓冲区用 `Zeroizing`）。确认是受支持的平铺根目录结构，
   文件名、文件数、总大小均满足现有上限（`MAX_FILES = 4096`、`MAX_IMAGE_BYTES = 512 MiB`）。
   读不出来或结构不支持时，在授权/写入之前中止。
3. **合并与自动重命名**：把旧文件 + 本次新文件合并成新的文件集合；保留旧文件名不变，只重命名
   新文件。生成重命名清单供界面展示。详见下文。
4. **重建完整新会话镜像**：新会话必须包含旧文件 + 新文件。用现有 `optical_image::build` 风格的
   内存构建器生成完整 ISO 9660 + Joliet 镜像（地址相对于新会话起始扇区，符合多会话 ISO 约定；
   不依赖跨会话 extent 引用）。旧文件会重新写一遍，所以容量按「旧文件 + 新文件 + 目录/会话开销」
   校验，而不是只按新文件大小。
5. **容量与能力预检**：先比较镜像扇区数与平台报告的剩余可写扇区，并留出会话 lead-in/out、
   CD-R 最小轨 300 扇区、写入模式对齐等余量；写入前再让刻录库做一次预检，任何失败都在
   `authorize()` 之前返回。
6. **授权后追加写入**：以多会话方式把新镜像追加到光盘下一次可写地址，不覆盖已有会话。
   默认写后保持「可追加」（可选的显式封盘作为独立选项/后续操作）；回读校验新会话的镜像字节。
7. **结果展示**：完成后把实际文件名映射（哪些文件被自动改名为 `名称 (2).扩展名`）写入状态/导出
   记录；提示可能需要弹出光驱再装入，系统才会刷新最后一会话的挂载视图。

## 三平台差异与实现要点

| 事项 | Windows（IMAPI2） | Linux（libburn） | macOS（DiscRecording） |
| --- | --- | --- | --- |
| 判定空白/可追加 | `IDiscFormat2Data::get_MediaHeuristicallyBlank` 判断是否空白；`get_CurrentMediaStatus` 位掩码：`BLANK(0x2)`、`APPENDABLE(0x4)`、`FINAL_SESSION(0x8)`、`FINALIZED(0x4000)`、`UNSUPPORTED_MEDIA(0x8000)` 等。可追加要求未封盘且 `APPENDABLE` / 仍有 `FreeSectorsOnMedia > 0`。不能只看 `MediaPhysicallyBlank`。 | `burn_disc_get_status`：`BURN_DISC_BLANK(1)`、`BURN_DISC_APPENDABLE(3)`、`BURN_DISC_FULL(4)`（已封盘/只读）。可追加仅接受 `APPENDABLE`；并用 `burn_disc_get_multi_caps`（`multi_session`）确认当前介质/写入模式支持保持可追加。 | `kDRDeviceMediaInfoKey` 里 `kDRDeviceMediaIsBlankKey` 判断空白，`kDRDeviceMediaIsAppendableKey` 判断可追加（系统文档明确表示可以写新会话），`kDRDeviceMediaBlocksFreeKey` 为可用块数。|
| 剩余空间 | `get_TotalSectorsOnMedia`、`get_FreeSectorsOnMedia`（增量写入剩余扇区）、`get_NextWritableAddress`、`get_StartAddressOfPreviousSession`、`get_LastWrittenAddressOfPreviousSession`。 | `burn_disc_available_space(d, opts)`（带写入选项时估算更准），`burn_disc_get_msc1` 取最后一会话起始 LBA，`burn_disc_track_lba_nwa` / `_v2` 取下一可写地址。`burn_precheck_write` 做最终容量/能力检查。 | `kDRDeviceMediaBlocksFreeKey` 等媒体信息块数；同时以镜像块数上限校验。 |
| 读取已有会话 | 已实现：用 `IDiscRecorder2Ex::SendCommandGetDataFromDevice` 发 SCSI READ(10) 按 `StartAddressOfPreviousSession` 读取最后一会话，经 `optical_image::read_session` 解析 ISO 9660 / Joliet，全程内存。不使用系统挂载卷——真机发现混合 UDF 多会话盘会被 Windows 挂到旧 UDF 会话；非 ISO 9660 / Joliet 盘在写入前拒绝。 | 最完整：已 grab 的驱动机直接用 `burn_read_data` 按绝对 LBA 读取最后一会话；`burn_disc_get_msc1` 定位起始 LBA，再解析卷描述符/目录项/文件内容。无需挂载，也不受桌面 automounter 影响。 | DiscRecording 没有现成的 ISO 导入接口；可从系统挂载的最后一会话卷读取（用 `getmntinfo`/`statfs` 与设备 BSD 名匹配），或按 `/dev/rdiskN` 原始读取（受权限限制）。读不到就拒绝增量，提示挂载或换空白盘。 |
| 追加写入 | `SetForceMediaToBeClosed(VARIANT_FALSE)` 以保留后续追加；`SetForceOverwrite(VARIANT_FALSE)`；`Write(stream)` 写入新会话。不要再要求写后状态必须出现 `FINALIZED`（现有注释已说明很多盘只报 `WRITE_PROTECTED` 等位）。是否真的追加到 NWA 由 IMAPI 处理，写入前检查 `NextWritableAddress`/会话地址并做状态复核。 | `burn_write_opts_set_multi(opts, 1)` 让新会话写完后仍为 `APPENDABLE`；`burn_disc_add_session(..., POS_END)` 追加会话；`burn_write_opts_auto_write_type` 选择 TAO（DVD+R / sequential DVD-R 也走其支持的追加模式）。注意：DVD-R 在 SAO/DAO 模式下不能保持可追加，DVD-R DL 完全不支持多会话，CD-R 每轨有 300 扇区最小长度与 TAO run-out 余量。写后 `drive_re_assess`，按目标策略接受 `APPENDABLE`（保留追加）或 `FULL`（显式封盘）。 | `DRBurn` 属性 `kDRBurnAppendableKey = true`（写完仍可追加）、`kDRBurnOverwriteDiscKey = false`（不覆盖已有会话）、`kDRBurnVerifyDiscKey = true`。已有数据的盘只有在 `kDRDeviceMediaIsAppendableKey` 为真时才可追加；`DRBurnWriteLayout` 写入新会话。保留 `kDRBurnFailureActionNone`，媒体状态复核沿用现有 `inspect` 逻辑。 |
| 回读校验 | 保留 `IBurnVerification::FULL`；写后重新读取状态确认仍在可追加状态（或按选择已封盘）。 | 现有回读从 LBA 0 读整段镜像，追加时**必须改为从新会话起始 LBA 读**（写前记录 NWA / 写后重新 grab 用 `burn_disc_get_msc1` 确认），否则会读到上一会话而误报失败。 | 保留 `kDRBurnVerifyDiscKey` 与 `SourceGuard` 的 `prod`/`vrfy` 回调；需真机确认追加会话时回调地址是轨内相对地址还是盘上绝对地址，并据此校验 `verified == iso.len()`（必要时按起始会话地址换算）。 |
| 系统挂载/设备占用 | 读取挂载卷后要释放句柄再独占刻录机；IMAPI 独占失败时提示关闭资源管理器占用。 | libburn grab 可能与 automounter 冲突；读取后释放句柄，写入前重新 grab 并复核 `diskseq`/设备状态。 | 读取挂载卷后释放；DiscRecording 独占失败按现有错误提示处理。 |

此外：

- **第一次写入就要留余地**：当前空白盘路径默认封盘。为支持之后追加，需要在交付窗口提供「写入后允许继续追加（不封盘）」选项，或把默认改为不封盘；如果用户选封盘/需要最大化兼容老播放器，后续就不能再追加。已封盘旧盘只能换新盘。
- **会话开销**：重建完整镜像虽然只需写新会话的数据，但多会话每次有 lead-in/out 和轨对齐开销（CD 尤其明显，DVD 也有会话对齐余量）。容量校验要用平台真实剩余空间并留保守余量，最终以刻录库 `precheck` 失败为兜底，且在授权之前完成。
- **验证范围提醒**：三平台真实刻录机/盘片的「已有数据—追加第二会话—在 Windows/Linux/macOS 上挂载最后一会话并读回全部旧文件+新文件」都需真机验收；macOS 回调地址和 Windows IMAPI 追加行为是本设计里最需要先做硬件验证的两点。

## 名称合并与自动重命名规则

合并对象是「已有最后一会话的文件名集合」与「本次新文件集合」。旧文件名原样保留，不因冲突改名；
同批新文件之间也按同一规则去重。

1. 沿用现有 Joliet 名称校验与规范化：拒绝空名、首尾空白、结尾点、控制字符、Joliet 禁用字符
   `" * / : ; < > ? \ |`、系统保留名（`CON`/`PRN`/`AUX`/`NUL`/`COM1..9`/`LPT1..9` 等）以及非 BMP
   字符；超过 64 个字符时按现有 `joliet_name` 规则截短主名并保留扩展名。
2. 唯一性判据与现有 `optical_image::build` 一致：**规范化并截短后的显示名再做忽略大小写比较**
   （当前实现为 `to_uppercase()`），避免 Windows 大小写不敏感挂载时冲突。ISO 9660 主文件名仍按
   索引生成（`F{index:07}.{ext};1`），天然避免 8.3 冲突。
3. 冲突时只改新文件：按顺序尝试
   - `主名 (2).扩展名`
   - `主名 (3).扩展名`
   - ……
   直到在「旧文件 + 已接纳的新文件」集合中唯一。拆分扩展名用最后一个 `.`；无扩展名时直接
   `主名 (2)`；以点开头的隐藏文件按无扩展名处理，避免产生空主名。
4. 重命名必须在截短之前预留后缀空间：新总长度不得超过 64 字符（UTF-16 单元与字符数一致，
   因为只允许 BMP 字符）；超长时继续截短主名并清理尾部空格/点，再拼 ` (N)` 与扩展名；生成结果
   必须再次通过 `joliet_name`。同一基础名的 ` (2)` 本身也可能冲突（例如旧盘已有
   `报告 (2).pdf`），所以必须循环递增而不是只试一次。
5. 如果已有盘上旧文件彼此就存在忽略大小写冲突（外来盘可能是 `A.txt` 和 `a.txt`），不能替用户
   改旧文件名，直接拒绝增量并提示用空白盘。
6. 实际改名结果返回给调用方显示，例如「`报告.pdf` 已存在，本次写入为 `报告 (2).pdf`」，
   不静默改名。

实现上建议新增纯文本/纯内存的合并入口（例如 `optical_image::merge(existing, incoming)`），
输出完整新会话镜像和重命名清单；平台层只负责读旧会话与追加刻录，不在平台代码里处理名称规则。

## 界面与交互调整

- 设备扫描不再只找空白盘：返回空白盘、可追加盘（带已有文件数/占用/剩余空间）和不可用原因；
  已封盘或无法解析的盘显示明确原因而不是直接消失。
- 交付窗口的媒体说明补充：已有数据盘会保留旧文件、同名新文件自动重命名、旧会话不可删除；
  写入开始前展示合并后的文件数、总大小、自动改名清单以及是否保持可追加。
- 第一次写入增加「允许以后继续追加」选项（默认建议开启；与封盘选项互斥说明清楚）。
- 写入成功后提示刷新光盘挂载（可能需要弹出/重新装入）；导出历史记录实际写入的文件名与改名映射。

## 分阶段实施与验收

1. **核心纯逻辑**（无平台依赖）：ISO 9660 / Joliet 最后一会话读取解析、文件集合合并、
   自动重命名、重命名清单与单元测试（重名、大小写、截短、隐藏文件、旧盘冲突、旧盘含目录拒绝、
   容量/文件数超限）。测试夹具可用现有 `optical_image::build` 生成的内存镜像。
2. **Linux 追加**（最容易本地验证）：扫描接受 `APPENDABLE`、`msc1` + `burn_read_data` 读取、
   `multi=1` 追加、写后从新会话起始 LBA 回读校验；更新单元测试/文档。
3. **Windows IMAPI2 追加**：状态位解析、可用空间、追加写入（不强制封盘）、FULL 校验、
   挂载/原始卷读取已有文件；注意无明文临时文件约束。
4. **macOS DiscRecording 追加**：`kDRDeviceMediaIsAppendableKey`、`kDRBurnAppendableKey=true`、
   挂载卷/原始设备读取、验证回调地址；真机确认。
5. **界面与发布验收**：真机用非敏感中文文件名做「空白盘首次不封盘 → 追加同名文件自动改名 →
   再次追加 → 跨三平台挂载读取全部文件」；验证满盘/已封盘/只读/读失败/写入中断/授权取消，
   以及失败后按可能含明文处置的提示。

## 已知限制与待确认

- 已经封盘的旧盘无法追加；以前版本写出的盘全部已封盘。
- 一次写入盘不能覆盖或删除旧文件；同名文件会产生改名副本。
- 外来 UDF 盘目前只有 Windows 支持继续追加，且要求最后一会话为平铺根目录；Linux / macOS 遇到
  UDF 盘会拒绝并提示使用空白盘。含子目录、多区段文件或非 ISO / 非 UDF 的盘仍然拒绝，若产品
  需要再扩展目录树读取与构建。
- Windows IMAPI 的 `ImportFileSystem` 是否会在系统临时目录落明文、macOS 追加时校验回调地址含义、
  三平台 `FreeSectorsOnMedia` 与真实会话开销的差值，都需要真机验证后再定最终默认封盘策略。
