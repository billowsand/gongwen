//! 副标题版式相关告警的单元测试。

use super::*;
use crate::models::ResearchTemplate;

fn rules() -> SecurityRules {
    SecurityRules::default()
}

#[test]
fn valid_subtitle_has_no_warnings_and_invalid_positions_warn() {
    let plain = DraftInput {
        kind: TemplateKind::PlainDocument,
        ..Default::default()
    };

    let ok = validate(
        &plain,
        "# 标题\n\n<!-- [副标题] -->\n副标题\n\n正文。",
        &[],
        &rules(),
    );
    assert!(
        !ok.iter()
            .any(|w| w.contains("副标题标记") || w.contains("副标题版式")),
        "合法副标题不误报：{ok:?}"
    );

    let dangling = validate(
        &plain,
        "# 标题\n\n<!-- [副标题] -->\n\n正文。",
        &[],
        &rules(),
    );
    assert!(
        dangling
            .iter()
            .any(|w| w.contains("后应紧接一行副标题文字")),
        "悬空标记要提示：{dangling:?}"
    );

    let followed_by_list = validate(&plain, "# 标题\n\n<!-- [副标题] -->\n- 条目", &[], &rules());
    assert!(
        followed_by_list
            .iter()
            .any(|w| w.contains("后应紧接一行副标题文字")),
        "标记后紧跟列表也应按未接文字提示：{followed_by_list:?}"
    );

    let misplaced = validate(
        &plain,
        "# 标题\n\n正文先写一段。\n\n<!-- [副标题] -->\n——副标题",
        &[],
        &rules(),
    );
    assert!(
        misplaced.iter().any(|w| w.contains("副标题标记未生效")),
        "错位标记要提示：{misplaced:?}"
    );

    let letter = DraftInput {
        kind: TemplateKind::OfficialLetter,
        ..Default::default()
    };
    let other_kind = validate(
        &letter,
        "# 标题\n<!-- [副标题] -->\n——副标题",
        &[],
        &rules(),
    );
    assert!(
        other_kind.iter().any(|w| w.contains("副标题版式只用于")),
        "非支持文种给出说明：{other_kind:?}"
    );

    let mut research_official = DraftInput {
        kind: TemplateKind::ResearchReport,
        ..Default::default()
    };
    research_official.research.template = ResearchTemplate::Official;
    let ro = validate(
        &research_official,
        "# 报告题名\n\n<!-- [正文] -->\n\n<!-- [副标题] -->\n副标题\n\n## 章\n",
        &[],
        &rules(),
    );
    assert!(
        !ro.iter()
            .any(|w| w.contains("副标题标记") || w.contains("副标题版式")),
        "公文格式研究报告合法副标题不误报：{ro:?}"
    );

    research_official.research.template = ResearchTemplate::Classic;
    let rc = validate(
        &research_official,
        "# 报告题名\n\n<!-- [正文] -->\n\n<!-- [副标题] -->\n副标题\n\n## 章\n",
        &[],
        &rules(),
    );
    assert!(
        rc.iter().any(|w| w.contains("副标题版式只用于")),
        "经典模板提示不按副标题排：{rc:?}"
    );
}
