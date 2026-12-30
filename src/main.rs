#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod devices;
mod engine;
mod mixer;
mod settings;
mod sync;

use std::borrow::Cow;

use gpui_kit::{
    App, AppContext as _, AssetSource, Bounds, SharedString, TitlebarOptions, Window, WindowBounds,
    WindowOptions,
    assets::{Assets, icon_assets},
    component::{ActiveTheme as _, Theme, TitleBar},
    px, rgb, size,
};
use windows::UI::ViewManagement::{UIColorType, UISettings};
use windows::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
    System::{Com::CoIncrementMTAUsage, Threading::CreateMutexW},
    UI::WindowsAndMessaging::{FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow},
};
use windows_core::w;

icon_assets!(DeviceIcons, [Bluetooth, Headphones, Monitor, Speaker]);

struct AppAssets;
impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        match DeviceIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => Assets.load(path),
        }
    }
    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        Assets.list(path)
    }
}

/// A second copy would play everything twice, so show the first one instead.
fn already_running() -> bool {
    unsafe {
        // Never closed: Windows drops it when the app exits.
        let _held = CreateMutexW(None, false, w!("Soundflux"));
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return false;
        }
        if let Ok(window) = FindWindowW(None, w!("Soundflux")) {
            let _ = ShowWindow(window, SW_RESTORE);
            let _ = SetForegroundWindow(window);
        }
        true
    }
}

/// Light or dark as set in Windows, with its accent color on switches and sliders.
fn follow_windows(window: &mut Window, cx: &mut App) {
    Theme::sync_system_appearance(Some(window), cx);
    // The same shades Windows uses for its own controls.
    let shade = if cx.theme().is_dark() {
        UIColorType::AccentLight2
    } else {
        UIColorType::AccentDark1
    };
    if let Ok(accent) = UISettings::new().and_then(|s| s.GetColorValue(shade)) {
        let accent = rgb(u32::from_be_bytes([0, accent.R, accent.G, accent.B])).into();
        Theme::update(cx, |theme| {
            theme.primary = accent;
            theme.slider_bar = accent;
            theme.ring = accent;
        });
    }
}

fn main() {
    if already_running() {
        return;
    }
    // Lets every background thread use the audio devices without its own setup.
    unsafe { CoIncrementMTAUsage() }.expect("Windows audio needs COM");
    let (engine, failures) = engine::start();

    gpui_kit::application()
        .with_assets(AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("Soundflux".into()),
                    ..TitleBar::title_bar_options()
                }),
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(440.), px(520.)),
                    cx,
                ))),
                window_min_size: Some(size(px(360.), px(320.))),
                ..TitleBar::window_options()
            };
            let window = gpui_kit::open_window(options, cx, move |window, cx| {
                follow_windows(window, cx);
                window.observe_window_appearance(follow_windows).detach();
                cx.new(|cx| {
                    let mixer = mixer::Mixer::new(settings::Settings::load(), engine, failures);
                    mixer.watch(window, cx);
                    mixer
                })
            });
            // Without a window the app would keep running unseen, so stop instead.
            cx.spawn(async move |_| window.await.expect("open the window"))
                .detach();
        });
}
