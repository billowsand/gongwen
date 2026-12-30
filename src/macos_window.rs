/// AppKit 标题栏中需要由 egui 避让的原生控件尺寸。
#[derive(Clone, Copy, Debug)]
pub(crate) struct NativeTitlebarMetrics {
    traffic_lights_size: egui::Vec2,
}

/// 红绿灯关闭按钮左边沿到窗口左边缘的距离（原生点，egui 点在默认缩放比例下相同）。
/// 系统默认约 9pt，取 10pt 使整组圆点与顶栏左内边距对齐；右侧避让在 `reserved_size` 里再加 10pt。
#[cfg(target_os = "macos")]
pub(crate) const TRAFFIC_LIGHT_LEFT_MARGIN: f32 = 10.0;

impl NativeTitlebarMetrics {
    #[cfg(target_os = "macos")]
    const FALLBACK: Self = Self {
        traffic_lights_size: egui::vec2(78.0, 32.0),
    };

    /// 顶栏为原生红绿灯与顶部控件预留的尺寸。
    /// macOS 原生全屏时标题栏与红绿灯都隐藏（红绿灯在独立窗口里），不再预留，
    /// 左簇直接贴到窗口左侧。
    pub(crate) fn reserved_size(self, ctx: &egui::Context, fullscreen: bool) -> egui::Vec2 {
        if fullscreen {
            return egui::Vec2::ZERO;
        }
        self.traffic_lights_size / ctx.zoom_factor().max(0.1) + egui::vec2(10.0, 0.0)
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn configure_native_titlebar(
    cc: &eframe::CreationContext<'_>,
) -> Option<NativeTitlebarMetrics> {
    // 即使极少数环境下拿不到 raw handle，也仍然是由 main.rs 创建的原生
    // AppKit 标题栏；只对避让宽度使用标准尺寸兜底，不能误画一套右侧按钮。
    Some(configure_native_titlebar_impl(cc).unwrap_or(NativeTitlebarMetrics::FALLBACK))
}

#[cfg(target_os = "macos")]
fn configure_native_titlebar_impl(
    cc: &eframe::CreationContext<'_>,
) -> Option<NativeTitlebarMetrics> {
    use objc2::rc::Retained;
    use objc2_app_kit::{NSView, NSWindowButton, NSWindowCollectionBehavior, NSWindowStyleMask};
    use objc2_foundation::MainThreadMarker;
    use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

    MainThreadMarker::new()?;
    let window_handle = cc.window_handle().ok()?;
    let raw_handle = window_handle.as_raw();
    let RawWindowHandle::AppKit(handle) = raw_handle else {
        return None;
    };

    // SAFETY: raw-window-handle 保证该指针在窗口存活期内是有效的 NSView，
    // 且它是非空指针（`NonNull`）；`Retained::retain` 只把它 retain 一次（+1），
    // 之后由 `Retained` 负责 release，生命周期不越过本函数。
    // 上面的 `MainThreadMarker` 保证我们在主线程上做这件事（AppKit 要求）。
    let view = unsafe { Retained::<NSView>::retain(handle.ns_view.as_ptr().cast()) }?;
    let window = view.window()?;

    // 这些能力位必须属于窗口本身，而不只是创建按钮时使用的外观参数。
    // AppKit 的关闭、最小化、缩放和全屏都会检查相应能力位。
    let required_style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable
        | NSWindowStyleMask::FullSizeContentView;
    window.setStyleMask(window.styleMask() | required_style);

    // 声明它是可进入独立 Space 的主窗口，并允许现代 macOS 在绿色按钮
    // 悬停菜单中提供左右平铺等窗口形态。
    // SAFETY: AppKit 的 `collectionBehavior` 只能在主线程读写；本函数开头
    // 已用 `MainThreadMarker` 确认过主线程，`window` 是上面 retain 出来的
    // 有效对象。
    let mut behavior = unsafe { window.collectionBehavior() };
    behavior.remove(
        NSWindowCollectionBehavior::FullScreenNone
            | NSWindowCollectionBehavior::FullScreenDisallowsTiling,
    );
    behavior.insert(
        NSWindowCollectionBehavior::FullScreenPrimary
            | NSWindowCollectionBehavior::FullScreenAllowsTiling,
    );
    // SAFETY: 同上：主线程 + 有效的 `window`。
    unsafe { window.setCollectionBehavior(behavior) };

    // 使用 NSWindow 自己的按钮实例，保留系统目标/动作、Option 点击、
    // 全屏过渡动画、悬停菜单和辅助功能信息，不再手工绑定 performZoom:。
    for kind in [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ] {
        let button = window.standardWindowButton(kind)?;
        button.setHidden(false);
        button.setEnabled(true);
    }

    let chrome = eframe::WindowChromeMetrics::from_window_handle(&raw_handle)?;
    Some(NativeTitlebarMetrics {
        traffic_lights_size: chrome.traffic_lights_size,
    })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn configure_native_titlebar(
    _cc: &eframe::CreationContext<'_>,
) -> Option<NativeTitlebarMetrics> {
    None
}

/// 解锁后补建工作区时拿不到 `CreationContext`：按标准尺寸兜底，只影响
/// macOS 顶栏的避让宽度，与创建时测量失败后的兜底值一致。
#[cfg(target_os = "macos")]
pub(crate) fn configure_native_titlebar_fallback() -> Option<NativeTitlebarMetrics> {
    Some(NativeTitlebarMetrics::FALLBACK)
}

/// 其它平台没有原生标题栏，兜底同样是无。
#[cfg(not(target_os = "macos"))]
pub(crate) fn configure_native_titlebar_fallback() -> Option<NativeTitlebarMetrics> {
    None
}

/// 按 macOS“桌面与程序坞”中的标题栏双击偏好执行动作。
/// 未配置时采用系统常见默认值“缩放”。
#[cfg(target_os = "macos")]
pub(crate) fn perform_titlebar_double_click() {
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{MainThreadMarker, NSString, NSUserDefaults};

    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(main_thread);
    // SAFETY: `sharedApplication` 需要主线程标记；`mainWindow` 是 AppKit 的
    // 主线程限定调用，这里同样在主线程上执行。
    let Some(window) = app.keyWindow().or_else(|| unsafe { app.mainWindow() }) else {
        return;
    };
    let key = NSString::from_str("AppleActionOnDoubleClick");
    // SAFETY: `standardUserDefaults` 是主线程限定的全局对象；`key` 在调用期间
    // 存活，返回的字符串由 `Retained` 持有。
    let action = unsafe { NSUserDefaults::standardUserDefaults().stringForKey(&key) }
        .map(|value| value.to_string())
        .unwrap_or_else(|| "Maximize".to_owned());

    // 不使用跨平台 Maximized：AppKit 的 zoom 会在用户尺寸和系统建议尺寸间切换，
    // miniaturize 则走 Dock 动画；None/Do Nothing 保持无动作。
    if action.eq_ignore_ascii_case("Minimize") {
        // SAFETY: 主线程限定的窗口操作；`window` 是上面取到的有效窗口。
        unsafe { window.performMiniaturize(None) };
    } else if !action.eq_ignore_ascii_case("None") && !action.eq_ignore_ascii_case("Do Nothing") {
        // SAFETY: 同上。
        unsafe { window.performZoom(None) };
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn perform_titlebar_double_click() {}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_reserves_no_space_for_traffic_lights() {
        let ctx = egui::Context::default();
        let metrics = NativeTitlebarMetrics {
            traffic_lights_size: egui::vec2(78.0, 32.0),
        };
        assert_eq!(metrics.reserved_size(&ctx, true), egui::Vec2::ZERO);
        assert!(metrics.reserved_size(&ctx, false).x > 0.0);
    }
}
