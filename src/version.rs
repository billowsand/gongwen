/// 窗口标题不展示版本号；软件版本仍以 Cargo.toml 为唯一来源。
/// 默认（非 AI）版是「公文助手」，单独编译的 AI 版是「公文助手 AI 版」。
/// 与 `build.rs` 的 Windows 版本资源、安装包 AppName 保持一致。
pub const APP_TITLE: &str = if cfg!(feature = "ai-workbench") {
    "公文助手 AI 版"
} else {
    "公文助手"
};
/// Wayland app_id、桌面文件名与窗口规则共同使用的稳定标识。
/// 这里刻意不随显示名调整：两版的配置目录、单实例通道与桌面文件名
/// 早已按这个标识落盘，改名会让旧数据与旧安装找不到自己。
pub const APP_ID: &str = if cfg!(feature = "ai-workbench") {
    "cn.localtools.GongwenAssistant"
} else {
    "cn.localtools.GongwenAssistantNoAi"
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_uses_three_numeric_components() {
        let components = env!("CARGO_PKG_VERSION").split('.').collect::<Vec<_>>();
        assert_eq!(components.len(), 3, "版本号必须使用 x.x.x 格式");
        assert!(
            components
                .iter()
                .all(|component| component.parse::<u64>().is_ok()),
            "版本号的每一段都必须是非负整数"
        );
    }

    #[test]
    fn app_title_names_the_compiled_edition() {
        #[cfg(feature = "ai-workbench")]
        assert_eq!(APP_TITLE, "公文助手 AI 版");
        #[cfg(not(feature = "ai-workbench"))]
        assert_eq!(APP_TITLE, "公文助手");
    }

    #[test]
    fn app_id_is_a_stable_reverse_dns_identifier() {
        assert!(!APP_ID.contains(char::is_whitespace));

        #[cfg(feature = "ai-workbench")]
        {
            assert_eq!(APP_ID, "cn.localtools.GongwenAssistant");
            let desktop = include_str!("../assets/linux/cn.localtools.GongwenAssistant.desktop");
            assert!(desktop.contains(&format!("Icon={APP_ID}")));
            assert!(desktop.contains(&format!("StartupWMClass={APP_ID}")));
        }
        #[cfg(not(feature = "ai-workbench"))]
        assert_eq!(APP_ID, "cn.localtools.GongwenAssistantNoAi");
    }
}
