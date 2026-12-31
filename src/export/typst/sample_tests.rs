//! 公文 Typst 样张与回归测试。
//!
//! 样张：各文种（含附件、横页、联合发文、份号、花脸稿）排一遍，PDF 与模板数据落到
//! `tmp/typst-samples/<用例>/`，改模板后目视检查用。依赖本机随包字体，默认忽略：
//!
//! ```text
//! cargo test --locked typst_samples -- --ignored --nocapture
//! ```
//!
//! 其余几条（每个文种都排得出、插图、生僻字、专用粗体）不依赖外部文件，常规运行。

use std::path::{Path, PathBuf};

use crate::models::{
    DraftInput, FontConfig, JointContact, JointIssuanceMode, LetterVersion, NumberingConfig,
    StyleMode, TemplateKind, TemplateProfile,
};
use crate::units::UnitDisplay;
use crate::visual_diff::ElementMarks;

struct Case {
    name: &'static str,
    kind: TemplateKind,
    markdown: String,
    tweak: fn(&mut DraftInput),
}

fn base_input(kind: TemplateKind) -> DraftInput {
    let mut input = DraftInput {
        kind,
        profile: TemplateProfile::for_kind(kind),
        ..Default::default()
    };
    let p = &mut input.profile;
    p.issuing_unit = "某某市民政局".into();
    p.department_code = "某民函".into();
    p.document_year = "2026".into();
    p.document_number = "18".into();
    p.recipient = "各区民政局".into();
    p.copies_to = "市财政局".into();
    p.responsible_unit = "养老服务处".into();
    p.contact_person = "张三".into();
    p.contact_phone = "010-12345678".into();
    p.reporting_leaders = "王局长".into();
    p.security_level = "秘密".into();
    p.security_period = "1年".into();
    input.date = "2026年9月30日".into();
    input
}

const BODY: &str = "# 关于加快推进全市社区养老服务设施提质改造工作的通知

<!-- [正文] -->

## 工作目标

今年以来，我局会同各区民政部门对全市社区养老服务设施开展了全面摸排，**共排查社区养老服务站点312个**，其中设施老化、功能不全、专业服务人员不足的站点占比较高，难以满足老年人日益增长的多样化服务需求（摸排数据截至2026年8月31日）。

### 总体要求

到2026年底，全市社区养老服务设施全部完成提质改造，服务能力明显提升。

## 工作措施

经测算，完成全部站点提质改造共需专项经费860万元，其中设施适老化改造520万元，护理人员培训140万元，智慧养老服务平台建设200万元。

1. 各区于3月底前完成辖区站点摸底；
2. 4月至9月集中实施改造；
3. 10月起组织第三方验收评估。
";

const CELL_BREAKS: &str = "# 关于报送社区养老服务站点联络人信息的通知

<!-- [正文] -->

各站点联络人信息见下表。

| 序号 | 站点 | 联系人 | 联系方式<br>（办公 / 手机） | 说明 |
| --- | --- | --- | --- | --- |
| 1 | 东城街道<br>第一服务站 | 张三<br>李四 | 010-12345678<br>13800000000 | 设施改造已完成，待验收。<br>验收后恢复日托服务。 |
| 2 | 西城街道服务站 | 王五 | 010-87654321 | 正在改造。 |
";

const SHORT: &str = "# 关于申请拨付社区养老服务专项经费的请示

<!-- [正文] -->

妥否，请批示。
";

const WITH_ATTACHMENT: &str = "# 关于印发社区养老服务设施改造任务分解表的通知

<!-- [正文] -->

现将任务分解表印发给你们，请认真贯彻落实。

<!-- [附件] -->

# 社区养老服务设施改造任务分解表

| 序号 | 区域 | 改造内容 | 完成时限 |
| --- | --- | --- | --- |
| 1 | 东城区 | 无障碍通道、扶手、呼叫系统 | 2026年6月 |
| 2 | 西城区 | 助浴间、适老化卫生间 | 2026年8月 |
";

/// 表题 / 图题样张：表前表题、Mermaid 图题、位图图题、无题注表不占号、表后表题兜底。
/// 预期编号：表 1 任务分解、图 1 改造流程、图 2 站点分布、表 2 经费安排。
const CAPTIONS: &str = r#"# 关于印发社区养老服务设施改造任务分解表的通知

<!-- [正文] -->

现将任务分解表印发给你们，请认真贯彻落实。

表：2026年改造任务分解表

| 序号 | 区域 | 改造内容 | 完成时限 |
| --- | --- | --- | --- |
| 1 | 东城区 | 无障碍通道、扶手、呼叫系统 | 2026年6月 |
| 2 | 西城区 | 助浴间、适老化卫生间 | 2026年8月 |

改造流程见下图。

```mermaid
flowchart LR
  A[摸排] --> B[改造] --> C[验收]
```
图：设施提质改造流程

站点分布见下图。

![站点分布示意图](images/chart.png)

下表没有表题，不编号。

| 项目 | 数量 |
| --- | --- |
| 站点 | 312 |

| 项目 | 金额 |
| --- | --- |
| 适老化改造 | 520万元 |

表：经费安排表

特此通知。
"#;

const LANDSCAPE: &str = "# 关于印发提质改造任务分解表的通知

<!-- [正文] -->

<!-- [居中] -->
**附表说明**

现将任务分解表印发给你们。

<!-- [附件] -->

# 全市社区养老服务设施提质改造任务分解表及各区责任单位联系人名单

| 序号 | 区域 | 站点 | 改造内容 | 设施适老化 | 人员配备 | 智慧平台 | 资金来源 | 责任单位 | 联系人 | 完成时限 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | 东城区 | 东华门站 | 无障碍通道、扶手、呼叫系统 | 是 | 4人 | 接入 | 市级补助 | 东城区民政局 | 张三 | 2026年6月 |
| 2 | 西城区 | 月坛站 | 助浴间、适老化卫生间 | 是 | 3人 | 接入 | 区级配套 | 西城区民政局 | 李四 | 2026年8月 |
";

fn phone_record_input(input: &mut DraftInput) {
    input.phone_record = crate::models::PhoneRecordMetadata {
        institution: "某某市民政局".into(),
        caller_unit: "市政府办公室".into(),
        caller_phone: "010-87654321".into(),
        caller_person: "李四　科长".into(),
        call_time: "2026年10月8日14时30分".into(),
        suggestion: "建议由分管负责同志参会。\n请办公室做好会前准备。".into(),
    };
}

/// 附件正文排到恰好占满第 3 页、放不下版记的长度（逐行加长实测出的临界点）。
fn record_pushed_markdown() -> String {
    let mut md = String::from(
        "# 关于申请拨付社区养老服务专项经费的请示

<!-- [正文] -->

正文。

         <!-- [附件] -->

# 附件标题

",
    );
    for i in 0..19 {
        md.push_str(&format!(
            "附件第{i}段，今年以来。

"
        ));
    }
    md
}

/// 多行表头样张：表格足够长，跨页时看两行表头是否整组重复。
fn multi_header_markdown() -> String {
    let mut md = String::from(
        "# 关于社区养老服务专项经费执行情况的报告

<!-- [正文] -->

现将经费执行情况报告如下。

| 单位 | 2025年 || 2026年 || 备注 |
| ^^ | 计划数 | 完成数 | 计划数 | 完成数 | ^^ |
| --- | --- | --- | --- | --- | --- |
",
    );
    for i in 1..=30 {
        md.push_str(&format!(
            "| 第{i}街道 | {i}0 | {i}5 | {i}2 | {i}1 | |
"
        ));
    }
    md.push_str(
        "
特此报告。

<!-- [附件] -->

# 经费明细表

附件正文。
",
    );
    md
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "letter",
            kind: TemplateKind::OfficialLetter,
            markdown: BODY.into(),
            tweak: |_| {},
        },
        Case {
            name: "letter-attachment",
            kind: TemplateKind::OfficialLetter,
            markdown: WITH_ATTACHMENT.into(),
            tweak: |_| {},
        },
        Case {
            // 单元格内 `<br>` 换行：居左、居中、姓名列、表头各一处，与预览、Word 对照。
            name: "letter-cell-breaks",
            kind: TemplateKind::OfficialLetter,
            markdown: CELL_BREAKS.into(),
            tweak: |_| {},
        },
        Case {
            // 表题 / 图题：全文流水编号，位图在下方临时生成，另出 Word 与逐页图对照。
            name: "letter-captions",
            kind: TemplateKind::OfficialLetter,
            markdown: CAPTIONS.into(),
            tweak: |_| {},
        },
        Case {
            name: "letter-record-note-wrap",
            kind: TemplateKind::OfficialLetter,
            markdown: SHORT.into(),
            tweak: |input| {
                input.profile.copies_to = "市财政局、市发展和改革委员会、市卫生健康委员会".into();
            },
        },
        Case {
            name: "letter-record-copies-wrap",
            kind: TemplateKind::OfficialLetter,
            markdown: SHORT.into(),
            tweak: |input| {
                input.profile.copies_to = "市财政局、市发展和改革委员会、市卫生健康委员会、市人力资源和社会保障局、市住房和城乡建设局".into();
            },
        },
        Case {
            // 附件恰好排满一页：版记挤到下一页时仍贴版心底；另出 Word 供对照。
            name: "letter-record-pushed",
            kind: TemplateKind::OfficialLetter,
            markdown: record_pushed_markdown(),
            tweak: |_| {},
        },
        Case {
            name: "letter-preview-duplex",
            kind: TemplateKind::OfficialLetter,
            markdown: format!("{BODY}\n{}", BODY.lines().skip(4).collect::<Vec<_>>().join("\n")),
            tweak: |input| {
                input.profile.letter_version = LetterVersion::Preview;
                input.profile.duplex_printing = true;
                input.profile.special_handling = true;
            },
        },
        Case {
            name: "letter-single-responsible",
            kind: TemplateKind::OfficialLetter,
            markdown: SHORT.into(),
            tweak: add_second_letter_contact,
        },
        Case {
            name: "letter-joint",
            kind: TemplateKind::OfficialLetter,
            markdown: SHORT.replace("请示", "通知").replace("妥否，请批示。", "请遵照执行。"),
            tweak: |input| {
                let p = &mut input.profile;
                p.joint_issuance_mode = JointIssuanceMode::Mode1;
                p.joint_issuing_units = "某某市民政局、某某市财政局、某某市卫生健康委员会".into();
                p.main_issuing_unit = "某某市民政局".into();
                p.joint_responsible_units = "养老服务处、社会保障处".into();
                p.joint_contacts = vec![
                    JointContact {
                        unit: "养老服务处".into(),
                        name: "张三".into(),
                        phone: "010-12345678".into(),
                    },
                    JointContact {
                        unit: "社会保障处".into(),
                        name: "欧阳明远".into(),
                        phone: "010-87654321".into(),
                    },
                ];
            },
        },
        Case {
            name: "letter-copies",
            kind: TemplateKind::OfficialLetter,
            markdown: SHORT.replace("请示", "通知").replace("妥否，请批示。", "请遵照执行。"),
            tweak: |input| input.profile.number_copies = true,
        },
        Case {
            name: "phone-record",
            kind: TemplateKind::PhoneRecord,
            markdown: "# 电话记录单\n\n<!-- [正文] -->\n\n市政府办公室来电通知：请于10月9日上午9时在市政府第一会议室参加养老服务工作协调会，由分管负责同志参加。\n".into(),
            tweak: phone_record_input,
        },
        Case {
            name: "phone-record-long",
            kind: TemplateKind::PhoneRecord,
            markdown: format!("# 电话记录单\n\n<!-- [正文] -->\n\n{}", "来电强调请认真核对报送材料，逐项确认责任单位、联系人与时间安排，并保留原始记录以供核查。\n\n".repeat(35)),
            tweak: phone_record_input,
        },
        Case {
            name: "phone",
            kind: TemplateKind::PhoneNotice,
            markdown: BODY.into(),
            tweak: |_| {},
        },
        Case {
            name: "plain",
            kind: TemplateKind::PlainDocument,
            markdown: WITH_ATTACHMENT.into(),
            tweak: |input| input.profile.style_mode = StyleMode::Compact,
        },
        Case {
            name: "plain-landscape",
            kind: TemplateKind::PlainDocument,
            markdown: LANDSCAPE.into(),
            tweak: |input| input.profile.duplex_printing = true,
        },
        Case {
            name: "plain-landscape-doc",
            kind: TemplateKind::PlainDocument,
            markdown: LANDSCAPE.into(),
            tweak: |input| {
                input.profile.landscape = true;
                input.profile.duplex_printing = true;
            },
        },
        Case {
            name: "plain-leader",
            kind: TemplateKind::PlainDocument,
            markdown: format!("{BODY}\n<!-- [附件] -->\n\n# 附件标题\n\n附件正文。\n"),
            tweak: |input| input.profile.leader_reading = true,
        },
        Case {
            name: "plain-leader-bold",
            kind: TemplateKind::PlainDocument,
            markdown: format!("{BODY}\n<!-- [附件] -->\n\n# 附件标题\n\n附件正文。\n"),
            tweak: |input| {
                input.profile.leader_reading = true;
                input.profile.leader_reading_bold = true;
            },
        },
        Case {
            name: "whitepaper",
            kind: TemplateKind::WhitePaper,
            markdown: BODY.into(),
            tweak: |_| {},
        },
        Case {
            name: "redapproval",
            kind: TemplateKind::RedHeadApproval,
            markdown: BODY.into(),
            tweak: |_| {},
        },
        Case {
            name: "redapproval-short",
            kind: TemplateKind::RedHeadApproval,
            markdown: SHORT.into(),
            tweak: |_| {},
        },
        Case {
            name: "agenda",
            kind: TemplateKind::MeetingAgenda,
            markdown: "# 社区养老服务工作推进会议程\n\n<!-- [正文] -->\n\n## 时间地点\n\n2026年8月5日（星期三）14:30，3C会议室。\n\n## 会议议程\n\n1. 张三同志通报工作进展；\n2. 各区汇报；\n3. 王局长讲话。\n".into(),
            tweak: |_| {},
        },
        Case {
            // 多行表头：表头内横向、纵向合并，跨页时两行表头整组重复；正文后接附件说明。
            name: "plain-multi-header",
            kind: TemplateKind::PlainDocument,
            markdown: multi_header_markdown(),
            tweak: |_| {},
        },
        Case {
            name: "minutes",
            kind: TemplateKind::MeetingMinutes,
            markdown: MINUTES.into(),
            tweak: minutes_tweak,
        },
        Case {
            name: "minutes-titled",
            kind: TemplateKind::MeetingMinutes,
            markdown: format!("# 关于社区养老服务设施提质改造的专题会议纪要\n\n{MINUTES}"),
            tweak: |input| {
                minutes_tweak(input);
                // 出席里有带单位的长名：这一项改连排；预览版序号与「日」留白。
                input.attendees =
                    "王局长、李副局长、张三、市财政局刘处长、养老服务处全体同志".into();
                input.minutes.distribute.clear();
                input.profile.letter_version = LetterVersion::Preview;
            },
        },
    ]
}

const MINUTES: &str = "<!-- [正文] -->

2026年10月20日上午，王局长在局三楼会议室主持召开局长办公会议，听取养老服务处关于全市社区养老服务设施提质改造工作的汇报，研究部署下一阶段工作。

会议认为，今年以来全市社区养老服务设施提质改造工作推进有力、成效初显。一是摸清了底数。共排查社区养老服务站点312个，建立了问题清单。二是落实了经费。专项经费860万元已全部下达。三是完善了机制。各区均明确了分管领导和责任处室。

会议指出，当前改造进度不平衡，部分区专业护理人员不足的问题仍较突出，必须引起高度重视。

会议要求，各区要对照时间节点倒排工期。一是压实责任。区民政局主要负责同志要亲自抓、负总责。二是强化督导。局里每月通报一次进度。三是严格验收。10月起组织第三方验收评估，验收不合格的限期整改。

会议明确，由养老服务处牵头制定验收办法，11月15日前报局党组审定。
";

fn minutes_tweak(input: &mut DraftInput) {
    // 八个三字以内的姓名：网格两行，第二行从第一格起。
    input.attendees = "王建国、李明、张三、李四、王小明、赵六、钱七、孙八".into();
    input.minutes.nonvoting = "周九、吴十".into();
    input.minutes.absent = "郑一".into();
    input.minutes.distribute = "局领导、局党组成员".into();
    input.minutes.printing_unit = "某某市民政局办公室".into();
    input.meeting_time = "2026年10月20日上午".into();
    input.profile.meeting_location = "局三楼会议室".into();
    input.profile.document_number = "3".into();
    input.profile.copies_to = "市财政局、市卫生健康委".into();
}

fn add_second_letter_contact(input: &mut DraftInput) {
    input
        .profile
        .additional_responsible_contacts
        .push(JointContact {
            unit: "社会保障处".into(),
            name: "李四".into(),
            phone: "010-87654321".into(),
        });
}

fn sample_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tmp/typst-samples")
}

/// 两页的最小 PDF（每页一块蓝底矩形），供「按页取图」的用例使用；测试不依赖
/// 系统 PDF 程序。
fn two_page_pdf() -> Vec<u8> {
    let mut bytes = b"%PDF-1.4\n".to_vec();
    let mut objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".to_vec(),
    ];
    for index in 0..2 {
        let page_id = 3 + index * 2;
        let content_id = page_id + 1;
        let width = 100 + 50 * index;
        let content = format!("0 0 1 rg 10 10 {} 80 re f", width - 20);
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} 100] /Contents {content_id} 0 R >>"
            )
            .into_bytes(),
        );
        objects.push(
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            )
            .into_bytes(),
        );
    }
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        bytes.extend_from_slice(object);
        bytes.extend_from_slice(b"\nendobj\n");
    }
    let xref = bytes.len();
    bytes.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    bytes.extend_from_slice(b"0000000000 65535 f \n");
    for offset in &offsets {
        bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    bytes.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    bytes
}

/// letter-captions 用例的位图插图：纯色小图，写进指定 base 的 images/。
fn caption_sample_image(dir: &Path) {
    std::fs::create_dir_all(dir.join("images")).unwrap();
    image::RgbImage::from_pixel(160, 90, image::Rgb([31, 78, 158]))
        .save(dir.join("images/chart.png"))
        .unwrap();
}

/// 每个文种都能用 Typst 排出 PDF、没有警告、带回探针报告。
/// 本机没有 runtime/fonts 时跳过（CI）。
#[test]
fn every_kind_compiles_with_typst() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let fonts = FontConfig::default();
    let display = UnitDisplay::new(&[]);
    let dir = tempfile::tempdir().unwrap();
    for case in cases() {
        let mut input = base_input(case.kind);
        (case.tweak)(&mut input);
        if case.name == "letter-captions" {
            caption_sample_image(dir.path());
        }
        let path = dir.path().join(format!("{}.pdf", case.name));
        let outcome = super::write_pdf_with_base(
            &path,
            &input,
            &case.markdown,
            &display,
            &fonts,
            &NumberingConfig::default(),
            &ElementMarks::default(),
            dir.path(),
        )
        .unwrap_or_else(|error| panic!("{} 排版失败：{error:#}", case.name));
        assert!(outcome.pdf.starts_with(b"%PDF"), "{}", case.name);
        assert!(
            outcome.warnings.is_empty(),
            "{} 有警告：{:?}",
            case.name,
            outcome.warnings
        );
        assert!(outcome.proof.is_some(), "{} 没有探针报告", case.name);
    }
}

/// PDF 插图带 `#page=N` 锚时按那一页嵌图：模板数据带页码，资源按剥掉锚的路径读。
/// 读不到资源时 `drop_missing_images` 会略过并报「插图文件不存在」，这里断言没有警告。
#[test]
fn a_pdf_figure_with_a_page_anchor_compiles_without_warnings() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("images")).unwrap();
    std::fs::write(dir.path().join("images/figure.pdf"), two_page_pdf()).unwrap();
    let input = base_input(TemplateKind::OfficialLetter);
    let markdown = "# 关于开展测试工作的通知\n\n<!-- [正文] -->\n\n正文。\n\n![示意图](images/figure.pdf#page=2)\n";
    // 先确认页码真的进了模板数据：只断言「能编译」的话，模板忽略 page 也会通过。
    let (_, data, warnings) = super::prepare_package(
        &input,
        markdown,
        &UnitDisplay::new(&[]),
        &NumberingConfig::default(),
        &ElementMarks::default(),
        dir.path(),
    )
    .expect("带页码锚的 PDF 插图应能准备模板数据");
    assert!(data.contains(r#""page":2"#), "{data}");
    assert!(warnings.is_empty(), "{warnings:?}");
    let outcome = super::write_pdf_with_base(
        &dir.path().join("pdf-figure.pdf"),
        &input,
        markdown,
        &UnitDisplay::new(&[]),
        &FontConfig::default(),
        &NumberingConfig::default(),
        &ElementMarks::default(),
        dir.path(),
    )
    .expect("带页码锚的 PDF 插图应能排版");
    assert!(outcome.pdf.starts_with(b"%PDF"));
    assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
}

/// 页码越过 PDF 实际页数时回落到第一页，并给一条警告；不能让整份 PDF 排版失败。
#[test]
fn an_out_of_range_pdf_page_falls_back_to_the_first_page_with_a_warning() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("images")).unwrap();
    std::fs::write(dir.path().join("images/figure.pdf"), two_page_pdf()).unwrap();
    let outcome = super::write_pdf_with_base(
        &dir.path().join("pdf-figure-out-of-range.pdf"),
        &base_input(TemplateKind::OfficialLetter),
        "# 关于开展测试工作的通知\n\n<!-- [正文] -->\n\n正文。\n\n![示意图](images/figure.pdf#page=9)\n",
        &UnitDisplay::new(&[]),
        &FontConfig::default(),
        &NumberingConfig::default(),
        &ElementMarks::default(),
        dir.path(),
    )
    .expect("越界页码应回落，不应让整份排版失败");
    assert!(outcome.pdf.starts_with(b"%PDF"));
    assert!(
        outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("页码超出范围")),
        "{:?}",
        outcome.warnings
    );
}

/// 普通公文勾了横页：每一页（含附件）都是横页，按横向附件同一种结构落盘——竖向
/// 纸张、内容转 90°、`/Rotate 90`；附件不再单独判定转横。没勾时正文仍是竖页。
#[test]
fn landscape_plain_document_puts_every_page_on_its_side() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let fonts = FontConfig::default();
    let display = UnitDisplay::new(&[]);
    let dir = tempfile::tempdir().unwrap();
    let rotations = |landscape: bool| {
        let mut input = base_input(TemplateKind::PlainDocument);
        input.profile.landscape = landscape;
        let data = super::document_json(
            &input,
            LANDSCAPE,
            &display,
            &NumberingConfig::default(),
            &ElementMarks::default(),
            crate::typst_engine::font_set(&fonts).unwrap().families,
        )
        .unwrap();
        let json: serde_json::Value = serde_json::from_str(&data).unwrap();
        assert_eq!(json["landscape"], landscape);
        // 整份横排时附件跟着横页走，不再打横向附件的标记。
        assert_eq!(json["attachments"][0]["landscape"], !landscape);
        let outcome = super::write_pdf_with_base(
            &dir.path().join("landscape.pdf"),
            &input,
            LANDSCAPE,
            &display,
            &fonts,
            &NumberingConfig::default(),
            &ElementMarks::default(),
            dir.path(),
        )
        .unwrap();
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let pdf = lopdf::Document::load_mem(&outcome.pdf).unwrap();
        pdf.get_pages()
            .values()
            .map(|&id| {
                let page = pdf.get_dictionary(id).unwrap();
                let rect = page.get(b"MediaBox").unwrap().as_array().unwrap();
                let num = |i: usize| rect[i].as_float().unwrap();
                assert!(num(2) - num(0) < num(3) - num(1), "纸张一律竖向");
                page.get(b"Rotate").and_then(|r| r.as_i64()).unwrap_or(0)
            })
            .collect::<Vec<_>>()
    };
    let landscape = rotations(true);
    assert!(landscape.len() >= 2, "正文与附件各占页");
    assert!(landscape.iter().all(|&r| r == 90), "{landscape:?}");
    let portrait = rotations(false);
    assert_eq!(portrait.first(), Some(&0), "没勾横页时正文是竖页");
    assert_eq!(portrait.last(), Some(&90), "宽表附件仍自动转横");
}

/// 普通公文勾了领导阅件：模板数据带上版式开关，换了字号、行距后照样排得出来；
/// 同一篇稿子字大行疏，页数只多不少。没勾或换了文种时不带开关。
#[test]
fn leader_reading_plain_document_enlarges_the_body() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let fonts = FontConfig::default();
    let display = UnitDisplay::new(&[]);
    let dir = tempfile::tempdir().unwrap();
    // 每段 24 字：常规一行排得下（每行 28 字），小二要折成两行（每行 24 字，另有缩进）。
    let markdown = format!(
        "{BODY}\n{}",
        "本段用于撑满版面，请逐项核对责任单位与完成时限。\n\n".repeat(40)
    );
    let pages = |kind: TemplateKind, leader: bool, bold: bool| {
        let mut input = base_input(kind);
        input.profile.leader_reading = leader;
        input.profile.leader_reading_bold = bold;
        let data = super::document_json(
            &input,
            &markdown,
            &display,
            &NumberingConfig::default(),
            &ElementMarks::default(),
            crate::typst_engine::font_set(&fonts).unwrap().families,
        )
        .unwrap();
        let json: serde_json::Value = serde_json::from_str(&data).unwrap();
        if leader && kind == TemplateKind::PlainDocument {
            assert_eq!(json["leader"]["bold"], bold);
        } else {
            assert!(json["leader"].is_null(), "{kind:?} 不排领导阅件");
        }
        let outcome = super::write_pdf_with_base(
            &dir.path().join("leader.pdf"),
            &input,
            &markdown,
            &display,
            &fonts,
            &NumberingConfig::default(),
            &ElementMarks::default(),
            dir.path(),
        )
        .unwrap();
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        lopdf::Document::load_mem(&outcome.pdf)
            .unwrap()
            .get_pages()
            .len()
    };
    let normal = pages(TemplateKind::PlainDocument, false, false);
    let leader = pages(TemplateKind::PlainDocument, true, false);
    assert!(leader > normal, "领导阅件 {leader} 页，常规 {normal} 页");
    assert_eq!(pages(TemplateKind::PlainDocument, true, true), leader);
    pages(TemplateKind::WhitePaper, true, true);
}

/// 各文种样张：PDF 与模板数据写到 `tmp/typst-samples/<用例>/`。
#[test]
#[ignore = "依赖本机 runtime 字体，手动运行"]
fn typst_samples() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let fonts = FontConfig::default();
    let display = UnitDisplay::new(&[]);
    let numbering = NumberingConfig::default();
    for case in cases() {
        let dir = sample_dir().join(case.name);
        std::fs::create_dir_all(&dir).unwrap();
        let mut input = base_input(case.kind);
        (case.tweak)(&mut input);
        let data = super::document_json(
            &input,
            &case.markdown,
            &display,
            &numbering,
            &ElementMarks::default(),
            crate::typst_engine::font_set(&fonts).unwrap().families,
        )
        .unwrap();
        std::fs::write(dir.join("doc.json"), data).unwrap();
        if matches!(
            case.name,
            "letter-cell-breaks"
                | "letter-record-pushed"
                | "letter-captions"
                | "letter-single-responsible"
        ) {
            crate::export::docx::write_docx(
                &dir.join("word.docx"),
                &input,
                &case.markdown,
                &display,
            )
            .unwrap();
        }
        if case.kind == TemplateKind::MeetingMinutes {
            crate::export::docx::write_docx(
                &dir.join("word.docx"),
                &input,
                &case.markdown,
                &display,
            )
            .unwrap();
        }
        if case.kind == TemplateKind::PhoneRecord {
            crate::export::docx::write_docx(
                &dir.join("record.docx"),
                &input,
                &case.markdown,
                &display,
            )
            .unwrap();
        }
        if case.name == "letter-captions" {
            caption_sample_image(&dir);
        }
        let outcome = super::write_pdf_with_base(
            &dir.join("typst.pdf"),
            &input,
            &case.markdown,
            &display,
            &fonts,
            &NumberingConfig::default(),
            &ElementMarks::default(),
            &dir,
        );
        match outcome {
            // 会议纪要逐页出图，对照 examples/huiyijiyao.docx 目视检查。
            Ok(outcome)
                if case.kind == TemplateKind::MeetingMinutes
                    || case.name == "plain-multi-header"
                    || case.name == "letter-captions" =>
            {
                save_page_images(&outcome.pdf, &dir);
            }
            Ok(_) => {}
            Err(error) => eprintln!("{}: {error:#}", case.name),
        }
    }
}

/// 中英文混排断词样张：直接用仓库里的真实 Markdown 测试稿排 PDF 与 Word，
/// 并把 PDF 每页渲染成 PNG，供中文英文断词与表格不越格的目视检查。
///
/// ```text
/// cargo test --locked typst_samples_english_hyphenation -- --ignored --nocapture
/// ```
#[test]
#[ignore = "依赖本机 runtime 字体，手动运行"]
fn typst_samples_english_hyphenation() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let markdown = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/中英文混排断词测试稿.md"),
    )
    .expect("读取中英文混排测试稿");
    let dir = sample_dir().join("english-hyphenation");
    std::fs::create_dir_all(&dir).unwrap();
    let fonts = FontConfig::default();
    let display = UnitDisplay::new(&[]);
    let numbering = NumberingConfig::default();
    let input = base_input(TemplateKind::PlainDocument);
    let _ = std::fs::remove_file(dir.join("word.docx"));
    crate::export::docx::write_docx(&dir.join("word.docx"), &input, &markdown, &display).unwrap();
    let outcome = super::write_pdf_with_base(
        &dir.join("typst.pdf"),
        &input,
        &markdown,
        &display,
        &fonts,
        &numbering,
        &ElementMarks::default(),
        &dir,
    )
    .unwrap();
    save_page_images(&outcome.pdf, &dir);
    eprintln!("english-hyphenation: {} 页", outcome.pages);
}

/// 把 PDF 每页渲染成 `page-N.png`（宽 1240 像素，约 150dpi）。
fn save_page_images(pdf: &[u8], dir: &Path) {
    use hayro::RenderCache;
    use hayro::hayro_interpret::{InterpreterSettings, hayro_syntax::Pdf};
    let pdf = Pdf::new(std::sync::Arc::new(pdf.to_vec())).unwrap();
    for (index, page) in pdf.pages().iter().enumerate() {
        let scale = 1240.0 / page.render_dimensions().0;
        let pixmap = hayro::render(
            page,
            &RenderCache::new(),
            &InterpreterSettings::default(),
            &hayro::RenderSettings::default(),
            &hayro::PixmapSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color: hayro::vello_cpu::color::palette::css::WHITE,
            },
        );
        image::RgbaImage::from_raw(
            u32::from(pixmap.width()),
            u32::from(pixmap.height()),
            pixmap.data_as_u8_slice().to_vec(),
        )
        .unwrap()
        .save(dir.join(format!("page-{}.png", index + 1)))
        .unwrap();
    }
}

/// 单位独立全称、地域前缀省略和跨机关同名后缀的样张。
#[test]
#[ignore = "依赖本机 runtime 字体，手动运行"]
fn typst_samples_unit_names() {
    use crate::models::VocabularyEntry;
    let unit = |code: &str, parent: &str, name: &str| VocabularyEntry {
        code: code.into(),
        parent: parent.into(),
        canonical: name.into(),
        ..Default::default()
    };
    let mut vocabulary = vec![
        unit("00", "", "星海市人民政府"),
        unit("0001", "00", "星海市教育局"),
        unit("0002", "00", "星海市财政局"),
        unit("0003", "00", "星海市人民医院"),
        unit("0004", "00", "星海市人民检察院"),
        unit("01", "", "明川市人民政府"),
        unit("0101", "01", "明川市人民检察院"),
    ];
    vocabulary[1].department_code = "星教函".into();
    let display = UnitDisplay::new(&vocabulary);
    let mut input = base_input(TemplateKind::OfficialLetter);
    input.profile.issuing_unit = "星海市教育局".into();
    input.profile.recipient = "0003、0004、0101".into();
    input.profile.copies_to = "0001、0002".into();
    crate::element_fields::sync_letter_department_code(&mut input.profile, &vocabulary);
    let markdown = "# 关于商请支持教育协作工作的函\n\n请结合职责支持有关工作，并反馈办理意见。";
    let dir = sample_dir().join("unit-names");
    std::fs::create_dir_all(&dir).unwrap();
    write_unit_name_sample(&input, markdown, &display, &dir);
}

/// 真实 XLSX 的层级及名称直接送入 Word/PDF，避免只检验造出的简化词库。
#[test]
#[ignore = "依赖本机美国国防部 XLSX 与 runtime 字体，手动运行"]
fn typst_samples_us_defense() {
    let imported = crate::vocabulary_xlsx::parse(
        Path::new("output/us-defense-vocabulary-test/美国国防部标准词库-中文版.xlsx"),
        &[],
    )
    .unwrap();
    let display = UnitDisplay::new(&imported.entries);
    let mut input = base_input(TemplateKind::OfficialLetter);
    input.profile.issuing_unit = "90".into();
    input.profile.recipient =
        "90-01-02-02-01-02、90-01-02-02-01-03、90-01-06-01-01、90-01-06-01-02".into();
    input.profile.copies_to = "90-03、90-04、90-05".into();
    input.profile.responsible_unit = "90-01-01".into();
    let contact = imported
        .entries
        .iter()
        .find(|entry| {
            entry.category == crate::models::VocabularyCategory::Person && entry.unit == "90-01-01"
        })
        .unwrap();
    input.profile.contact_person = contact.canonical.clone();
    input.profile.contact_phone = contact.phone.clone();
    crate::element_fields::sync_letter_department_code(&mut input.profile, &imported.entries);
    let dir = sample_dir().join("us-defense-prefixes");
    std::fs::create_dir_all(&dir).unwrap();
    write_unit_name_sample(
        &input,
        "# 关于商请协调相关工作的函\n\n请结合职责提出意见，协调安排有关工作。",
        &display,
        &dir,
    );
}

fn write_unit_name_sample(input: &DraftInput, markdown: &str, display: &UnitDisplay, dir: &Path) {
    use hayro::RenderCache;
    use hayro::hayro_interpret::{InterpreterSettings, hayro_syntax::Pdf};
    let fonts = FontConfig::default();
    let json = super::document_json(
        input,
        markdown,
        display,
        &NumberingConfig::default(),
        &ElementMarks::default(),
        crate::typst_engine::font_set(&fonts).unwrap().families,
    )
    .unwrap();
    std::fs::write(dir.join("doc.json"), json).unwrap();
    crate::export::docx::write_docx(&dir.join("units.docx"), input, markdown, display).unwrap();
    let outcome = super::write_pdf_with_base(
        &dir.join("typst.pdf"),
        input,
        markdown,
        display,
        &fonts,
        &NumberingConfig::default(),
        &ElementMarks::default(),
        dir,
    )
    .unwrap();
    let pdf = Pdf::new(std::sync::Arc::new(outcome.pdf)).unwrap();
    let page = &pdf.pages()[0];
    let scale = 1600.0 / page.render_dimensions().0;
    let pixmap = hayro::render(
        page,
        &RenderCache::new(),
        &InterpreterSettings::default(),
        &hayro::RenderSettings::default(),
        &hayro::PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: hayro::vello_cpu::color::palette::css::WHITE,
        },
    );
    image::RgbaImage::from_raw(
        u32::from(pixmap.width()),
        u32::from(pixmap.height()),
        pixmap.data_as_u8_slice().to_vec(),
    )
    .unwrap()
    .save(dir.join("preview.png"))
    .unwrap();
}

/// 花脸稿样张：正文增删、标题新增、表格改数、要素（主送、成文日期）变更。
#[test]
#[ignore = "依赖本机 runtime 字体，手动运行"]
fn typst_samples_redline() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let old_md = "# 关于开展社区养老服务设施专项检查的函\n\n<!-- [正文] -->\n\n## 检查范围\n\n全市社区养老服务站点，重点检查消防设施和用电安全。\n\n## 时间安排\n\n9月底前完成自查。\n\n| 区域 | 站点数 |\n| --- | ---: |\n| 东城区 | 120 |\n| 西城区 | 80 |\n";
    let new_md = "# 关于开展社区养老服务设施专项检查的函\n\n<!-- [正文] -->\n\n## 检查范围\n\n全市社区养老服务站点和日间照料中心，重点检查消防设施、食品安全和用电安全。\n\n## 时间安排\n\n10月中旬前完成自查，10月底前完成抽查。\n\n## 工作要求\n\n各区要高度重视。\n\n| 区域 | 站点数 |\n| --- | ---: |\n| 东城区 | 126 |\n| 西城区 | 80 |\n";
    let old_input = base_input(TemplateKind::OfficialLetter);
    let mut new_input = base_input(TemplateKind::OfficialLetter);
    new_input.profile.recipient = "各区民政局、各街道办事处".into();
    new_input.date = "2026年10月8日".into();
    let display = UnitDisplay::new(&[]);
    let doc = crate::redline::build_with_inputs(old_md, new_md, &old_input, &new_input, &display);
    let fonts = FontConfig::default();
    let numbering = NumberingConfig::default();
    let dir = sample_dir().join("redline");
    std::fs::create_dir_all(&dir).unwrap();
    super::write_pdf_with_base(
        &dir.join("typst.pdf"),
        &new_input,
        &doc.markdown,
        &display,
        &fonts,
        &numbering,
        &doc.elements,
        &dir,
    )
    .unwrap();
}

fn compile_plain(markdown: &str, fonts: &FontConfig, base: &Path) -> super::TypstOutcome {
    let input = base_input(TemplateKind::PlainDocument);
    super::write_pdf_with_base(
        &base.join("out.pdf"),
        &input,
        markdown,
        &UnitDisplay::new(&[]),
        fonts,
        &NumberingConfig::default(),
        &ElementMarks::default(),
        base,
    )
    .unwrap()
}

/// PDF 里嵌入的全部字体名（BaseFont，去掉子集前缀）。
fn embedded_fonts(pdf: &[u8]) -> Vec<String> {
    let doc = lopdf::Document::load_mem(pdf).unwrap();
    doc.objects
        .values()
        .filter_map(|object| object.as_dict().ok())
        .filter(|dict| dict.get(b"Type").and_then(|t| t.as_name()).ok() == Some(b"Font"))
        .filter_map(|dict| dict.get(b"BaseFont").and_then(|n| n.as_name()).ok())
        .map(|name| {
            let name = String::from_utf8_lossy(name).to_string();
            name.split_once('+')
                .map_or(name.clone(), |(_, rest)| rest.to_string())
        })
        .collect()
}

/// 插图：按基准目录解析、原样嵌入；文件缺失时略过并给出提示，不让整份排版失败。
#[test]
fn images_are_embedded_and_missing_ones_are_skipped() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("images")).unwrap();
    let png = image::RgbImage::from_pixel(40, 20, image::Rgb([31, 78, 158]));
    png.save(dir.path().join("images/chart.png")).unwrap();
    let markdown = "# 标题\n\n<!-- [正文] -->\n\n见下图。\n\n![图](images/chart.png)\n\n![缺](images/missing.png)\n";
    let outcome = compile_plain(markdown, &FontConfig::default(), dir.path());
    assert!(
        outcome
            .warnings
            .iter()
            .any(|w| w.contains("images/missing.png")),
        "{:?}",
        outcome.warnings
    );
    assert!(
        String::from_utf8_lossy(&outcome.pdf).contains("/Image"),
        "PDF 里应有插图"
    );
}

/// 内置正文字体（合成仿宋，汉字取方正仿宋_GBK）覆盖 GBK：人名里的「喆」直接从正文字体出，
/// 不经兜底、不丢字。兜底链仍在，留给用户另选的本机字体缺字时用。
#[test]
fn rare_characters_render_from_bundled_body_font() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let outcome = compile_plain(
        "# 标题\n\n<!-- [正文] -->\n\n联系人王喆。\n",
        &FontConfig::default(),
        dir.path(),
    );
    let fonts = embedded_fonts(&outcome.pdf);
    assert!(
        fonts.iter().any(|f| f.contains("GWFangSong")),
        "「喆」应从方正仿宋直接出：{fonts:?}"
    );
}

/// 选了「专用粗体字体」：加粗字换成粗体字面（内置回落黑体），不再描边。
#[test]
fn dedicated_bold_font_replaces_fake_bold() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let fonts = FontConfig {
        bold_style: crate::models::BoldStyle::DedicatedFont,
        ..FontConfig::default()
    };
    let set = crate::typst_engine::font_set(&fonts).unwrap();
    assert_eq!(set.families.bold.as_deref(), Some("FZHei-B01"));
    let outcome = compile_plain(
        "# 标题\n\n<!-- [正文] -->\n\n**加粗**正文。\n",
        &fonts,
        dir.path(),
    );
    let fonts = embedded_fonts(&outcome.pdf);
    assert!(fonts.iter().any(|f| f.contains("FZHTK")), "{fonts:?}");
}

/// 标题压缩 / 换行、全局紧缩 / 节内紧缩的样张。
#[test]
#[ignore = "依赖本机 runtime，手动运行"]
fn typst_samples_title_compact() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let cases = [
        (
            "title-compressed",
            "# 关于加强全市社区养老服务设施安全管理的通知\n\n<!-- [正文] -->\n\n## 总体要求\n\n### 压实责任\n各区要落实属地责任。\n\n### 排查隐患\n\n全面排查消防、用电等隐患。\n\n## 工作措施\n\n### 建立台账\n逐站建立台账，限期整改到位。\n",
            StyleMode::SectionCompact,
        ),
        (
            "title-wrapped",
            "# 关于进一步加强全市基层社区养老服务设施安全管理工作的通知\n\n<!-- [正文] -->\n\n## 工作目标\n\n#### 摸底排查\n各区于3月底前完成摸底。\n\n#### 集中改造\n\n4月至9月集中实施改造。\n",
            StyleMode::Compact,
        ),
    ];
    let fonts = FontConfig::default();
    let display = UnitDisplay::new(&[]);
    let numbering = NumberingConfig::default();
    for (name, markdown, style) in cases {
        let dir = sample_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let mut input = base_input(TemplateKind::OfficialLetter);
        input.profile.style_mode = style;
        super::write_pdf_with_base(
            &dir.join("typst.pdf"),
            &input,
            markdown,
            &display,
            &fonts,
            &numbering,
            &ElementMarks::default(),
            &dir,
        )
        .unwrap();
    }
}

/// 用真实稿件出样张：`GW_SAMPLE_DOCS` 指向一个目录，里面每份稿件一对 `<名>.md` +
/// `<名>.json`（稿件库的 content_markdown 与 snapshot_json）；可选 `GW_SAMPLE_KIND`
/// 覆盖文种（如 RedHeadApproval）。结果写到 tmp/typst-samples/doc-<名>/。
#[test]
#[ignore = "依赖本机 runtime 与外部稿件，手动运行"]
fn typst_samples_real_docs() {
    let Ok(src) = std::env::var("GW_SAMPLE_DOCS") else {
        return;
    };
    let fonts = FontConfig::default();
    let display = UnitDisplay::new(&[]);
    let numbering = NumberingConfig::default();
    for entry in std::fs::read_dir(&src).unwrap().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "md") {
            continue;
        }
        let name = path.file_stem().unwrap().to_string_lossy().to_string();
        let markdown = std::fs::read_to_string(&path).unwrap();
        let mut input: DraftInput =
            serde_json::from_str(&std::fs::read_to_string(path.with_extension("json")).unwrap())
                .unwrap();
        if let Ok(kind) = std::env::var("GW_SAMPLE_KIND") {
            input.kind = serde_json::from_str(&format!("\"{kind}\"")).unwrap();
            input.profile.kind = input.kind;
        }
        let dir = sample_dir().join(format!("doc-{name}"));
        std::fs::create_dir_all(&dir).unwrap();
        crate::export::write_pdf(
            &dir.join("typst.pdf"),
            &input,
            &markdown,
            &display,
            &fonts,
            &numbering,
            &ElementMarks::default(),
        )
        .unwrap();
        eprintln!(
            "{name}: {:?} style {:?}",
            input.kind, input.profile.style_mode
        );
    }
}

/// 发布前冒烟：用随包 runtime（`GONGWEN_RUNTIME_DIR`）把每个文种连同研究报告都排一遍。
/// 与上面那条不同，找不到字体就算失败——发布流程拿到不完整的 runtime 要在这里停下。
#[test]
#[ignore = "发布流程用：需要完整的随包 runtime"]
fn shipped_runtime_typesets_every_kind() {
    let fonts_dir = crate::portable_runtime::find_font_dir().expect("找不到随包字体 runtime/fonts");
    crate::portable_runtime::validate_research_fonts(&fonts_dir).expect("研究报告字体不全");
    let fonts = FontConfig::default();
    let display = UnitDisplay::new(&[]);
    let dir = tempfile::tempdir().unwrap();
    for case in cases() {
        let mut input = base_input(case.kind);
        (case.tweak)(&mut input);
        crate::export::write_pdf(
            &dir.path().join(format!("{}.pdf", case.name)),
            &input,
            &case.markdown,
            &display,
            &fonts,
            &NumberingConfig::default(),
            &ElementMarks::default(),
        )
        .unwrap_or_else(|error| panic!("{} 排版失败：{error:#}", case.name));
    }
    let mut research = DraftInput {
        kind: TemplateKind::ResearchReport,
        title_hint: "冒烟测试报告".into(),
        ..Default::default()
    };
    research.research.institution = "测试单位".into();
    let outcome = crate::export::write_pdf(
        &dir.path().join("research.pdf"),
        &research,
        "<!-- [摘要] -->\n\n摘要。\n\n<!-- [目录] -->\n\n<!-- [正文] -->\n\n## 研究背景\n\n正文，$\\sum_{i=1}^{n} x_i$。\n\n$$\\begin{cases} 1 & x > 0 \\\\ 0 & x \\le 0 \\end{cases}$$\n",
        &display,
        &fonts,
        &NumberingConfig::default(),
        &ElementMarks::default(),
    )
    .expect("研究报告排版失败");
    assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
}

/// 临时调试：同一段文字分别用「新方案（拉丁子集+方正）」「旧仿宋_GB2312」「纯方正仿宋」
/// 各排一版并渲染成 PNG，对照拉丁字面差异。
#[test]
#[ignore = "临时调试"]
fn debug_latin_subsets() {
    use hayro::RenderCache;
    use hayro::hayro_interpret::{InterpreterSettings, hayro_syntax::Pdf};
    use hayro::vello_cpu::color::palette::css::WHITE;
    let markdown = "# 拉丁调试\n\n<!-- [正文] -->\n\n《研究报告全格式测试》（星科函〔2026〕25号）及 wiki 库的对比。\n\n做好①普查登记。②整编加工。③突出重点。④动态更新。\n\n半角括号(2026)25号、全角括号（2026）25号、ABCabc123。\n";
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tmp/latin-debug");
    std::fs::create_dir_all(&dir).unwrap();
    let font_dir = crate::portable_runtime::find_font_dir().unwrap();
    let mk = |body: Option<PathBuf>| {
        let mut config = FontConfig::default();
        if let Some(path) = body {
            config.use_system_fonts = true;
            config.body = crate::models::FontChoice {
                family: "debug".into(),
                display: "debug".into(),
                path: path.to_string_lossy().into_owned(),
            };
        }
        config
    };
    let variants = [
        ("new-subset", mk(None)),
        (
            "old-fangsong",
            mk(Some(
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("font/FangSong.ttf"),
            )),
        ),
        ("merged", mk(Some(font_dir.join("GWFangSong.ttf")))),
    ];
    for (name, config) in &variants {
        let outcome = compile_plain(markdown, config, &dir);
        std::fs::write(dir.join(format!("{name}.pdf")), &outcome.pdf).unwrap();
        eprintln!("{name}: {:?}", embedded_fonts(&outcome.pdf));
        let pdf = Pdf::new(std::sync::Arc::new(outcome.pdf)).unwrap();
        let page = &pdf.pages()[0];
        let scale = 1600.0 / page.render_dimensions().0;
        let pixmap = hayro::render(
            page,
            &RenderCache::new(),
            &InterpreterSettings::default(),
            &hayro::RenderSettings::default(),
            &hayro::PixmapSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color: WHITE,
            },
        );
        image::RgbaImage::from_raw(
            u32::from(pixmap.width()),
            u32::from(pixmap.height()),
            pixmap.data_as_u8_slice().to_vec(),
        )
        .unwrap()
        .save(dir.join(format!("{name}.png")))
        .unwrap();
    }
}

/// 排版一份公文，按出现顺序列出每段文字实际落到的字体。
fn text_fonts(
    input: &DraftInput,
    markdown: &str,
    numbering: &NumberingConfig,
) -> (
    Vec<crate::typst_engine::TextFont>,
    crate::typst_engine::FontSet,
) {
    let dir = tempfile::tempdir().unwrap();
    let (doc, set, _) = super::prepare(
        input,
        markdown,
        &UnitDisplay::new(&[]),
        &FontConfig::default(),
        numbering,
        &ElementMarks::default(),
        dir.path(),
    )
    .unwrap();
    let data = serde_json::to_string(&doc).unwrap();
    let items = crate::typst_engine::text_fonts_for_test(
        &crate::typst_engine::TypstJob::official(data, dir.path()),
        &set,
    )
    .unwrap();
    (items, set)
}

#[test]
fn single_letter_responsible_rows_fit_in_the_typst_record() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let mut input = base_input(TemplateKind::OfficialLetter);
    let (old, _) = text_fonts(&input, SHORT, &NumberingConfig::default());
    add_second_letter_contact(&mut input);
    let (items, _) = text_fonts(&input, SHORT, &NumberingConfig::default());
    let find_unit = |text| items.iter().find(|item| item.text.contains(text)).unwrap();
    let first = find_unit("养老服务处");
    let second = find_unit("社会保障处");
    let single = old
        .iter()
        .find(|item| item.text.contains("养老服务处"))
        .unwrap();
    assert_eq!(first.page, second.page);
    assert!(second.baseline_pt - first.baseline_pt > 18.0);
    assert!((second.baseline_pt - single.baseline_pt).abs() < 0.1);
    assert!(items.iter().any(|item| item.text.contains("010-87654321")));
}

/// 版记按真实折行向上扩展，印数始终整块靠右且不压住承办行。
#[test]
fn letter_record_wrapping_keeps_note_above_contact_row() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let mut last_note = 0.0;
    for copies in [
        "",
        "市财政局",
        "市财政局、市发展和改革委员会、市卫生健康委员会",
        "市财政局、市发展和改革委员会、市卫生健康委员会、市人力资源和社会保障局、市住房和城乡建设局",
    ] {
        let mut input = base_input(TemplateKind::OfficialLetter);
        input.profile.copies_to = copies.into();
        let (items, _) = text_fonts(&input, SHORT, &NumberingConfig::default());
        let note = items.iter().find(|t| t.text.contains("共印")).unwrap();
        let end = items.iter().find(|t| t.text.contains("份）")).unwrap();
        let contact = items.iter().find(|t| t.text.contains("承办单位")).unwrap();
        if !copies.is_empty() {
            let head = items.iter().find(|t| t.text.contains("抄送")).unwrap();
            let lines = if copies == "市财政局" { 0.0 } else { 1.0 };
            assert!(
                (note.baseline_pt - head.baseline_pt - lines * 22.56).abs() < 0.1,
                "印数应在末行，且行距为 22.56pt：{items:?}"
            );
        }
        assert_eq!(note.page, contact.page);
        assert!(
            (note.baseline_pt - end.baseline_pt).abs() < 0.01,
            "印数不能折开"
        );
        assert!(
            (end.right_pt - 184.0 / 25.4 * 72.0).abs() < 0.1,
            "印数应贴版心右侧：{end:?}"
        );
        assert!(
            contact.baseline_pt - note.baseline_pt > 20.0,
            "印数与承办行重叠：{items:?}"
        );
        if last_note != 0.0 {
            assert!(
                (note.baseline_pt - last_note).abs() < 0.1,
                "版记向上扩展，末行保持原位"
            );
        }
        last_note = note.baseline_pt;
    }
}

/// 段内列表默认的圈号「①②」：出自正文的合成仿宋，即仿宋_GB2312 的字形。
#[test]
fn circled_list_numbers_use_the_body_font() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let input = base_input(TemplateKind::PlainDocument);
    let markdown = "# 标题

<!-- [正文] -->

要求如下：
1. 甲项
2. 乙项
";
    let (items, set) = text_fonts(&input, markdown, &NumberingConfig::default());
    let circled: Vec<_> = items
        .iter()
        .filter(|item| item.text.contains('①') || item.text.contains('②'))
        .collect();
    assert!(!circled.is_empty());
    assert!(
        circled.iter().all(|item| item.family == set.families.body),
        "{circled:?}"
    );
}

/// 圈号 1–99 全部由正文字体排出来，不缺字也不落到别的字体。
#[test]
fn circled_list_numbers_cover_1_to_99_without_missing_glyphs() {
    if !crate::portable_runtime::circled_numbers_available() {
        return; // 精简检出或老版 runtime 尚未包含 11–99 圈号字形
    }
    let input = base_input(TemplateKind::PlainDocument);
    let mut markdown = String::from("# 标题\n\n<!-- [正文] -->\n\n要求如下：\n");
    for n in 1..=99 {
        markdown.push_str(&format!("{n}. 第{n}项\n"));
    }
    let numbering = NumberingConfig {
        list1: crate::models::ListNumbering::Circled,
        list2: crate::models::ListNumbering::Circled,
        ..NumberingConfig::default()
    };
    let (items, set) = text_fonts(&input, &markdown, &numbering);
    let all: String = items.iter().map(|item| item.text.as_str()).collect();
    for n in 1..=99 {
        let glyph = crate::circled_number::glyph(n).unwrap();
        assert!(all.contains(glyph), "缺少编号 {n} 的圈号字形 {glyph:?}");
        if n >= 11 {
            let font = items
                .iter()
                .find(|item| item.text.contains(glyph))
                .unwrap_or_else(|| panic!("未找到编号 {n} 的字体片段"));
            assert_eq!(font.family, set.families.body, "编号 {n}");
            assert_eq!(font.missing_glyphs, 0, "编号 {n} 缺字");
        }
    }
    assert!(
        items.iter().all(|item| item.missing_glyphs == 0),
        "有文字缺字：{:?}",
        items
            .iter()
            .filter(|item| item.missing_glyphs != 0)
            .collect::<Vec<_>>()
    );
}

/// 单字符括号数字「⑴」1–99（含原有 1–20 与私用区扩展的 21–99）都出自正文字体。
#[test]
fn paren_glyph_list_numbers_use_the_body_font() {
    if !crate::portable_runtime::enclosed_fonts_available() {
        return;
    }
    let input = base_input(TemplateKind::PlainDocument);
    let mut markdown = String::from("# 标题\n\n<!-- [正文] -->\n\n要求如下：\n");
    for n in 1..=99 {
        markdown.push_str(&format!("{n}. 第{n}项\n"));
    }
    let numbering = NumberingConfig {
        list1: crate::models::ListNumbering::ParenGlyph,
        list2: crate::models::ListNumbering::ParenGlyph,
        ..NumberingConfig::default()
    };
    let (items, set) = text_fonts(&input, &markdown, &numbering);
    let all: String = items.iter().map(|item| item.text.as_str()).collect();
    for n in 1..=99 {
        let needle = crate::circled_number::paren_glyph(n).unwrap();
        assert!(
            all.contains(needle),
            "未找到编号 {n} 的括号数字字形 {needle:?}"
        );
        if n >= 21 {
            let font = items
                .iter()
                .find(|item| item.text.contains(needle))
                .unwrap_or_else(|| panic!("未找到编号 {n} 的字体片段"));
            assert_eq!(font.family, set.families.body, "编号 {n}");
            assert_eq!(font.missing_glyphs, 0, "编号 {n} 缺字");
        }
    }
    for needle in ["\u{2474}", "\u{247D}", "\u{247E}", "\u{2487}"] {
        let found: Vec<_> = items
            .iter()
            .filter(|item| item.text.contains(needle))
            .collect();
        assert!(!found.is_empty(), "未找到编号 {needle}");
        assert!(
            found.iter().all(|item| item.family == set.families.body),
            "{needle}: {found:?}"
        );
    }
    assert!(items.iter().all(|item| item.missing_glyphs == 0));
}

/// 西文数字的字体配方，逐处查实际落到的字体：仿宋文字（正文、仿宋标题、段内与独立
/// 列表的编号）出自合成仿宋 GWFangSong（仿宋_GB2312 字面），楷体文字（楷体标题、主送
/// 机关、括号楷体）出自合成楷体 GWKai（楷体_GB2312 字面）；页码前面挂宋体字面的子集；
/// 黑体标题、小标宋大标题用自带字面。
#[test]
fn latin_and_digits_follow_the_font_recipe() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let mut input = base_input(TemplateKind::OfficialLetter);
    input.profile.recipient = "各区民政局R0".into();
    let markdown = format!(
        "# 关于T9工作的通知\n\n<!-- [正文] -->\n\n## 一级标题H1\n\n### 二级标题K2\n\n\
         #### 三级标题F3\n\n##### 四级标题F4\n\n正文B5，说明（括号P6）。\n\n\
         要求如下：\n1. 段内L7\n2. 段内L8\n\n1. 独立列表L9\n\n{}",
        "正文填充，把稿件撑到第二页，好让页码印出来。\n\n".repeat(40)
    );
    let numbering = NumberingConfig {
        list1: crate::models::ListNumbering::HalfParen,
        list2: crate::models::ListNumbering::DecimalDot,
        ..NumberingConfig::default()
    };
    let (items, set) = text_fonts(&input, &markdown, &numbering);
    let family_of = |needle: &str| -> Vec<String> {
        items
            .iter()
            .filter(|item| item.text.contains(needle))
            .map(|item| item.family.clone())
            .collect()
    };
    let families = &set.families;
    let fangsong = families.body.clone();
    let kai = families.heading2.clone();
    let simsun = families.page_number_latin.clone().unwrap();
    assert_eq!(fangsong, "GW FangSong");
    assert_eq!(kai, "GW Kai");
    for (needle, expected) in [
        ("T9", &families.title),
        ("H1", &families.heading1),
        ("K2", &kai),
        ("F3", &fangsong),
        ("F4", &fangsong),
        ("B5", &fangsong),
        ("P6", &kai),
        ("R0", &kai),
        ("L7", &fangsong),
        ("L9", &fangsong),
        ("(1)", &fangsong),
        ("(2)", &fangsong),
    ] {
        let found = family_of(needle);
        assert!(
            !found.is_empty() && found.iter().all(|family| family == expected),
            "「{needle}」应落到 {expected}：{found:?}"
        );
    }
    // 「1.」：四级标题编号与独立列表编号，都出自合成仿宋。
    assert!(
        items
            .iter()
            .filter(|item| item.text == "1.")
            .all(|item| item.family == fangsong)
    );
    assert!(items.iter().filter(|item| item.text == "1.").count() >= 2);
    // 页码「— 2 —」。
    assert!(
        items
            .iter()
            .any(|item| item.text == "2" && item.family == simsun),
        "页码应是宋体字面"
    );
}

/// 楷体强调（Markdown 斜体写法）在 PDF 里实际落到合成楷体 GW Kai，而不是只改数据标记。
#[test]
fn emphasis_uses_the_kai_font_in_pdf() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let input = base_input(TemplateKind::OfficialLetter);
    let markdown = "# 关于强调测试的函\n\n<!-- [正文] -->\n\n## 一、总体要求\n\n                    正文*强调甲乙*与_要点丙丁_，括号（括号戊己）。\n";
    let (items, set) = text_fonts(&input, markdown, &NumberingConfig::default());
    let kai = set.families.heading2.clone();
    let fangsong = set.families.body.clone();
    assert_eq!(kai, "GW Kai");
    for needle in ["强调甲乙", "要点丙丁", "括号戊己"] {
        let families: Vec<_> = items
            .iter()
            .filter(|item| item.text.contains(needle))
            .map(|item| item.family.as_str())
            .collect();
        assert!(
            !families.is_empty() && families.iter().all(|family| *family == kai),
            "“{needle}”应落到 {kai}：{families:?}"
        );
    }
    let body: Vec<_> = items
        .iter()
        .filter(|item| item.text.contains("正文"))
        .map(|item| item.family.as_str())
        .collect();
    assert!(
        !body.is_empty() && body.iter().all(|family| *family == fangsong),
        "正文应仍是仿宋：{body:?}"
    );
    assert!(
        items
            .iter()
            .all(|item| !item.text.contains('*') && !item.text.contains('_')),
        "强调标记不能进入 PDF：{items:?}"
    );
}

/// 公函版记贴末页版心底：附件正文或表格恰好排满一页、版记被挤到下一页时，
/// 也要贴在新页底端，不能落在页顶。逐行加长，跨过换页的临界点。
#[test]
fn letter_record_stays_at_page_bottom_when_pushed_to_next_page() {
    if crate::portable_runtime::find_font_dir().is_none() {
        return;
    }
    let input = base_input(TemplateKind::OfficialLetter);
    let mut bottom = None;
    for table in [false, true] {
        for n in 14..26 {
            let mut md = String::from(
                "# 关于申请拨付社区养老服务专项经费的请示

<!-- [正文] -->

正文。

                 <!-- [附件] -->

# 附件标题

",
            );
            if table {
                md.push_str(
                    "| 序号 | 名称 |
| --- | --- |
",
                );
            }
            for i in 0..n {
                md.push_str(&if table {
                    format!(
                        "| {i} | 站点 |
"
                    )
                } else {
                    format!(
                        "附件第{i}段，今年以来。

"
                    )
                });
            }
            let (items, _) = text_fonts(&input, &md, &NumberingConfig::default());
            let contact = items.iter().find(|t| t.text.contains("承办单位")).unwrap();
            let last_page = items.iter().map(|t| t.page).max().unwrap();
            assert_eq!(contact.page, last_page, "版记应在末页：table={table} n={n}");
            let base = *bottom.get_or_insert(contact.baseline_pt);
            assert!(
                (contact.baseline_pt - base).abs() < 0.1,
                "版记应贴版心底：table={table} n={n} {contact:?}"
            );
        }
    }
}

#[cfg(test)]
mod subtitle_layout_tests {
    use super::*;

    #[test]
    fn plain_document_subtitle_uses_kai_body_size_and_sits_right_on_the_grid() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let input = base_input(TemplateKind::PlainDocument);
        let title = "关于推进数字政府建设的意见";
        let with_sub = format!(
            "# {title}\n\n<!-- [副标题] -->\n以数据要素市场化配置改革为牵引\n\n<!-- [居右] -->\n右缘基准文字\n正文第一段内容。\n"
        );
        let without_sub = format!("# {title}\n\n<!-- [居右] -->\n右缘基准文字\n正文第一段内容。\n");

        let (items_sub, _) = text_fonts(&input, &with_sub, &NumberingConfig::default());
        let (items_plain, _) = text_fonts(&input, &without_sub, &NumberingConfig::default());

        let kai = crate::typst_engine::bundled_family("GWKai.ttf").unwrap();
        let title_item = items_sub
            .iter()
            .find(|i| i.text.contains(title))
            .expect("主标题已排上纸面");
        let sub_item = items_sub
            .iter()
            .find(|i| i.text.contains("以数据要素市场化配置改革为牵引"))
            .expect("副标题已排上纸面");
        let ref_right = items_sub
            .iter()
            .find(|i| i.text.contains("右缘基准文字"))
            .expect("居右基准行已排上纸面");

        assert_eq!(sub_item.family, kai, "副标题用楷体：{sub_item:?}");
        assert!(
            (sub_item.size_pt - 16.0).abs() < 0.05,
            "副标题用正文字号 16pt：{sub_item:?}"
        );
        assert!(
            (title_item.size_pt - 22.0).abs() < 0.05,
            "主标题仍为二号 22pt：{title_item:?}"
        );
        assert_eq!(sub_item.page, title_item.page);
        assert!(
            sub_item.text.starts_with('—') || sub_item.text.contains("——") || {
                // Typst 可能把破折号与汉字拆成相邻 TextItem，核对全部片段里能找到前导破折号
                items_sub.iter().any(|i| {
                    i.page == sub_item.page
                        && (i.baseline_pt - sub_item.baseline_pt).abs() < 0.5
                        && i.text.contains('—')
                })
            },
            "纸面上带前导破折号：{sub_item:?}"
        );
        assert!(
            (sub_item.right_pt - ref_right.right_pt).abs() < 0.5,
            "副标题右缘与居右标记一致：sub={} ref={}",
            sub_item.right_pt,
            ref_right.right_pt
        );

        // 主标题末行到副标题恰为一个基线行距
        let pitch_pt = 28.98 * 72.0 / 72.27;
        let d_title_sub = sub_item.baseline_pt - title_item.baseline_pt;
        assert!(
            (d_title_sub - pitch_pt).abs() < 1.0,
            "主标题到副标题行距 {d_title_sub}，期望 {pitch_pt}"
        );

        let body_with = items_sub
            .iter()
            .find(|i| i.text.contains("正文第一段内容"))
            .unwrap();
        let body_without = items_plain
            .iter()
            .find(|i| i.text.contains("正文第一段内容"))
            .unwrap();
        let title_without = items_plain.iter().find(|i| i.text.contains(title)).unwrap();
        assert!(
            (title_item.baseline_pt - title_without.baseline_pt).abs() < 0.1,
            "主标题落点不受副标题影响"
        );
        let total_shift = body_with.baseline_pt - body_without.baseline_pt;
        assert!(
            (total_shift - pitch_pt).abs() < 1.0,
            "加副标题后正文整体恰好多下移一个行距：{total_shift} vs {pitch_pt}"
        );
    }

    #[test]
    fn plain_document_subtitle_redline_marks_reach_subtitle_runs() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let old = "# 关于推进数字政府建设的意见\n\n<!-- [副标题] -->\n——以旧方案为牵引\n\n正文。\n";
        let new =
            "# 关于推进数字政府建设的意见\n\n<!-- [副标题] -->\n——以数据要素改革为牵引\n\n正文。\n";
        let redline = crate::redline::build(old, new);
        assert!(
            redline.markdown.contains("<!-- [副标题] -->"),
            "序列化回写标记：{}",
            redline.markdown
        );

        let input = base_input(TemplateKind::PlainDocument);
        let dir = tempfile::tempdir().unwrap();
        let (doc, _, _) = crate::export::typst::prepare(
            &input,
            &redline.markdown,
            &UnitDisplay::new(&[]),
            &crate::models::FontConfig::default(),
            &NumberingConfig::default(),
            &ElementMarks::default(),
            dir.path(),
        )
        .unwrap();
        let value = serde_json::to_value(&doc).unwrap();
        let sub = value["subtitle"].as_array().unwrap();
        assert!(
            !sub.is_empty(),
            "副标题进 doc.subtitle：md={} blocks={:?} doc_body={:?}",
            redline.markdown,
            crate::export::parse_markdown(&redline.markdown),
            value["body"]
        );
        assert!(
            sub.iter().any(|r| r.get("m").is_some()),
            "副标题改动在模板片段里带 m 标注：{sub:?}"
        );
        let plain: String = sub.iter().filter_map(|r| r["t"].as_str()).collect();
        assert!(plain.contains("——"), "带破折号：{plain}");
        assert!(plain.contains("数据要素"), "{plain}");
        let reparsed = crate::export::parse_markdown(&redline.markdown);
        let marked_md_text = crate::export::main_subtitle_text(&reparsed).unwrap();
        let new_version: String = crate::export::redline_chunks(marked_md_text)
            .into_iter()
            .filter(|c| c.kind != crate::export::RedlineKind::Deleted)
            .map(|c| c.text)
            .collect();
        assert_eq!(
            new_version, "——以数据要素改革为牵引",
            "花脸稿新版文字不重复破折号"
        );
    }

    #[test]
    #[ignore]
    fn typst_samples_subtitle() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let fonts = crate::models::FontConfig::default();
        let display = UnitDisplay::new(&[]);
        let numbering = NumberingConfig::default();

        let short_md = "# 关于推进数字政府建设的意见\n\n<!-- [副标题] -->\n以数据要素市场化配置改革为牵引\n\n<!-- [正文] -->\n\n一、总体要求。各级各部门要深入学习贯彻有关部署，扎实推进数字政府建设各项工作，持续提升政务服务效能与数据共享水平，确保各项任务落到实处。\n\n二、重点任务。完善数据基础制度，健全公共数据资源体系，推动跨层级、跨地域、跨部门业务协同。\n";
        let long_md = "# 关于组织开展全市政务数据共享与数字化转型重点项目建设情况专项检查的通知\n\n<!-- [副标题] -->\n——聚焦公共数据授权运营、基层报表压减与一体化政务服务平台贯通情况开展实地核查评估\n\n正文第一段。\n";
        let cases = [
            ("plain-subtitle-short", short_md, false),
            ("plain-subtitle-long", long_md, false),
            ("plain-subtitle-landscape", long_md, true),
        ];
        for (name, markdown, landscape) in cases {
            let dir = sample_dir().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let mut input = base_input(TemplateKind::PlainDocument);
            if landscape {
                input.profile.landscape = true;
            }
            let outcome = crate::export::typst::write_pdf_with_base(
                &dir.join("typst.pdf"),
                &input,
                markdown,
                &display,
                &fonts,
                &numbering,
                &ElementMarks::default(),
                &dir,
            )
            .unwrap();
            save_page_images(&outcome.pdf, &dir);
        }

        let rl_dir = sample_dir().join("plain-subtitle-redline");
        std::fs::create_dir_all(&rl_dir).unwrap();
        let rl = crate::redline::build(
            "# 关于推进数字政府建设的意见\n\n<!-- [副标题] -->\n——以传统管理手段推进工作\n\n正文第一段。\n",
            "# 关于推进数字政府建设的意见\n\n<!-- [副标题] -->\n——以数据要素市场化配置改革为牵引\n\n正文第一段。\n",
        );
        let input = base_input(TemplateKind::PlainDocument);
        let outcome = crate::export::typst::write_pdf_with_base(
            &rl_dir.join("typst.pdf"),
            &input,
            &rl.markdown,
            &display,
            &fonts,
            &numbering,
            &ElementMarks::default(),
            &rl_dir,
        )
        .unwrap();
        save_page_images(&outcome.pdf, &rl_dir);

        let r_dir = sample_dir().join("research-official-subtitle");
        std::fs::create_dir_all(&r_dir).unwrap();
        let mut r_input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "公共数据授权运营机制研究报告".into(),
            ..Default::default()
        };
        r_input.research.template = crate::models::ResearchTemplate::Official;
        r_input.research.institution = "市大数据发展研究中心".into();
        let r_md = "# 公共数据授权运营机制研究报告\n<!-- [副标题] -->\n——基于数据要素市场化配置改革的制度设计与实施路径\n\n<!-- [目录] -->\n\n<!-- [正文] -->\n\n## 研究背景\n\n公共数据授权运营是释放数据要素价值的重要制度安排。本报告梳理现行制度框架，分析地方实践中的共性问题，并提出制度设计与实施路径建议。\n\n## 对策建议\n\n健全授权运营规则，完善收益分配机制。\n";
        let outcome = crate::export::typst::research::compile_pdf_with_base(
            &r_input, r_md, &numbering, &r_dir,
        )
        .unwrap();
        save_page_images(&outcome.pdf, &r_dir);
    }
}
