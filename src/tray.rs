//! The icon in the notification area, and showing and hiding the window behind it.

use std::{
    error::Error,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use async_channel::{Receiver, Sender, unbounded};
use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};
use windows::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND},
    System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject},
    UI::WindowsAndMessaging::{SW_HIDE, SW_SHOW, ShowWindow},
};
use windows_core::w;

pub enum Request {
    Open,
    Quit,
}

/// A second copy would play everything twice, so it asks the first one to open and gives up.
/// Returns the signal for later copies, or `None` when this is a second copy.
pub fn only_copy() -> Option<HANDLE> {
    unsafe {
        // Never closed: Windows drops it when the app exits.
        let signal = CreateEventW(None, false, false, w!("SoundfluxOpen")).ok()?;
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return Some(signal);
        }
        let _ = SetEvent(signal);
        None
    }
}

/// Adds the icon. It stays until the returned value is dropped.
pub fn add(signal: HANDLE) -> Result<(TrayIcon, Receiver<Request>), Box<dyn Error>> {
    let (tx, rx) = unbounded();
    let ask = |tx: &Sender<Request>, request| {
        let _ = tx.try_send(request); // only fails while the app is quitting
    };

    let open = MenuItem::new("Open Soundflux", true, None);
    let quit = MenuItem::new("Quit", true, None);
    let menu = Menu::new();
    menu.append_items(&[&open, &PredefinedMenuItem::separator(), &quit])?;

    let sender = tx.clone();
    let quit = quit.id().clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let quit = event.id == quit;
        ask(&sender, if quit { Request::Quit } else { Request::Open });
    })));
    let sender = tx.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            ask(&sender, Request::Open);
        }
    }));
    let signal = signal.0 as usize;
    thread::spawn(move || {
        while unsafe { WaitForSingleObject(HANDLE(signal as _), INFINITE) }.0 == 0 {
            ask(&tx, Request::Open);
        }
    });

    let mut builder = TrayIconBuilder::new()
        .with_tooltip("Soundflux")
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false);
    if let Ok(icon) = Icon::from_resource(1, None) {
        builder = builder.with_icon(icon);
    }
    Ok((builder.build()?, rx))
}

static HIDDEN: AtomicBool = AtomicBool::new(false);

fn show_window(window: &Window, how: windows::Win32::UI::WindowsAndMessaging::SHOW_WINDOW_CMD) {
    if let Ok(handle) = HasWindowHandle::window_handle(window)
        && let RawWindowHandle::Win32(handle) = handle.as_raw()
    {
        let _ = unsafe { ShowWindow(HWND(handle.hwnd.get() as _), how) };
    }
}

pub fn hide(window: &Window) {
    HIDDEN.store(true, Ordering::Relaxed);
    show_window(window, SW_HIDE);
}

pub fn open(window: &Window) {
    if HIDDEN.swap(false, Ordering::Relaxed) {
        show_window(window, SW_SHOW);
    }
    window.activate_window();
}
