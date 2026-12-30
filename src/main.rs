#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod devices;
mod engine;
mod mixer;
mod settings;
mod startup;
mod sync;
mod tone;
mod tray;

use std::borrow::Cow;

use gpui_kit::{
    App, AppContext as _, AssetSource, Bounds, SharedString, TitlebarOptions, Window, WindowBounds,
    WindowOptions,
    assets::{Assets, icon_assets},
    component::{ActiveTheme as _, Theme, TitleBar},
    px, rgb, size,
};
use windows::UI::ViewManagement::{UIColorType, UISettings};
use windows::Win32::System::Com::CoIncrementMTAUsage;

icon_assets!(
    DeviceIcons,
    [
        Bluetooth,
        Headphones,
        Monitor,
        Settings,
        SlidersHorizontal,
        Speaker
    ]
);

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
    let Some(signal) = tray::only_copy() else {
        return;
    };
    // Lets every background thread use the audio devices without its own setup.
    unsafe { CoIncrementMTAUsage() }.expect("Windows audio needs COM");
    let (engine, failures) = engine::start();
    // Lives until the app quits, and takes the icon with it.
    let (_icon, requests) = tray::add(signal).expect("add the notification area icon");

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
                show: !std::env::args().any(|arg| arg == startup::IN_TRAY),
                window_min_size: Some(size(px(360.), px(320.))),
                ..TitleBar::window_options()
            };
            let window = gpui_kit::open_window(options, cx, move |window, cx| {
                follow_windows(window, cx);
                window.observe_window_appearance(follow_windows).detach();
                let mixer = cx.new(|cx| {
                    let mixer = mixer::Mixer::new(settings::Settings::load(), engine, failures);
                    mixer.watch(window, cx);
                    mixer
                });
                let closing = mixer.clone();
                window.on_window_should_close(cx, move |window, cx| {
                    let stay = closing.read(cx).keeps_playing();
                    if stay {
                        tray::hide(window);
                    }
                    !stay
                });
                mixer
            });
            // Without a window the app would keep running unseen, so stop instead.
            cx.spawn(async move |cx| {
                let (window, _) = window.await.expect("open the window");
                while let Ok(request) = requests.recv().await {
                    match request {
                        tray::Request::Open => {
                            let _ = window.update(cx, |_, window, _| tray::open(window));
                        }
                        tray::Request::Quit => cx.update(|cx| cx.quit()),
                    }
                }
            })
            .detach();
        });
}
