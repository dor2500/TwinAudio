//! System tray icon and "keep running in the background" behaviour.
//!
//! Windows never paints a hidden window, so eframe stops calling `update` once the
//! main window goes to the tray. Everything here therefore runs from a small message
//! window of its own, on the UI thread, and never relies on egui being awake.

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::{
    DefSubclassProc, SetWindowSubclass, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE,
    NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::TwinAudioApp;

const WINDOW_CLASS: PCWSTR = w!("TwinAudioTrayWindow");
const WM_TRAY_ICON: u32 = WM_APP + 1;
const WM_SHOW_MAIN: u32 = WM_APP + 2;
const NIN_BALLOON_CLICK: u32 = WM_USER + 5;
const ICON_ID: u32 = 1;
const TICK_TIMER: usize = 1;

const CMD_OPEN: usize = 1;
const CMD_TOGGLE: usize = 2;
const CMD_UPDATES: usize = 3;
const CMD_EXIT: usize = 4;

#[derive(Clone)]
struct Tray {
    app: Rc<RefCell<TwinAudioApp>>,
    ctx: egui::Context,
    main: HWND,
    window: HWND,
    icon: HICON,
    taskbar_created: u32,
    icon_added: bool,
    in_tray: bool,
    tooltip: String,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

/// A copy of the state, so that no borrow is held while Windows calls back into us.
fn tray() -> Option<Tray> {
    TRAY.with(|t| t.borrow().clone())
}

fn with_tray(f: impl FnOnce(&mut Tray)) {
    TRAY.with(|t| {
        if let Some(tray) = t.borrow_mut().as_mut() {
            f(tray);
        }
    });
}

/// Returns `false` when TwinAudio is already running, after bringing that copy forward.
pub fn claim_single_instance() -> bool {
    unsafe {
        // The handle is deliberately kept open for the life of the process.
        let mutex = CreateMutexW(None, false, w!("Local\\TwinAudio.SingleInstance"));
        if mutex.is_err() || GetLastError() != ERROR_ALREADY_EXISTS {
            return true;
        }
        // The other copy may still be starting up, or on its way out.
        for _ in 0..30 {
            if let Ok(hwnd) = FindWindowW(WINDOW_CLASS, None) {
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                let _ = AllowSetForegroundWindow(pid);
                let _ = PostMessageW(hwnd, WM_SHOW_MAIN, WPARAM(0), LPARAM(0));
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        true
    }
}

pub fn install(cc: &eframe::CreationContext<'_>, app: Rc<RefCell<TwinAudioApp>>) {
    let Ok(handle) = cc.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let main = HWND(handle.hwnd.get() as *mut _);

    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return;
        };
        let class = WNDCLASSW {
            lpfnWndProc: Some(tray_window_proc),
            hInstance: module.into(),
            lpszClassName: WINDOW_CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        // A hidden top-level window: message-only windows miss the broadcasts we need
        // (TaskbarCreated, WM_ENDSESSION).
        let Ok(window) = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            WINDOW_CLASS,
            w!("TwinAudio"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            module,
            None,
        ) else {
            return;
        };

        // Icon 1 is the application icon embedded by build.rs.
        let icon = LoadImageW(
            module,
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        )
        .map(|h| HICON(h.0))
        .or_else(|_| LoadIconW(None, IDI_APPLICATION))
        .unwrap_or_default();

        TRAY.with(|t| {
            *t.borrow_mut() = Some(Tray {
                app,
                ctx: cc.egui_ctx.clone(),
                main,
                window,
                icon,
                taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
                icon_added: false,
                in_tray: false,
                tooltip: String::new(),
            });
        });
        refresh_icon();
        SetTimer(window, TICK_TIMER, 1000, None);
        let _ = SetWindowSubclass(main, Some(main_window_proc), 1, 0);
    }
}

/// Whether the main window is currently hidden in the tray.
pub fn in_tray() -> bool {
    TRAY.with(|t| t.borrow().as_ref().is_some_and(|t| t.in_tray))
}

/// Lets eframe's event loop sleep while the window is hidden.
///
/// eframe polls at full speed from the moment it asks for a repaint until the repaint
/// arrives, and Windows never paints a hidden window: that costs a whole CPU core.
/// Delivering the paint message ourselves completes the pending repaint, and `update`
/// then schedules the next one far ahead.
fn settle_event_loop(tray: &Tray) {
    unsafe {
        let _ = PostMessageW(tray.main, WM_PAINT, WPARAM(0), LPARAM(0));
    }
}

pub fn remove() {
    if let Some(tray) = tray() {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(&tray));
        }
        with_tray(|t| t.icon_added = false);
    }
}

fn icon_data(tray: &Tray) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: tray.window,
        uID: ICON_ID,
        ..Default::default()
    }
}

/// Truncates to the fixed-size, null-terminated buffers the shell uses.
fn copy_wide(dst: &mut [u16], text: &str) {
    let max = dst.len() - 1;
    let mut len = 0;
    for ch in text.chars() {
        let mut buf = [0u16; 2];
        let units = ch.encode_utf16(&mut buf);
        if len + units.len() > max {
            break;
        }
        dst[len..len + units.len()].copy_from_slice(units);
        len += units.len();
    }
    dst[len] = 0;
}

/// Adds the icon if it is missing (Explorer may start after us) and keeps its tooltip current.
fn refresh_icon() {
    let Some(tray) = tray() else { return };
    let Ok(tooltip) = tray.app.try_borrow().map(|app| app.tray_tooltip()) else {
        return;
    };
    if tray.icon_added && tray.tooltip == tooltip {
        return;
    }
    let mut data = icon_data(&tray);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = WM_TRAY_ICON;
    data.hIcon = tray.icon;
    copy_wide(&mut data.szTip, &tooltip);
    let action = if tray.icon_added { NIM_MODIFY } else { NIM_ADD };
    let ok = unsafe { Shell_NotifyIconW(action, &data).as_bool() };
    with_tray(|t| {
        t.icon_added = ok;
        t.tooltip = tooltip;
    });
}

fn show_main_window() {
    let Some(tray) = tray() else { return };
    with_tray(|t| t.in_tray = false);
    unsafe {
        let _ = ShowWindow(tray.main, SW_SHOW);
        if IsIconic(tray.main).as_bool() {
            let _ = ShowWindow(tray.main, SW_RESTORE);
        }
        let _ = SetForegroundWindow(tray.main);
    }
    tray.ctx.request_repaint();
}

/// Hides the main window, unless there is no tray icon to bring it back with.
fn hide_main_window() -> bool {
    refresh_icon();
    let Some(tray) = tray().filter(|t| t.icon_added) else {
        return false;
    };
    with_tray(|t| t.in_tray = true);
    unsafe {
        let _ = ShowWindow(tray.main, SW_HIDE);
    }
    settle_event_loop(&tray);
    let hint = tray
        .app
        .try_borrow_mut()
        .ok()
        .and_then(|mut app| app.take_tray_hint());
    if let Some((title, text)) = hint {
        let mut data = icon_data(&tray);
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_INFO;
        copy_wide(&mut data.szInfoTitle, title);
        copy_wide(&mut data.szInfo, text);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }
    true
}

fn exit_app(tray: &Tray) {
    let Ok(mut app) = tray.app.try_borrow_mut() else {
        // The app is busy further up the stack; try again once it is done.
        unsafe {
            let _ = PostMessageW(tray.window, WM_COMMAND, WPARAM(CMD_EXIT), LPARAM(0));
        }
        return;
    };
    app.shutdown();
    remove();
    // eframe only closes from a repaint, which a hidden window never gets.
    std::process::exit(0);
}

fn show_menu(tray: &Tray) {
    let Ok((labels, rtl)) = tray
        .app
        .try_borrow()
        .map(|app| (app.tray_menu_labels(), app.is_hebrew()))
    else {
        return;
    };
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        for (id, label) in [CMD_OPEN, CMD_TOGGLE, CMD_UPDATES, CMD_EXIT]
            .into_iter()
            .zip(labels)
        {
            if id == CMD_EXIT {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            }
            let wide: Vec<u16> = label.encode_utf16().chain([0]).collect();
            let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(wide.as_ptr()));
        }
        let _ = SetMenuDefaultItem(menu, CMD_OPEN as u32, 0);

        let mut pos = POINT::default();
        let _ = GetCursorPos(&mut pos);
        // Without this the menu stays open when the user clicks elsewhere.
        let _ = SetForegroundWindow(tray.window);
        let mut flags = TPM_RIGHTBUTTON | TPM_BOTTOMALIGN;
        if rtl {
            flags |= TPM_LAYOUTRTL;
        }
        let _ = TrackPopupMenu(menu, flags, pos.x, pos.y, 0, tray.window, None);
        let _ = PostMessageW(tray.window, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
    }
}

fn on_command(tray: &Tray, id: usize) {
    match id {
        CMD_OPEN => show_main_window(),
        CMD_TOGGLE => {
            let ok = match tray.app.try_borrow_mut() {
                Ok(mut app) => app.toggle_mirroring(),
                Err(_) => return,
            };
            refresh_icon();
            if !tray.in_tray {
                tray.ctx.request_repaint();
            }
            if !ok {
                // The reason is shown in the window.
                show_main_window();
            }
        }
        CMD_UPDATES => {
            if let Ok(mut app) = tray.app.try_borrow_mut() {
                app.trigger_update_check(false);
            }
            show_main_window();
        }
        CMD_EXIT => exit_app(tray),
        _ => {}
    }
}

/// Does the work `update` would have done if the window were visible.
fn on_tick(tray: &Tray) {
    if tray.in_tray {
        let exit = match tray.app.try_borrow_mut() {
            Ok(mut app) => {
                app.background_tick(&tray.ctx);
                app.exit_requested()
            }
            Err(_) => false,
        };
        if exit {
            exit_app(tray);
            return;
        }
        settle_event_loop(tray);
    }
    refresh_icon();
}

unsafe extern "system" fn tray_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Some(tray) = tray() else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    match msg {
        WM_TRAY_ICON => match lparam.0 as u32 {
            WM_LBUTTONUP | NIN_BALLOON_CLICK => show_main_window(),
            WM_RBUTTONUP => show_menu(&tray),
            _ => {}
        },
        WM_COMMAND => on_command(&tray, wparam.0 & 0xFFFF),
        WM_SHOW_MAIN => show_main_window(),
        WM_TIMER if wparam.0 == TICK_TIMER => on_tick(&tray),
        // Sign-out, shutdown, or the installer replacing the running version.
        WM_ENDSESSION if wparam.0 != 0 => exit_app(&tray),
        _ if msg == tray.taskbar_created => {
            with_tray(|t| t.icon_added = false);
            refresh_icon();
        }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    LRESULT(0)
}

unsafe extern "system" fn main_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    let is_minimize = msg == WM_SYSCOMMAND && (wparam.0 & 0xFFF0) as u32 == SC_MINIMIZE;
    if is_minimize || msg == WM_CLOSE {
        let to_tray = tray().is_some_and(|t| {
            t.app.try_borrow().is_ok_and(|app| {
                if is_minimize {
                    app.minimize_to_tray()
                } else {
                    app.close_to_tray()
                }
            })
        });
        if to_tray && hide_main_window() {
            return LRESULT(0);
        }
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::copy_wide;

    #[test]
    fn copy_wide_truncates_and_terminates() {
        let mut buf = [0xFFFFu16; 4];
        copy_wide(&mut buf, "שלום");
        assert_eq!(String::from_utf16_lossy(&buf[..3]), "שלו");
        assert_eq!(buf[3], 0);

        // A surrogate pair is never cut in half.
        let mut buf = [0xFFFFu16; 4];
        copy_wide(&mut buf, "ab🎧");
        assert_eq!(&buf[..3], &[b'a' as u16, b'b' as u16, 0]);
    }
}
