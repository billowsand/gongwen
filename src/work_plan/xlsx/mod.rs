//! 工作计划 Excel 的读写入口。
//!
//! 导出按两份样表（`examples/工作计划_路线图_测试样例.xlsx`、`examples/工作计划_周报表_测试样例.xlsx`）的版式；
//! 导入按同一版式还原成填报模型，认不出就报错而不是猜着读。

pub mod read;
pub mod roadmap;
pub mod weekly;

pub use roadmap::{RoadmapFilter, export_roadmap_xlsx};
pub use weekly::{WeeklyExportOptions, WeeklyFilter, export_single_week_xlsx, export_weekly_xlsx};

use anyhow::{Result, bail};

/// 一次导入解析出来的文档，确认后才落库。
pub enum ImportedDoc {
    Roadmap(Box<crate::work_plan::model::RoadmapDoc>),
    Weekly(Box<crate::work_plan::model::WeeklyDoc>),
}

/// 导入预览：解析结果与逐行提示。
pub struct ImportPreview {
    pub doc: ImportedDoc,
    pub warnings: Vec<String>,
}

impl ImportPreview {
    /// 一句话摘要，显示在导入确认条上。
    pub fn summary(&self) -> String {
        match &self.doc {
            ImportedDoc::Roadmap(doc) => {
                let (tasks, nodes) = doc.counts();
                format!(
                    "路线图「{}」：{} 个类别、{} 项重点任务、{} 个节点",
                    doc.title,
                    doc.categories.len(),
                    tasks,
                    nodes
                )
            }
            ImportedDoc::Weekly(doc) => {
                let weeks = doc.used_weeks();
                let period = crate::work_plan::week::period_label(&weeks);
                format!(
                    "周工作台账「{}」：{} 个组别、{} 项任务、{} 周填报{}",
                    doc.title,
                    doc.groups.len(),
                    doc.tasks.len(),
                    weeks.len(),
                    if period.is_empty() {
                        String::new()
                    } else {
                        format!("（{period}）")
                    }
                )
            }
        }
    }
}

/// 导入预览最多展示的提示条数，避免异常大表刷出成千上万条。
const MAX_PREVIEW_WARNINGS: usize = 200;

/// 截断过长的提示列表，并在末尾说明省略了多少条。
fn cap_warnings(warnings: &mut Vec<String>) {
    if warnings.len() > MAX_PREVIEW_WARNINGS {
        let extra = warnings.len() - MAX_PREVIEW_WARNINGS;
        warnings.truncate(MAX_PREVIEW_WARNINGS);
        warnings.push(format!("另有 {extra} 条提示已省略。"));
    }
}

/// 自动识别路线图或周工作报表并解析。读取与解析阶段的无效条目只记入提示，
/// 能读的条目照常导入（宽容策略）；只有整份工作簿完全无法识别时才报错。
pub fn parse_import(bytes: &[u8]) -> Result<ImportPreview> {
    let (sheets, mut warnings) = read::read_workbook_with_warnings(bytes)?;
    if roadmap::looks_like_roadmap(&sheets) {
        let mut parsed = roadmap::import_roadmap(&sheets)?;
        warnings.append(&mut parsed.warnings);
        cap_warnings(&mut warnings);
        return Ok(ImportPreview {
            doc: ImportedDoc::Roadmap(Box::new(parsed.doc)),
            warnings,
        });
    }
    if weekly::looks_like_weekly(&sheets) {
        let mut parsed = weekly::import_weekly(&sheets)?;
        warnings.append(&mut parsed.warnings);
        cap_warnings(&mut warnings);
        return Ok(ImportPreview {
            doc: ImportedDoc::Weekly(Box::new(parsed.doc)),
            warnings,
        });
    }
    bail!(
        "无法识别这份工作簿：既不像路线图（缺「重点任务」表头），也不像周工作报表（缺「任务名称 / 状态管理」表头）"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_the_two_sample_kinds() {
        let road = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/work-plan/路线图测试样例.xlsx"
        ))
        .unwrap();
        let preview = parse_import(&road).unwrap();
        assert!(matches!(preview.doc, ImportedDoc::Roadmap(_)));
        assert!(preview.summary().contains("路线图"));
        let week = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/work-plan/周报表测试样例.xlsx"
        ))
        .unwrap();
        let preview = parse_import(&week).unwrap();
        assert!(matches!(preview.doc, ImportedDoc::Weekly(_)));
        assert!(preview.summary().contains("周工作台账"));
        assert!(parse_import(b"not an xlsx").is_err());
    }

    /// 生成两份样表格式的导出文件到 tmp/，供人工用 Excel 打开核对版式。
    #[test]
    #[ignore = "写出路线图与周工作报表样张到 tmp/，供人工目视核对"]
    fn write_reference_exports() {
        let road = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/work-plan/路线图测试样例.xlsx"
        ))
        .unwrap();
        let doc = match parse_import(&road).unwrap().doc {
            ImportedDoc::Roadmap(doc) => doc,
            _ => panic!(),
        };
        let bytes = export_roadmap_xlsx(&doc, &RoadmapFilter::default()).unwrap();
        std::fs::create_dir_all("tmp").unwrap();
        std::fs::write("tmp/work-plan-roadmap-export.xlsx", bytes).unwrap();

        let week = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/work-plan/周报表测试样例.xlsx"
        ))
        .unwrap();
        let doc = match parse_import(&week).unwrap().doc {
            ImportedDoc::Weekly(doc) => doc,
            _ => panic!(),
        };
        let bytes = export_weekly_xlsx(
            &doc,
            &WeeklyExportOptions {
                weeks: vec![
                    "2026-11-02".into(),
                    "2026-11-09".into(),
                    "2026-11-16".into(),
                    "2026-11-23".into(),
                    "2026-11-30".into(),
                    "2026-12-07".into(),
                    "2026-12-14".into(),
                ],
                filter: WeeklyFilter::default(),
            },
        )
        .unwrap();
        std::fs::write("tmp/work-plan-weekly-export.xlsx", bytes).unwrap();
        let single = export_single_week_xlsx(&doc, "2026-11-02", &WeeklyFilter::default()).unwrap();
        std::fs::write("tmp/work-plan-single-week-export.xlsx", single).unwrap();
    }
}

/// 合成测试样表的测试数据：由程序按样表版式导出，内容全部为虚构测试内容。
#[cfg(test)]
pub(crate) fn synthetic_roadmap() -> crate::work_plan::model::RoadmapDoc {
    use crate::work_plan::model::*;
    fn node(
        id: &str,
        name: &str,
        due: &str,
        deliverable: &str,
        acceptance: &str,
        pairs: &[(&str, &str)],
    ) -> RoadNode {
        RoadNode {
            id: id.into(),
            name: name.into(),
            due_ym: due.into(),
            deliverable: deliverable.into(),
            acceptance: acceptance.into(),
            acceptance_items: Vec::new(),
            responsible: pairs
                .iter()
                .map(|(unit, owner)| Responsible {
                    unit: (*unit).into(),
                    owner: (*owner).into(),
                })
                .collect(),
            status: NodeStatus::None,
        }
    }
    fn task(id: &str, code: &str, sub: &str, name: &str, nodes: Vec<RoadNode>) -> RoadTask {
        RoadTask {
            id: id.into(),
            code: code.into(),
            subcategory: sub.into(),
            name: name.into(),
            nodes,
        }
    }
    fn category(id: &str, name: &str, tasks: Vec<RoadTask>) -> RoadCategory {
        RoadCategory {
            id: id.into(),
            name: name.into(),
            tasks,
        }
    }
    RoadmapDoc {
        id: "sample-roadmap".into(),
        title: "中心2026-2027年度重点工作推进路线图节点任务及检验标准".into(),
        note: "测试样例（内容为虚构测试数据）".into(),
        created_at: "2026-01-01T00:00:00+08:00".into(),
        updated_at: "2026-01-01T00:00:00+08:00".into(),
        revision: 1,
        manuscript_id: 0,
        categories: vec![
            category(
                "c1",
                "课程建设",
                vec![
                    task(
                        "t1",
                        "1",
                        "课程开发",
                        "建设跨学科实践课程群",
                        vec![
                            node(
                                "n1",
                                "完成课程群需求调研、行业岗位能力分析并形成覆盖三个年级的课程框架设计方案",
                                "2026-03",
                                "《跨学科实践课程群建设方案》（含需求调研报告、课程框架、实施路线图与保障条件清单）",
                                "1.覆盖三个年级并完成不少于30家合作单位、120名在校生和40名教师的问卷与访谈；\n2.课程框架经学术委员会论证通过，并形成问题清单、修改说明和专家论证意见",
                                &[
                                    ("教务处（课程建设与教学运行科）", "周明（课程建设负责人）"),
                                    ("教研中心（课程与教材研究室）", "林悦（课程开发专员）"),
                                ],
                            ),
                            node(
                                "n2",
                                "形成首批示范课程包并完成两轮试讲、评价量规试用与复核改进",
                                "2026-09",
                                "示范课程包（10门，含教学设计、课件、学习任务单与评价量规）",
                                "1.每门课程均含完整的教学设计与评价量规，并由课程负责人、教研室主任逐项审核确认；\n2.完成两轮试讲，形成课堂观察记录、问题清单、改进说明和专家复核结论",
                                &[("教务处（课程建设与教学运行科）", "周明（课程建设负责人）")],
                            ),
                        ],
                    ),
                    task(
                        "t2",
                        "2",
                        "教学评价",
                        "推进过程性评价改革",
                        vec![
                            node(
                                "n3",
                                "发布评价改革实施细则",
                                "2026-06",
                                "《过程性评价实施细则》",
                                "1.明确三类评价工具；\n2.面向全体教师开展培训",
                                &[("教研中心", "林悦"), ("质量办", "高远")],
                            ),
                            node(
                                "n4",
                                "完成一学期试点总结",
                                "2026-12",
                                "试点总结报告",
                                "1.覆盖四个试点班级；\n2.形成改进清单",
                                &[("质量办", "高远"), ("教务处", "周明"), ("教研中心", "林悦")],
                            ),
                        ],
                    ),
                ],
            ),
            category(
                "c2",
                "队伍发展",
                vec![
                    task(
                        "t3",
                        "3",
                        "教师研修",
                        "实施青年教师导师制",
                        vec![
                            node(
                                "n5",
                                "完成导师结对与计划备案",
                                "2026-05",
                                "结对名单与研修计划",
                                "1.结对覆盖率不低于九成；\n2.计划经教研组审核",
                                &[("人事处", "陈晨")],
                            ),
                            node(
                                "n6",
                                "开展中期课堂展示评估",
                                "2026-11",
                                "课堂展示评估记录",
                                "1.每人完成一节展示课；\n2.评估意见反馈到人",
                                &[("人事处", "陈晨"), ("教研中心", "林悦")],
                            ),
                        ],
                    ),
                    task(
                        "t4",
                        "4",
                        "骨干培养",
                        "组建学科骨干教师工作坊",
                        vec![node(
                            "n7",
                            "挂牌成立骨干教师工作坊",
                            "2027-04",
                            "工作坊建设方案",
                            "1.明确两个研究方向；\n2.完成首期成员遴选",
                            &[("人事处", "陈晨"), ("教务处", "周明")],
                        )],
                    ),
                ],
            ),
            category(
                "c3",
                "数字校园",
                vec![
                    task(
                        "t5",
                        "5",
                        "平台建设",
                        "升级校园综合服务平台",
                        vec![
                            node(
                                "n8",
                                "完成平台需求梳理与选型",
                                "2026-04",
                                "需求清单与选型报告",
                                "1.覆盖教务、学工、后勤三类流程；\n2.通过信息化领导小组审议",
                                &[("信息中心", "高远"), ("办公室", "赵岚")],
                            ),
                            node(
                                "n9",
                                "上线核心流程试运行",
                                "2026-10",
                                "平台试运行报告",
                                "1.至少三类流程线上办理；\n2.收集并处理首批反馈问题",
                                &[("信息中心", "高远")],
                            ),
                            node(
                                "n10",
                                "完成平台验收与全面推广",
                                "2027-06",
                                "验收报告与推广方案",
                                "1.试运行问题全部闭环；\n2.完成两轮业务培训",
                                &[("信息中心", "高远"), ("办公室", "赵岚")],
                            ),
                        ],
                    ),
                    task(
                        "t6",
                        "6",
                        "数据治理",
                        "建设校园数据资源目录",
                        vec![
                            node(
                                "n11",
                                "发布数据资源目录管理办法",
                                "2027-01",
                                "管理办法与目录初稿",
                                "1.明确数据责任单位；\n2.完成首轮目录核对",
                                &[("信息中心", "高远"), ("质量办", "高远")],
                            ),
                            node(
                                "n12",
                                "完成数据目录年度更新",
                                "2027-05",
                                "年度数据资源目录",
                                "1.重点业务数据全部入目录；\n2.责任到人并签认",
                                &[("信息中心", "高远")],
                            ),
                        ],
                    ),
                ],
            ),
        ],
    }
}

#[cfg(test)]
pub(crate) fn synthetic_weekly() -> crate::work_plan::model::WeeklyDoc {
    use crate::work_plan::model::*;
    let mut doc = WeeklyDoc {
        id: "sample-weekly".into(),
        title: "中心办公室周工作任务统筹推进表".into(),
        note: "测试样例（内容为虚构测试数据）".into(),
        created_at: "2026-01-01T00:00:00+08:00".into(),
        updated_at: "2026-01-01T00:00:00+08:00".into(),
        revision: 1,
        manuscript_id: 0,
        groups: vec![
            WeekGroup {
                id: "g1".into(),
                name: "教学运行".into(),
            },
            WeekGroup {
                id: "g2".into(),
                name: "学生发展".into(),
            },
            WeekGroup {
                id: "g3".into(),
                name: "后勤保障".into(),
            },
            WeekGroup {
                id: "g4".into(),
                name: "安全保卫".into(),
            },
        ],
        tasks: Vec::new(),
        entries: Vec::new(),
    };
    type TaskRow<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str, &'a [&'a str]);
    let task_rows: [TaskRow; 11] = [
        (
            "t1",
            "g1",
            "1-1",
            "课表编排、调课申请处理与跨校区教学资源统筹",
            "年度工作要点与学期教学运行专项安排",
            &["周明（教学运行科）", "林悦（教务值班）"],
        ),
        ("t2", "g1", "1-2", "期中教学检查", "年度工作要点", &["高远"]),
        (
            "t3",
            "g1",
            "1-3",
            "实验实训室排课协调",
            "业务工作",
            &["林悦", "高远"],
        ),
        ("t4", "g2", "2-1", "校园读书月活动", "专项工作", &["陈晨"]),
        (
            "t5",
            "g2",
            "2-2",
            "学生社团招新",
            "业务工作",
            &["陈晨", "周明"],
        ),
        ("t6", "g2", "2-3", "心理健康教育讲座", "上级通知", &["陈晨"]),
        ("t7", "g3", "3-1", "食堂食品安全检查", "例行工作", &["吴桐"]),
        (
            "t8",
            "g3",
            "3-2",
            "冬季供暖设备巡检",
            "例行工作",
            &["吴桐", "高远"],
        ),
        ("t9", "g3", "3-3", "校园绿化补植", "年度工作要点", &["吴桐"]),
        ("t10", "g4", "4-1", "消防疏散演练", "上级通知", &["赵岚"]),
        (
            "t11",
            "g4",
            "4-2",
            "门禁系统升级验收",
            "专项工作",
            &["赵岚"],
        ),
    ];
    for (id, group, code, name, source, owners) in task_rows {
        doc.tasks.push(WeekTask {
            id: id.into(),
            group_id: group.into(),
            code: code.into(),
            name: name.into(),
            source: source.into(),
            owners: owners.iter().map(|owner| (*owner).into()).collect(),
            archived: false,
        });
    }
    let weeks = [
        "2026-11-02",
        "2026-11-09",
        "2026-11-16",
        "2026-11-23",
        "2026-11-30",
        "2026-12-07",
        "2026-12-14",
    ];
    // 每个任务的周填报（计划、执行、状态）；None 表示这一周没有安排。
    let plans: [&[(&str, &str, WeekStatus)]; 11] = [
        &[
            (
                "完成三个校区下学期课表初排，梳理跨学院合班、分层教学与实验课冲突，形成调课窗口和审批流程说明",
                "已完成三个校区课表初排并核对126个教学班，发现9处教室与师资冲突；其中6处已现场调整，剩余3处涉及跨学院合班，已形成书面协调清单并约定本周五前复核。",
                WeekStatus::Normal,
            ),
            (
                "根据协调清单复核跨学院合班方案，发布调课与补课办理指引，完成首轮课表发布和教务系统数据校验",
                "本周完成跨学院合班方案复核，发布调课与补课办理指引；完成教务系统首轮数据校验，修正5条教室容量与排课时间冲突记录。",
                WeekStatus::Normal,
            ),
            (
                "检查首周课表执行情况，逐项核对跨校区通勤、实验课连排和临时调课记录，形成周报与整改台账",
                "抽查18个教学班和6个实验课堂，首周课表总体执行正常；发现2处跨校区通勤时间偏紧，已调整上课地点并通知任课教师。",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "制定期中教学检查方案",
                "方案已下发，明确检查指标",
                WeekStatus::Normal,
            ),
            (
                "分组开展听课与教案检查",
                "完成一半班级听课，发现两处问题",
                WeekStatus::Watch,
            ),
            (
                "汇总检查情况并形成通报",
                "通报初稿完成，待领导审阅",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "协调实训室临时使用申请",
                "协调完成 4 项临时使用申请",
                WeekStatus::Normal,
            ),
            (
                "排查实训室设备故障",
                "两台设备报修，已联系维修",
                WeekStatus::Watch,
            ),
            (
                "跟踪维修进度并复核",
                "维修完成，设备恢复使用",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "拟定读书月活动方案",
                "方案完成并报领导审定",
                WeekStatus::Normal,
            ),
            (
                "发布活动通知并组织报名",
                "通知已发布，报名班级 12 个",
                WeekStatus::Normal,
            ),
            (
                "筹备开幕式与首场分享会",
                "开幕式流程确定，嘉宾已确认",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "统计社团招新意向",
                "完成意向统计，共 18 个社团",
                WeekStatus::Normal,
            ),
            (
                "组织社团招新集中展示",
                "集中展示两天，参与学生约 600 人",
                WeekStatus::Normal,
            ),
            (
                "完成社团注册与名单公示",
                "名单公示中，尚有 2 个社团材料不全",
                WeekStatus::Watch,
            ),
        ],
        &[
            (
                "确定讲座主题与主讲人",
                "主题与主讲人已确定",
                WeekStatus::Normal,
            ),
            (
                "落实场地与宣传材料",
                "场地已落实，宣传材料待审",
                WeekStatus::Watch,
            ),
            (
                "举办心理健康教育讲座",
                "讲座完成，参加学生 180 人",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "开展食堂日常食品安全检查",
                "检查发现两处记录不规范，已要求整改",
                WeekStatus::Watch,
            ),
            ("复查整改情况", "整改完成，台账补齐", WeekStatus::Normal),
            (
                "组织食品安全知识培训",
                "培训完成，食堂人员全部参加",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "编制供暖设备巡检计划",
                "计划已编制，覆盖三栋楼",
                WeekStatus::Normal,
            ),
            (
                "逐层巡检并记录问题",
                "发现阀门渗漏一处，已报修",
                WeekStatus::Lag,
            ),
            (
                "跟踪维修并完成复查",
                "维修完成，供暖恢复正常",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "统计绿化缺损点位",
                "统计完成，共 14 处补植点位",
                WeekStatus::Normal,
            ),
            (
                "询价并确定补植苗木",
                "苗木采购因比价流程延后",
                WeekStatus::Lag,
            ),
            (
                "组织补植施工",
                "补植完成 10 处，余下下周继续",
                WeekStatus::Watch,
            ),
        ],
        &[
            ("制定消防疏散演练方案", "方案完成并报批", WeekStatus::Normal),
            (
                "开展演练前培训与预演",
                "完成两个楼层的预演",
                WeekStatus::Normal,
            ),
            (
                "组织消防疏散演练",
                "演练完成，撤离用时达标",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "联调门禁系统升级功能",
                "联调发现两处门禁数据不同步",
                WeekStatus::Watch,
            ),
            (
                "协调厂商修复并复测",
                "问题修复，复测通过",
                WeekStatus::Normal,
            ),
            (
                "组织验收并移交运维",
                "验收会议完成，资料移交",
                WeekStatus::Normal,
            ),
        ],
    ];
    for (task_index, entries) in plans.iter().enumerate() {
        let task_id = doc.tasks[task_index].id.clone();
        let task_name = doc.tasks[task_index].name.clone();
        for (week_index, week_start) in weeks.iter().enumerate() {
            let (plan, exec, status) = if week_index < entries.len() {
                let (plan, exec, status) = entries[week_index];
                (plan.to_string(), exec.to_string(), status)
            } else {
                // 后面几周按前一周的节奏推进，保证跨月（12 月）也有填报。
                let status = if task_index == 0 && week_index == 5 {
                    WeekStatus::Watch
                } else {
                    WeekStatus::Normal
                };
                (
                    format!("按计划推进{}（第{}周安排）", task_name, week_index + 1),
                    "完成本周安排，情况正常，无遗留问题".to_string(),
                    status,
                )
            };
            doc.entries.push(WeekEntry {
                task_id: task_id.clone(),
                week_start: week_start.to_string(),
                plan,
                exec,
                status,
            });
        }
    }
    doc
}

/// 生成两份合成测试样表：一份放到 examples/ 供人工参考，一份作为测试夹具。
#[test]
#[ignore = "写出合成测试样表（路线图与周报表）到 examples/ 与 tests/fixtures/work-plan/"]
pub(crate) fn write_synthetic_samples() {
    let road = synthetic_roadmap();
    let bytes = export_roadmap_xlsx(&road, &RoadmapFilter::default()).unwrap();
    std::fs::write("examples/工作计划_路线图_测试样例.xlsx", &bytes).unwrap();
    std::fs::write("tests/fixtures/work-plan/路线图测试样例.xlsx", &bytes).unwrap();

    let weekly = synthetic_weekly();
    let weeks: Vec<String> = weekly.used_weeks();
    let bytes = export_weekly_xlsx(
        &weekly,
        &WeeklyExportOptions {
            weeks,
            filter: WeeklyFilter::default(),
        },
    )
    .unwrap();
    std::fs::write("examples/工作计划_周报表_测试样例.xlsx", &bytes).unwrap();
    std::fs::write("tests/fixtures/work-plan/周报表测试样例.xlsx", &bytes).unwrap();
}

/// 生成大规模测试数据：用于验证新视图的分页、懒加载 / 展开、长文本与多类别。
#[cfg(test)]
fn large_roadmap_for_test() -> crate::work_plan::model::RoadmapDoc {
    use crate::work_plan::model::*;

    const CATEGORIES: [&str; 6] = [
        "课程建设",
        "队伍发展",
        "数字校园",
        "科研与社会服务",
        "校园文化",
        "后勤保障",
    ];
    const SHORT_NAMES: [&str; 6] = ["课程", "队伍", "数字校园", "科研服务", "文化", "保障"];
    const ACTIONS: [&str; 20] = [
        "现状调研",
        "方案研制",
        "制度建设",
        "试点推进",
        "平台升级",
        "队伍建设",
        "流程优化",
        "质量评估",
        "协同联动",
        "成果推广",
        "风险排查",
        "资源整合",
        "标准修订",
        "能力培训",
        "专项督查",
        "数据治理",
        "品牌培育",
        "长效机制",
        "案例评选",
        "年度验收",
    ];
    const SUBCATEGORIES: [&str; 4] = ["规划统筹", "实施推进", "质量评估", "支持保障"];
    const PEOPLE: [(&str, &str); 8] = [
        ("教务处（课程建设与教学运行科）", "周明（课程建设负责人）"),
        ("教务处（课程建设与教学运行科）", "林悦（课程开发专员）"),
        ("学生工作处（学生发展中心）", "陈晨（学生工作科）"),
        ("信息化建设与管理中心", "高远（信息化建设负责人）"),
        ("后勤管理处（综合保障科）", "吴桐（后勤保障科）"),
        ("党委宣传部（校园文化科）", "赵岚（校园文化科）"),
        ("质量监控与评估中心", "孙宁（质量评估科）"),
        ("科研处（成果转化办公室）", "钱程（科研管理科）"),
    ];
    fn add_months((year, month): (i32, u32), offset: i32) -> String {
        let zero = year * 12 + month as i32 - 1 + offset;
        format!("{:04}-{:02}", zero.div_euclid(12), zero.rem_euclid(12) + 1)
    }

    let mut doc = RoadmapDoc::blank("中心2026—2027年度重点工作推进路线图（大规模测试数据）");
    doc.note = "6个类别、120项重点任务、240个节点；名称、节点、成果与验收内容按长短分档，全部为虚构测试数据。".into();
    for (ci, category_name) in CATEGORIES.iter().enumerate() {
        let mut tasks = Vec::with_capacity(20);
        for local in 0..20usize {
            let action = ACTIONS[local];
            let short = SHORT_NAMES[ci];
            let task_name = match local % 4 {
                0 => format!("{short}·{action}"),
                1 => format!("{short}重点{action}专项"),
                2 => format!("围绕{short}开展{action}，梳理问题清单并形成阶段改进台账"),
                _ => format!(
                    "统筹推进{short}领域{action}，同步完善跨部门协同、过程留痕与结果复核机制"
                ),
            };
            let mut nodes = Vec::with_capacity(2);
            for ni in 0..2usize {
                let seq = local * 2 + ni;
                let node_name = match seq % 4 {
                    0 => format!("{action}方案"),
                    1 => format!("完成{action}阶段任务"),
                    2 => format!("开展{action}现状调研并形成问题清单、需求分析与实施建议"),
                    _ => format!("完成{action}阶段成果编制并组织专题论证、意见征求与修订完善"),
                };
                let start = (local + ci * 2) % 10;
                let due_offset = if ni == 0 {
                    start
                } else {
                    (start + 2 + ((ci + local + ni) % 5)).min(15)
                };
                let deliverable = match seq % 3 {
                    0 => "工作方案".to_string(),
                    1 => "阶段工作方案与任务台账".to_string(),
                    _ => format!("《{action}阶段工作方案》、问题清单、任务台账及配套说明材料"),
                };
                let item_count = 1 + ((ci + local + ni) % 3);
                let acceptance = (0..item_count)
                    .map(|ai| {
                        let text = match (seq + ai) % 3 {
                            0 => "形成阶段成果".to_string(),
                            1 => "阶段成果经责任部门审核通过并完成归档".to_string(),
                            _ => {
                                let count = 2 + ((ci + local + ai) % 4);
                                format!(
                                    "覆盖不少于{count}个重点场景，形成问题清单、整改台账和复核意见，经专题会议审议通过并明确下一阶段责任分工"
                                )
                            }
                        };
                        format!("{}.{text}", ai + 1)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let pair_count = 1 + ((local + ni) % 3);
                let primary = (ci * 3 + local + ni) % PEOPLE.len();
                let responsible = (0..pair_count)
                    .map(|offset| {
                        let person = PEOPLE[(primary + offset * 2) % PEOPLE.len()];
                        Responsible {
                            unit: person.0.into(),
                            owner: person.1.into(),
                        }
                    })
                    .collect();
                nodes.push(RoadNode {
                    id: format!("large-road-{ci}-{local}-{ni}"),
                    name: node_name,
                    due_ym: add_months((2026, 3), due_offset as i32),
                    deliverable,
                    acceptance,
                    acceptance_items: Vec::new(),
                    responsible,
                    status: NodeStatus::None,
                });
            }
            tasks.push(RoadTask {
                id: format!("large-road-task-{ci}-{local}"),
                code: format!("{}-{:02}", ci + 1, local + 1),
                subcategory: SUBCATEGORIES[local % SUBCATEGORIES.len()].into(),
                name: task_name,
                nodes,
            });
        }
        doc.categories.push(RoadCategory {
            id: format!("large-road-cat-{ci}"),
            name: (*category_name).into(),
            tasks,
        });
    }
    doc
}

#[cfg(test)]
fn large_weekly_for_test() -> crate::work_plan::model::WeeklyDoc {
    use crate::work_plan::model::*;

    const GROUPS: [(&str, [&str; 4]); 6] = [
        (
            "教学运行",
            [
                "周明（教学运行科）",
                "林悦（教务值班）",
                "高远（教务科）",
                "孙宁（综合协调科）",
            ],
        ),
        (
            "学生发展",
            [
                "陈晨（学生工作科）",
                "何静（学生工作科）",
                "高远（教务科）",
                "钱程（质量建设科）",
            ],
        ),
        (
            "后勤保障",
            [
                "吴桐（后勤保障科）",
                "鲁宁（后勤保障科）",
                "孙宁（综合协调科）",
                "赵岚（安全保卫科）",
            ],
        ),
        (
            "安全保卫",
            [
                "赵岚（安全保卫科）",
                "沈安（安全保卫科）",
                "孙宁（综合协调科）",
                "钱程（质量建设科）",
            ],
        ),
        (
            "综合协调",
            [
                "孙宁（综合协调科）",
                "钱程（质量建设科）",
                "周明（教学运行科）",
                "高远（教务科）",
            ],
        ),
        (
            "质量建设",
            [
                "钱程（质量建设科）",
                "何静（学生工作科）",
                "林悦（教务值班）",
                "鲁宁（后勤保障科）",
            ],
        ),
    ];
    const FOCUS: [[&str; 10]; 6] = [
        [
            "课表编排",
            "教学检查",
            "实训排课",
            "考务组织",
            "跨校区协调",
            "课堂质量",
            "教材选用",
            "教学档案",
            "选课服务",
            "教研活动",
        ],
        [
            "新生入学",
            "班团建设",
            "心理健康",
            "生涯规划",
            "就业帮扶",
            "宿舍文化",
            "资助育人",
            "家校沟通",
            "社会实践",
            "学生议事",
        ],
        [
            "餐饮服务",
            "设施维修",
            "绿化养护",
            "能源管理",
            "校产台账",
            "宿舍维修",
            "通勤保障",
            "采购验收",
            "节约校园",
            "应急抢修",
        ],
        [
            "消防演练",
            "门禁管理",
            "隐患排查",
            "夜间巡逻",
            "访客登记",
            "校园周边",
            "反诈宣传",
            "应急预案",
            "实验室安全",
            "大型活动安保",
        ],
        [
            "会议组织",
            "督查督办",
            "信息报送",
            "值班调度",
            "印章管理",
            "接待联络",
            "文件流转",
            "制度清理",
            "跨部门会商",
            "年度要点",
        ],
        [
            "质量监测",
            "督导听课",
            "专业评估",
            "教学诊改",
            "数据采集",
            "满意度调查",
            "标准修订",
            "成果验收",
            "案例评选",
            "内控制度",
        ],
    ];
    const SOURCES: [&str; 8] = [
        "年度工作要点",
        "学期教学运行专项安排",
        "上级通知",
        "专项工作",
        "部门年度计划",
        "师生诉求",
        "校长办公会纪要",
        "质量监测反馈",
    ];
    const WEEKS: [&str; 7] = [
        "2026-11-02",
        "2026-11-09",
        "2026-11-16",
        "2026-11-23",
        "2026-11-30",
        "2026-12-07",
        "2026-12-14",
    ];

    let mut doc = WeeklyDoc::blank("中心办公室周工作任务统筹推进表（大规模测试数据）");
    doc.note =
        "6个组别、120项任务、7周填报；任务名称与每周计划、执行长短混排，全部为虚构测试数据。"
            .into();
    for (gi, (name, _)) in GROUPS.iter().enumerate() {
        doc.groups.push(WeekGroup {
            id: format!("large-week-group-{gi}"),
            name: (*name).into(),
        });
    }
    for ti in 0..120usize {
        let gi = ti / 20;
        let local = ti % 20;
        let base = FOCUS[gi][local % FOCUS[gi].len()];
        let phase = if local < 10 { "启动" } else { "深化" };
        let task_name = match local % 4 {
            0 => format!("{phase}{base}"),
            1 => format!("{phase}{base}专项工作"),
            2 => format!("{phase}{base}，同步完善跨科室协同、过程留痕与结果复核机制"),
            _ => format!(
                "围绕年度重点工作{phase}{base}，分阶段形成问题清单、整改台账和可检验的阶段成果"
            ),
        };
        let group_owners = &GROUPS[gi].1;
        let mut owners = vec![group_owners[0], group_owners[1]];
        if local % 3 == 0 {
            owners.push(group_owners[2]);
        }
        if local % 5 == 0 {
            owners.push(group_owners[3]);
        }
        if local % 7 == 0 {
            owners = group_owners.to_vec();
        }
        owners.sort();
        owners.dedup();
        let task_id = format!("large-week-task-{ti}");
        doc.tasks.push(WeekTask {
            id: task_id.clone(),
            group_id: format!("large-week-group-{gi}"),
            code: format!("{}-{:02}", gi + 1, local + 1),
            name: task_name,
            source: SOURCES[ti % SOURCES.len()].into(),
            owners: owners.into_iter().map(str::to_string).collect(),
            archived: false,
        });
        for (wi, week_start) in WEEKS.iter().enumerate() {
            let plan = match (ti + wi * 2) % 4 {
                0 => format!("推进{base}本周节点"),
                1 => format!("完成{base}阶段核对，更新任务台账与问题清单"),
                2 => format!(
                    "围绕{base}细化任务分工，完成材料收集、现场核对和跨科室会商，形成本周可检查的阶段成果"
                ),
                _ => format!(
                    "持续推进{base}，重点核对关键节点、责任分工和风险清单，完成资料归档并提出下一周改进安排与协同需求"
                ),
            };
            let exec = match (ti + wi * 3) % 4 {
                0 => "已完成本周安排".to_string(),
                1 => format!("已按计划推进{base}，相关资料归档"),
                2 => format!(
                    "已围绕{base}完成任务分解和现场核对，形成问题清单与整改台账，相关材料已归档"
                ),
                _ => format!("{base}已完成阶段核对，两项跨科室事项仍需协调，已约定期限复核"),
            };
            let status = match (ti * 7 + wi * 3) % 13 {
                0 | 1 => WeekStatus::Lag,
                2..=4 => WeekStatus::Watch,
                _ => WeekStatus::Normal,
            };
            doc.entries.push(WeekEntry {
                task_id: task_id.clone(),
                week_start: (*week_start).into(),
                plan,
                exec,
                status,
            });
        }
    }
    doc
}

#[test]
#[ignore = "写出包含 5+ 类 / 100+ 项及长短文本的大规模测试 Excel 到 dist/test-data/"]
fn write_large_work_plan_testbooks() {
    use std::path::PathBuf;

    let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("dist/test-data");
    std::fs::create_dir_all(&out_dir).unwrap();

    let roadmap = large_roadmap_for_test();
    let roadmap_bytes = export_roadmap_xlsx(&roadmap, &RoadmapFilter::default()).unwrap();
    let roadmap_path = out_dir.join("路线图_大规模测试_6类120任务_240节点.xlsx");
    std::fs::write(&roadmap_path, &roadmap_bytes).unwrap();
    let preview = parse_import(&roadmap_bytes).unwrap();
    assert!(preview.warnings.is_empty(), "{:?}", preview.warnings);
    let (categories, tasks, nodes) = match &preview.doc {
        ImportedDoc::Roadmap(doc) => {
            let (tasks, nodes) = doc.counts();
            (doc.categories.len(), tasks, nodes)
        }
        _ => panic!("应识别为路线图"),
    };
    assert_eq!((categories, tasks, nodes), (6, 120, 240));
    println!("{}：{}", roadmap_path.display(), preview.summary());
    println!("路线图文件 {} 字节", roadmap_bytes.len());

    let weekly = large_weekly_for_test();
    let weeks = weekly.used_weeks();
    let weekly_bytes = export_weekly_xlsx(
        &weekly,
        &WeeklyExportOptions {
            weeks: weeks.clone(),
            filter: WeeklyFilter::default(),
        },
    )
    .unwrap();
    let weekly_path = out_dir.join("周工作计划_大规模测试_6组120任务_7周.xlsx");
    std::fs::write(&weekly_path, &weekly_bytes).unwrap();
    let preview = parse_import(&weekly_bytes).unwrap();
    assert!(preview.warnings.is_empty(), "{:?}", preview.warnings);
    let (groups, tasks, imported_weeks) = match &preview.doc {
        ImportedDoc::Weekly(doc) => (doc.groups.len(), doc.tasks.len(), doc.used_weeks().len()),
        _ => panic!("应识别为周工作计划"),
    };
    assert_eq!((groups, tasks, imported_weeks), (6, 120, 7));
    assert_eq!(weekly.entries.len(), 840);
    println!("{}：{}", weekly_path.display(), preview.summary());
    println!("周工作计划文件 {} 字节", weekly_bytes.len());
}
