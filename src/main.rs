#![windows_subsystem = "windows"]

mod audio_jack;
mod autostart;
mod bluetooth;
mod config;
mod diagnostics;
mod hid_provider;
mod models;
mod rename_dialog;
mod ui;

use std::collections::HashMap;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::HumanInterfaceDevice::HidD_GetHidGuid;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::GdiPlus::{
    GdiplusShutdown, GdiplusStartup, GdiplusStartupInput,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, DispatchMessageW, FindWindowExW, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetGUIThreadInfo, GetMessageW, GetWindowLongW, GetWindowRect,
    IsWindowVisible, KillTimer, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterDeviceNotificationW, RegisterWindowMessageW, SetForegroundWindow, SetTimer,
    TrackPopupMenu, TranslateMessage, UnregisterDeviceNotification, DBT_DEVICEARRIVAL,
    DBT_DEVICEREMOVECOMPLETE, DBT_DEVNODES_CHANGED, DBT_DEVTYP_DEVICEINTERFACE,
    DEVICE_NOTIFY_WINDOW_HANDLE, DEV_BROADCAST_DEVICEINTERFACE_W, GUITHREADINFO, GUI_INMENUMODE,
    GUI_POPUPMENUMODE, GWL_STYLE, HICON, HMENU, HTTRANSPARENT, MB_ICONERROR, MB_ICONINFORMATION,
    MB_OK, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG,
    TPM_BOTTOMALIGN, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_DEVICECHANGE, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETTINGCHANGE,
    WM_TIMER, WM_USER, WNDCLASSEXW, WS_CAPTION, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_OVERLAPPEDWINDOW, WS_POPUP, WS_THICKFRAME,
};

use crate::audio_jack::scan_analog_35mm_headphones;
use crate::autostart::{is_autostart_enabled, set_autostart_enabled};
use crate::bluetooth::scan_bluetooth_devices;
use crate::config::{config_file_path, load_or_init_config, save_config, AppConfig};
use crate::diagnostics::export_and_open_hid_report;
use crate::hid_provider::{enumerate_hid_interfaces, scan_usb_hid_peripherals};
use crate::models::{OnlineState, PeripheralDevice};
use crate::rename_dialog::{show_rename_dialog, RenameOutcome};
use crate::ui::{
    compute_card_placement, detect_windows_theme, get_tray_icon_rect, hide_flyout_card,
    render_and_show_flyout_card, render_tray_icon, system_dpi_scale, ThemeInfo,
};

const TRAY_UID: u32 = 1;
const WM_TRAYICON: u32 = WM_USER + 10;
const WM_APP_SNAPSHOT_READY: u32 = WM_USER + 11;

const TIMER_POLL: usize = 1;
const TIMER_DEVICECHANGE_DEBOUNCE: usize = 2;
const TIMER_FLYOUT_ANIM: usize = 3;
const TIMER_HOVER_WATCH: usize = 4;
const TIMER_HOVER_DELAY: usize = 5;
const TIMER_SUPPRESS_CLEAR: usize = 6;

const IDM_REFRESH: usize = 1001;
const IDM_AUTOSTART: usize = 1002;
const IDM_EXPORT_REPORT: usize = 1003;
const IDM_RELOAD_CONFIG: usize = 1004;
const IDM_EXIT: usize = 1005;
const IDM_RENAME_BASE: usize = 2000;
const IDM_RENAME_MAX: usize = 2032;

enum WorkerCmd {
    PollNow,
    UpdateConfig(AppConfig),
    Shutdown,
}

#[derive(Default)]
struct SharedState {
    devices: Vec<PeripheralDevice>,
    last_poll_completed: Option<Instant>,
}

struct CachedDeviceHistory {
    battery: u8,
    resolved_name: String,
}

struct AppUiState {
    main_hwnd: HWND,
    popup_hwnd: HWND,
    tray_icon: Option<HICON>,
    tray_added: bool,
    taskbar_created_msg: u32,
    theme: ThemeInfo,
    config: AppConfig,
    shared: Arc<Mutex<SharedState>>,
    worker_tx: Sender<WorkerCmd>,
    last_hover_poll_req: Option<Instant>,
    menu_open: bool,
    menu_closed_at: Option<Instant>,
    suppress_until_cursor_leaves: bool,
    hover_timer_armed: bool,
    hover_seed_cursor: POINT,
    pinned_by_click: bool,
    flyout_visible: bool,
    flyout_rect: RECT,
    anim_step: u8,
    outside_ticks: u8,
    rename_menu_targets: Vec<PeripheralDevice>,
}

static mut APP_STATE_PTR: *mut AppUiState = std::ptr::null_mut();

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn collect_snapshot(
    config: &AppConfig,
    history: &mut HashMap<String, CachedDeviceHistory>,
) -> Vec<PeripheralDevice> {
    let hid_records = enumerate_hid_interfaces();
    let mut usb_devices = scan_usb_hid_peripherals(&hid_records, config);
    let (mut bt_devices, _bt_diag) = scan_bluetooth_devices();
    let mut jack_devices = scan_analog_35mm_headphones();

    usb_devices.append(&mut bt_devices);
    usb_devices.append(&mut jack_devices);

    // Apply sleeping cache retention: preserve last valid battery percentage & model name when asleep
    for dev in &mut usb_devices {
        if let Some(pct) = dev.battery {
            history.insert(
                dev.key.clone(),
                CachedDeviceHistory {
                    battery: pct,
                    resolved_name: dev.default_name.clone(),
                },
            );
        } else if dev.online_state == OnlineState::Sleeping {
            if let Some(cached) = history.get(&dev.key) {
                dev.battery = Some(cached.battery);
                if !cached.resolved_name.is_empty() {
                    dev.default_name = cached.resolved_name.clone();
                    dev.name = cached.resolved_name.clone();
                }
            }
        }
        // Apply user custom rename and connection mode overrides if configured
        if let Some(custom) = config.resolve_custom_name(dev) {
            dev.name = custom;
        }
        if let Some(cmode) = config.resolve_custom_mode(dev) {
            dev.connection = cmode;
        }
    }

    usb_devices
}

fn spawn_poll_worker(
    initial_config: AppConfig,
    shared: Arc<Mutex<SharedState>>,
    notify_hwnd_raw: isize,
) -> Sender<WorkerCmd> {
    let (tx, rx) = mpsc::channel::<WorkerCmd>();
    let _ = std::thread::Builder::new()
        .name("battery-poller".to_string())
        .stack_size(512 * 1024)
        .spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let mut cfg = initial_config;
            let mut history: HashMap<String, CachedDeviceHistory> = HashMap::new();

            loop {
                let devices = collect_snapshot(&cfg, &mut history);
                if let Ok(mut guard) = shared.lock() {
                    guard.devices = devices;
                    guard.last_poll_completed = Some(Instant::now());
                }
                let hwnd = HWND(notify_hwnd_raw as *mut _);
                if !hwnd.0.is_null() {
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_APP_SNAPSHOT_READY, WPARAM(0), LPARAM(0));
                    }
                }

                match rx.recv() {
                    Ok(WorkerCmd::PollNow) => {
                        // Drain coalesced duplicate PollNow requests in queue
                        while let Ok(extra) = rx.try_recv() {
                            match extra {
                                WorkerCmd::PollNow => {}
                                WorkerCmd::UpdateConfig(new_cfg) => cfg = new_cfg,
                                WorkerCmd::Shutdown => {
                                    unsafe { CoUninitialize() };
                                    return;
                                }
                            }
                        }
                    }
                    Ok(WorkerCmd::UpdateConfig(new_cfg)) => {
                        cfg = new_cfg;
                    }
                    Ok(WorkerCmd::Shutdown) | Err(_) => break,
                }
            }

            unsafe {
                CoUninitialize();
            }
        });
    tx
}

impl AppUiState {
    fn build_fallback_tooltip(&self, devices: &[PeripheralDevice]) -> String {
        if devices.is_empty() {
            return "BatteryTray - 暂无外设".to_string();
        }
        let mut parts = Vec::new();
        for d in devices.iter().take(3) {
            let st = match (d.online_state, d.battery) {
                (OnlineState::Online, Some(p)) => format!("{p}%"),
                (OnlineState::Sleeping, Some(p)) => format!("休眠({p}%)"),
                (OnlineState::Sleeping, None) => "休眠".to_string(),
                _ => d.connection.label().to_string(),
            };
            parts.push(format!("{}: {}", d.name, st));
        }
        parts.join("\n")
    }

    fn update_tray_icon(&mut self) {
        let devices = self
            .shared
            .lock()
            .map(|g| g.devices.clone())
            .unwrap_or_default();

        let Some(new_icon) =
            render_tray_icon(&devices, self.config.low_battery_threshold, self.theme)
        else {
            return;
        };

        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.main_hwnd,
            uID: TRAY_UID,
            // Note: we deliberately omit NIF_TIP or keep szTip empty so Windows native 128-char tooltip
            // never pops up on top of our custom borderless Win11 layered flyout card!
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAYICON,
            hIcon: new_icon,
            ..Default::default()
        };
        // Keep szTip empty string so native tooltip stays suppressed while custom hover card handles hover
        let _ = self.build_fallback_tooltip(&devices);
        nid.szTip[0] = 0;

        unsafe {
            let op = if self.tray_added { NIM_MODIFY } else { NIM_ADD };
            if Shell_NotifyIconW(op, &nid).as_bool() {
                self.tray_added = true;
            }
            if let Some(old) = self.tray_icon.replace(new_icon) {
                let _ = DestroyIcon(old);
            }
        }
    }

    fn remove_tray_icon(&mut self) {
        unsafe {
            if self.tray_added {
                let nid = NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: self.main_hwnd,
                    uID: TRAY_UID,
                    ..Default::default()
                };
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                self.tray_added = false;
            }
            if let Some(old) = self.tray_icon.take() {
                let _ = DestroyIcon(old);
            }
        }
    }

    fn request_on_demand_hover_poll(&mut self) {
        let cooldown = Duration::from_secs(self.config.hover_refresh_cooldown_secs.max(5));
        let should_poll = match self.last_hover_poll_req {
            None => true,
            Some(t) => t.elapsed() >= cooldown,
        };
        if should_poll {
            if let Ok(guard) = self.shared.lock() {
                if let Some(last_done) = guard.last_poll_completed {
                    if last_done.elapsed() < cooldown {
                        self.last_hover_poll_req = Some(Instant::now());
                        return;
                    }
                }
            }
            self.last_hover_poll_req = Some(Instant::now());
            let _ = self.worker_tx.send(WorkerCmd::PollNow);
        }
    }

    fn cancel_hover_delay(&mut self) {
        if self.hover_timer_armed {
            self.hover_timer_armed = false;
            unsafe {
                let _ = KillTimer(self.main_hwnd, TIMER_HOVER_DELAY);
            }
        }
    }

    fn is_in_post_menu_cooldown(&self) -> bool {
        self.menu_closed_at
            .map(|t| t.elapsed() < Duration::from_millis(350))
            .unwrap_or(false)
    }

    fn is_any_mouse_button_down() -> bool {
        unsafe {
            (GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16 & 0x8000) != 0
                || (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0
        }
    }

    /// Detect if any context menu (standard Win32 `#32768`, Win11 XAML `PopupHost`, or another tray app's custom popup menu) is currently open.
    fn is_external_context_menu_open(&self) -> bool {
        unsafe {
            // 1. Check active foreground GUI thread menu state
            let mut gti = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if GetGUIThreadInfo(0, &mut gti).is_ok()
                && (gti.flags.0 & (GUI_INMENUMODE.0 | GUI_POPUPMENUMODE.0)) != 0
            {
                return true;
            }

            // 2. Check visible standard Win32 popup menus (#32768) and Win11 XAML context menus (PopupHost)
            for cls in ["#32768", "PopupHost"] {
                let cls_w = to_wide_null(cls);
                let mut child = HWND::default();
                while let Ok(h) = FindWindowExW(None, child, PCWSTR(cls_w.as_ptr()), PCWSTR::null())
                {
                    if h.0.is_null() {
                        break;
                    }
                    if IsWindowVisible(h).as_bool() {
                        return true;
                    }
                    child = h;
                }
            }

            // 3. Check custom borderless popup menus from third-party tray apps (e.g. WeChat, QQ, Clash, Qt/Electron custom menus)
            let fg = GetForegroundWindow();
            if !fg.0.is_null() && fg != self.main_hwnd && fg != self.popup_hwnd && IsWindowVisible(fg).as_bool() {
                let mut cls_buf = [0u16; 128];
                let len = GetClassNameW(fg, &mut cls_buf) as usize;
                let cls_name = String::from_utf16_lossy(&cls_buf[..len]);

                // Exclude Windows taskbar, desktop, and the '^' tray overflow container itself so hovering inside '^' works normally
                let is_shell_container = matches!(
                    cls_name.as_str(),
                    "Shell_TrayWnd"
                        | "Shell_SecondaryTrayWnd"
                        | "TopLevelWindowForOverflowXamlIsland"
                        | "NotifyIconOverflowWindow"
                        | "Progman"
                        | "WorkerW"
                );

                if !is_shell_container {
                    let style = GetWindowLongW(fg, GWL_STYLE) as u32;
                    let is_borderless_popup = (style & WS_POPUP.0) != 0
                        && (style & WS_CAPTION.0) == 0
                        && (style & WS_THICKFRAME.0) == 0;

                    if is_borderless_popup {
                        let mut rc = RECT::default();
                        let mut pt = POINT::default();
                        if GetWindowRect(fg, &mut rc).is_ok() && GetCursorPos(&mut pt).is_ok() {
                            let scale = system_dpi_scale();
                            let w = rc.right - rc.left;
                            let h = rc.bottom - rc.top;
                            let max_w = (460.0 * scale).round() as i32;
                            let max_h = (680.0 * scale).round() as i32;
                            let near_dist = (480.0 * scale).round() as i32;
                            let near_cursor = pt.x >= rc.left - near_dist
                                && pt.x <= rc.right + near_dist
                                && pt.y >= rc.top - near_dist
                                && pt.y <= rc.bottom + near_dist;

                            if w > 30 && w <= max_w && h > 30 && h <= max_h && near_cursor {
                                return true;
                            }
                        }
                    }
                }
            }

            false
        }
    }

    fn arm_suppress_until_leave(&mut self) {
        self.suppress_until_cursor_leaves = true;
        unsafe {
            let _ = GetCursorPos(&mut self.hover_seed_cursor);
            let _ = SetTimer(self.main_hwnd, TIMER_SUPPRESS_CLEAR, 120, None);
        }
    }

    fn check_suppress_clear(&mut self) {
        if !self.suppress_until_cursor_leaves {
            unsafe {
                let _ = KillTimer(self.main_hwnd, TIMER_SUPPRESS_CLEAR);
            }
            return;
        }
        if self.menu_open
            || self.is_in_post_menu_cooldown()
            || Self::is_any_mouse_button_down()
            || self.is_external_context_menu_open()
        {
            return;
        }
        let mut pt = POINT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_err() {
                return;
            }
        }
        let pad = (8.0 * system_dpi_scale()).round() as i32;
        if !self.is_cursor_over_tray_icon(pt, pad) {
            self.suppress_until_cursor_leaves = false;
            unsafe {
                let _ = KillTimer(self.main_hwnd, TIMER_SUPPRESS_CLEAR);
            }
        }
    }

    fn is_cursor_over_tray_icon(&self, pt: POINT, pad_px: i32) -> bool {
        if let Some(ir) = get_tray_icon_rect(self.main_hwnd, TRAY_UID) {
            pt.x >= ir.left - pad_px
                && pt.x <= ir.right + pad_px
                && pt.y >= ir.top - pad_px
                && pt.y <= ir.bottom + pad_px
        } else {
            let tol = (14.0 * system_dpi_scale()).round() as i32;
            (pt.x - self.hover_seed_cursor.x).abs() <= tol
                && (pt.y - self.hover_seed_cursor.y).abs() <= tol
        }
    }

    fn handle_tray_mouse_hover(&mut self) {
        if self.menu_open
            || self.flyout_visible
            || self.suppress_until_cursor_leaves
            || self.is_in_post_menu_cooldown()
            || Self::is_any_mouse_button_down()
        {
            return;
        }
        if self.is_external_context_menu_open() {
            // Another tray icon or taskbar right-click menu is open: suppress until it closes & cursor leaves
            self.arm_suppress_until_leave();
            return;
        }

        unsafe {
            let _ = GetCursorPos(&mut self.hover_seed_cursor);
        }

        if self.config.hover_delay_ms == 0 {
            // 0 ms instant silky pop-up!
            self.pinned_by_click = false;
            self.request_on_demand_hover_poll();
            self.show_or_refresh_flyout(true);
        } else if !self.hover_timer_armed {
            unsafe {
                let delay = self.config.hover_delay_ms.clamp(50, 2000);
                let _ = SetTimer(self.main_hwnd, TIMER_HOVER_DELAY, delay, None);
                self.hover_timer_armed = true;
            }
        }
    }

    fn on_hover_delay_fired(&mut self) {
        self.cancel_hover_delay();
        if self.menu_open
            || self.flyout_visible
            || self.suppress_until_cursor_leaves
            || self.is_in_post_menu_cooldown()
            || Self::is_any_mouse_button_down()
            || self.is_external_context_menu_open()
        {
            return;
        }
        let mut pt = POINT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_err() {
                return;
            }
        }
        let pad = (5.0 * system_dpi_scale()).round() as i32;
        if !self.is_cursor_over_tray_icon(pt, pad) {
            return;
        }
        self.pinned_by_click = false;
        self.request_on_demand_hover_poll();
        self.show_or_refresh_flyout(true);
    }

    fn show_or_refresh_flyout(&mut self, start_animation: bool) {
        if self.menu_open {
            return;
        }
        let devices = self
            .shared
            .lock()
            .map(|g| g.devices.clone())
            .unwrap_or_default();

        let mut cursor = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cursor);
        }
        let anchor = get_tray_icon_rect(self.main_hwnd, TRAY_UID);
        let scale = system_dpi_scale();
        let (x, y, w, h) = compute_card_placement(devices.len(), anchor, cursor, scale);

        self.flyout_rect = RECT {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        };
        self.outside_ticks = 0;

        if start_animation && !self.flyout_visible {
            self.flyout_visible = true;
            self.anim_step = 1;
            let y_offset = (4.0 * scale).round() as i32;
            render_and_show_flyout_card(
                self.popup_hwnd,
                &devices,
                self.config.low_battery_threshold,
                self.theme,
                x,
                y + y_offset,
                w,
                h,
                115,
                true,
            );
            unsafe {
                let _ = SetTimer(self.main_hwnd, TIMER_FLYOUT_ANIM, 16, None);
                let _ = SetTimer(self.main_hwnd, TIMER_HOVER_WATCH, 90, None);
            }
        } else {
            self.flyout_visible = true;
            self.anim_step = 4;
            render_and_show_flyout_card(
                self.popup_hwnd,
                &devices,
                self.config.low_battery_threshold,
                self.theme,
                x,
                y,
                w,
                h,
                255,
                true,
            );
            unsafe {
                let _ = SetTimer(self.main_hwnd, TIMER_HOVER_WATCH, 90, None);
            }
        }
    }

    fn step_flyout_animation(&mut self) {
        if !self.flyout_visible {
            unsafe {
                let _ = KillTimer(self.main_hwnd, TIMER_FLYOUT_ANIM);
            }
            return;
        }
        self.anim_step = self.anim_step.saturating_add(1);
        let devices = self
            .shared
            .lock()
            .map(|g| g.devices.clone())
            .unwrap_or_default();
        let scale = system_dpi_scale();
        let x = self.flyout_rect.left;
        let y = self.flyout_rect.top;
        let w = self.flyout_rect.right - self.flyout_rect.left;
        let h = self.flyout_rect.bottom - self.flyout_rect.top;

        let (alpha, dy) = match self.anim_step {
            2 => (170u8, (3.0 * scale).round() as i32),
            3 => (220u8, (1.0 * scale).round() as i32),
            _ => (255u8, 0),
        };

        render_and_show_flyout_card(
            self.popup_hwnd,
            &devices,
            self.config.low_battery_threshold,
            self.theme,
            x,
            y + dy,
            w,
            h,
            alpha,
            false,
        );

        if self.anim_step >= 4 {
            unsafe {
                let _ = KillTimer(self.main_hwnd, TIMER_FLYOUT_ANIM);
            }
        }
    }

    fn check_hover_leave(&mut self) {
        if !self.flyout_visible {
            unsafe {
                let _ = KillTimer(self.main_hwnd, TIMER_HOVER_WATCH);
            }
            return;
        }

        // If user starts right-clicking anywhere or any context menu opens, dismiss immediately and suppress until leave
        unsafe {
            if (GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16 & 0x8000) != 0
                || self.is_external_context_menu_open()
            {
                self.close_flyout();
                self.arm_suppress_until_leave();
                return;
            }
        }

        let mut pt = POINT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_err() {
                return;
            }
        }

        let scale = system_dpi_scale();
        let icon_pad = (5.0 * scale).round() as i32;
        let in_icon = self.is_cursor_over_tray_icon(pt, icon_pad);

        let keep_open = if self.pinned_by_click {
            let card_pad = (12.0 * scale).round() as i32;
            let in_card = pt.x >= self.flyout_rect.left - card_pad
                && pt.x <= self.flyout_rect.right + card_pad
                && pt.y >= self.flyout_rect.top - card_pad
                && pt.y <= self.flyout_rect.bottom + card_pad;
            in_icon || in_card
        } else {
            // Pure hover mode: hide promptly as soon as cursor leaves the tray icon
            in_icon
        };

        if keep_open {
            self.outside_ticks = 0;
        } else {
            self.outside_ticks = self.outside_ticks.saturating_add(1);
            if self.outside_ticks >= 2 {
                self.close_flyout();
            }
        }
    }

    fn close_flyout(&mut self) {
        self.cancel_hover_delay();
        self.pinned_by_click = false;
        if self.flyout_visible {
            self.flyout_visible = false;
            hide_flyout_card(self.popup_hwnd);
        }
        unsafe {
            let _ = KillTimer(self.main_hwnd, TIMER_FLYOUT_ANIM);
            let _ = KillTimer(self.main_hwnd, TIMER_HOVER_WATCH);
        }
    }

    fn show_context_menu(&mut self) {
        self.close_flyout();
        self.arm_suppress_until_leave();
        self.menu_open = true;

        unsafe {
            let Ok(hmenu): Result<HMENU, _> = CreatePopupMenu() else {
                self.menu_open = false;
                return;
            };

            let s_refresh = to_wide_null("立即刷新电量");
            let s_rename = to_wide_null("重命名外设");
            let s_autostart = to_wide_null("开机自启动");
            let s_export = to_wide_null("导出外设 HID 诊断报告");
            let s_reload = to_wide_null("重载协议配置 (protocols.json)");
            let s_exit = to_wide_null("退出程序");

            let _ = AppendMenuW(hmenu, MF_STRING, IDM_REFRESH, PCWSTR(s_refresh.as_ptr()));

            // Build cascading "重命名外设 ▸" submenu
            if let Ok(hsub) = CreatePopupMenu() {
                self.rename_menu_targets = self
                    .shared
                    .lock()
                    .map(|g| g.devices.clone())
                    .unwrap_or_default();

                if self.rename_menu_targets.is_empty() {
                    let s_empty = to_wide_null("(当前暂无已识别外设)");
                    let _ = AppendMenuW(
                        hsub,
                        MF_STRING | MF_GRAYED,
                        0,
                        PCWSTR(s_empty.as_ptr()),
                    );
                } else {
                    for (idx, dev) in self.rename_menu_targets.iter().take(32).enumerate() {
                        let has_custom = self.config.resolve_custom_name(dev).is_some();
                        let label = if has_custom {
                            format!(
                                "{}  [{} · {}] (已改名)",
                                dev.name,
                                dev.kind.label(),
                                dev.connection.label()
                            )
                        } else {
                            format!(
                                "{}  [{} · {}]",
                                dev.name,
                                dev.kind.label(),
                                dev.connection.label()
                            )
                        };
                        let w_label = to_wide_null(&label);
                        let _ = AppendMenuW(
                            hsub,
                            MF_STRING,
                            IDM_RENAME_BASE + idx,
                            PCWSTR(w_label.as_ptr()),
                        );
                    }
                }
                let _ = AppendMenuW(
                    hmenu,
                    MF_POPUP,
                    hsub.0 as usize,
                    PCWSTR(s_rename.as_ptr()),
                );
            }

            let auto_flags = if is_autostart_enabled() {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            let _ = AppendMenuW(hmenu, auto_flags, IDM_AUTOSTART, PCWSTR(s_autostart.as_ptr()));
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(hmenu, MF_STRING, IDM_EXPORT_REPORT, PCWSTR(s_export.as_ptr()));
            let _ = AppendMenuW(hmenu, MF_STRING, IDM_RELOAD_CONFIG, PCWSTR(s_reload.as_ptr()));
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(hmenu, MF_STRING, IDM_EXIT, PCWSTR(s_exit.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.main_hwnd);

            let cmd = TrackPopupMenu(
                hmenu,
                TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.main_hwnd,
                None,
            );
            let _ = DestroyMenu(hmenu);
            self.menu_open = false;
            self.menu_closed_at = Some(Instant::now());
            self.arm_suppress_until_leave();

            if cmd.as_bool() {
                let _ = PostMessageW(
                    self.main_hwnd,
                    WM_COMMAND,
                    WPARAM(cmd.0 as usize),
                    LPARAM(0),
                );
            }
        }
    }

    fn handle_menu_command(&mut self, cmd_id: usize) {
        match cmd_id {
            IDM_REFRESH => {
                let _ = self.worker_tx.send(WorkerCmd::PollNow);
            }
            IDM_AUTOSTART => {
                let next = !is_autostart_enabled();
                if let Err(err) = set_autostart_enabled(next) {
                    show_message_box(self.main_hwnd, "开机自启动设置失败", &err, true);
                }
            }
            IDM_EXPORT_REPORT => {
                if let Err(err) = export_and_open_hid_report(&self.config) {
                    show_message_box(self.main_hwnd, "导出 HID 诊断报告失败", &err, true);
                }
            }
            IDM_RELOAD_CONFIG => {
                let path = config_file_path();
                match load_or_init_config(&path) {
                    Ok(new_cfg) => {
                        let poll_ms = (new_cfg.poll_interval_secs.clamp(10, 3600) * 1000) as u32;
                        self.config = new_cfg.clone();
                        unsafe {
                            let _ = SetTimer(self.main_hwnd, TIMER_POLL, poll_ms, None);
                        }
                        let _ = self.worker_tx.send(WorkerCmd::UpdateConfig(new_cfg));
                    }
                    Err(err) => {
                        show_message_box(self.main_hwnd, "重载 protocols.json 失败", &err, true);
                    }
                }
            }
            IDM_EXIT => unsafe {
                let _ = DestroyWindow(self.main_hwnd);
            },
            id if (IDM_RENAME_BASE..IDM_RENAME_MAX).contains(&id) => {
                let idx = id - IDM_RENAME_BASE;
                let Some(target_dev) = self.rename_menu_targets.get(idx).cloned() else {
                    return;
                };
                self.close_flyout();
                self.menu_open = true;
                let cur_custom_mode = self.config.resolve_custom_mode(&target_dev);
                let outcome = show_rename_dialog(self.main_hwnd, &target_dev, cur_custom_mode);
                self.menu_open = false;
                self.menu_closed_at = Some(Instant::now());
                self.arm_suppress_until_leave();

                let changed = match outcome {
                    RenameOutcome::Cancelled => false,
                    RenameOutcome::Saved {
                        custom_name,
                        custom_mode,
                    } => {
                        match custom_name {
                            Some(n) => self.config.set_custom_name(&target_dev, &n),
                            None => self.config.remove_custom_name(&target_dev),
                        }
                        self.config.set_custom_mode(&target_dev, custom_mode);
                        true
                    }
                    RenameOutcome::ResetToDefault => {
                        self.config.remove_custom_name(&target_dev);
                        self.config.set_custom_mode(&target_dev, None);
                        true
                    }
                };

                if changed {
                    let path = config_file_path();
                    if let Err(err) = save_config(&path, &self.config) {
                        show_message_box(self.main_hwnd, "保存自定义设置失败", &err, true);
                    }
                    // Update in-memory display names & modes immediately without waiting for next poll
                    if let Ok(mut guard) = self.shared.lock() {
                        for d in &mut guard.devices {
                            d.name = self
                                .config
                                .resolve_custom_name(d)
                                .unwrap_or_else(|| d.default_name.clone());
                            if let Some(cm) = self.config.resolve_custom_mode(d) {
                                d.connection = cm;
                            }
                        }
                    }
                    let _ = self
                        .worker_tx
                        .send(WorkerCmd::UpdateConfig(self.config.clone()));
                }
            }
            _ => {}
        }
    }
}

fn show_message_box(hwnd: HWND, title: &str, body: &str, is_error: bool) {
    unsafe {
        let t = to_wide_null(title);
        let b = to_wide_null(body);
        let flags = if is_error {
            MB_OK | MB_ICONERROR
        } else {
            MB_OK | MB_ICONINFORMATION
        };
        let _ = MessageBoxW(hwnd, PCWSTR(b.as_ptr()), PCWSTR(t.as_ptr()), flags);
    }
}

unsafe extern "system" fn popup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCHITTEST {
        // 100% click-through: never intercept mouse clicks or block right-clicking tray icons
        return LRESULT(HTTRANSPARENT as isize);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = APP_STATE_PTR;
    if state_ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *state_ptr;

    if state.taskbar_created_msg != 0 && msg == state.taskbar_created_msg {
        state.tray_added = false;
        state.update_tray_icon();
        return LRESULT(0);
    }

    match msg {
        WM_TRAYICON => {
            let event = (lparam.0 as u32) & 0xFFFF;
            match event {
                WM_MOUSEMOVE => {
                    if !state.menu_open {
                        if !state.flyout_visible {
                            state.handle_tray_mouse_hover();
                        } else if AppUiState::is_any_mouse_button_down()
                            || state.is_external_context_menu_open()
                        {
                            state.close_flyout();
                            state.arm_suppress_until_leave();
                        } else {
                            state.outside_ticks = 0;
                        }
                    }
                }
                WM_LBUTTONDOWN => {
                    state.cancel_hover_delay();
                }
                WM_LBUTTONUP => {
                    state.cancel_hover_delay();
                    state.suppress_until_cursor_leaves = false;
                    if state.flyout_visible {
                        state.close_flyout();
                    } else {
                        state.pinned_by_click = true;
                        state.request_on_demand_hover_poll();
                        state.show_or_refresh_flyout(true);
                    }
                }
                WM_RBUTTONDOWN => {
                    state.close_flyout();
                    state.arm_suppress_until_leave();
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    state.show_context_menu();
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_SNAPSHOT_READY => {
            state.update_tray_icon();
            if state.flyout_visible {
                state.show_or_refresh_flyout(false);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_POLL => {
                    let _ = state.worker_tx.send(WorkerCmd::PollNow);
                }
                TIMER_DEVICECHANGE_DEBOUNCE => {
                    let _ = KillTimer(hwnd, TIMER_DEVICECHANGE_DEBOUNCE);
                    let _ = state.worker_tx.send(WorkerCmd::PollNow);
                }
                TIMER_FLYOUT_ANIM => {
                    state.step_flyout_animation();
                }
                TIMER_HOVER_WATCH => {
                    state.check_hover_leave();
                }
                TIMER_HOVER_DELAY => {
                    state.on_hover_delay_fired();
                }
                TIMER_SUPPRESS_CLEAR => {
                    state.check_suppress_clear();
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DEVICECHANGE => {
            let ev = wparam.0 as u32;
            if ev == DBT_DEVICEARRIVAL
                || ev == DBT_DEVICEREMOVECOMPLETE
                || ev == DBT_DEVNODES_CHANGED
            {
                // Debounce composite USB/2.4G arrival bursts (700ms) so all MI_xx collections finish mounting
                let _ = SetTimer(hwnd, TIMER_DEVICECHANGE_DEBOUNCE, 700, None);
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            let new_theme = detect_windows_theme();
            if new_theme.app_dark != state.theme.app_dark
                || new_theme.taskbar_dark != state.theme.taskbar_dark
            {
                state.theme = new_theme;
                state.update_tray_icon();
                if state.flyout_visible {
                    state.show_or_refresh_flyout(false);
                }
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd_id = wparam.0 & 0xFFFF;
            state.handle_menu_command(cmd_id);
            LRESULT(0)
        }
        WM_DESTROY => {
            state.close_flyout();
            state.remove_tray_icon();
            let _ = state.worker_tx.send(WorkerCmd::Shutdown);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn run_cli_modes_if_requested() -> bool {
    let args: Vec<String> = std::env::args().collect();
    if args.len() <= 1 {
        return false;
    }

    let cfg_path = config_file_path();
    let cfg = load_or_init_config(&cfg_path).unwrap_or_default();

    for (idx, arg) in args.iter().enumerate() {
        if arg == "--export-report" {
            let _ = export_and_open_hid_report(&cfg);
            return true;
        }
        if arg == "--self-test" {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let out_path = args
                .get(idx + 1)
                .cloned()
                .unwrap_or_else(|| "self_test_status.txt".to_string());
            let mut hist = HashMap::new();
            let devs = collect_snapshot(&cfg, &mut hist);
            let mut text = String::new();
            for d in &devs {
                text.push_str(&format!(
                    "Name='{}' | VID=0x{:04X} PID=0x{:04X} | Kind={} | Mode={} | Online={:?} | Battery={:?} | Charge={:?} | Source={}\r\n",
                    d.name,
                    d.vid,
                    d.pid,
                    d.kind.label(),
                    d.connection.label(),
                    d.online_state,
                    d.battery,
                    d.charge_state,
                    d.source
                ));
            }
            let _ = std::fs::write(out_path, text);
            unsafe {
                CoUninitialize();
            }
            return true;
        }
    }
    false
}

fn main() {
    if run_cli_modes_if_requested() {
        return;
    }

    unsafe {
        // Enable crisp Per-Monitor V2 High-DPI rendering
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        // Enforce single running instance
        let mutex_name = to_wide_null("Local\\BatteryTray_SingleInstance_Mutex_v1");
        let Ok(hmutex) = CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr())) else {
            return;
        };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(hmutex);
            return;
        }

        // Initialize GDI+
        let mut gdiplus_token: usize = 0;
        let startup_input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        if GdiplusStartup(&mut gdiplus_token, &startup_input, std::ptr::null_mut()).0 != 0 {
            let _ = CloseHandle(hmutex);
            return;
        }

        let Ok(hinstance) = GetModuleHandleW(None) else {
            GdiplusShutdown(gdiplus_token);
            let _ = CloseHandle(hmutex);
            return;
        } ;

        let main_class_name = to_wide_null("BatteryTrayHiddenHostWnd");
        let popup_class_name = to_wide_null("BatteryTrayLayeredFlyoutWnd");

        let main_wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(main_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: PCWSTR(main_class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&main_wc);

        let popup_wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(popup_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: PCWSTR(popup_class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&popup_wc);

        let app_title = to_wide_null("BatteryTray");
        let Ok(main_hwnd) = CreateWindowExW(
            Default::default(),
            PCWSTR(main_class_name.as_ptr()),
            PCWSTR(app_title.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        ) else {
            GdiplusShutdown(gdiplus_token);
            let _ = CloseHandle(hmutex);
            return;
        };

        let Ok(popup_hwnd) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            PCWSTR(popup_class_name.as_ptr()),
            PCWSTR(app_title.as_ptr()),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            hinstance,
            None,
        ) else {
            let _ = DestroyWindow(main_hwnd);
            GdiplusShutdown(gdiplus_token);
            let _ = CloseHandle(hmutex);
            return;
        };

        let cfg_path = config_file_path();
        let config = load_or_init_config(&cfg_path).unwrap_or_default();
        let poll_ms = (config.poll_interval_secs.clamp(10, 3600) * 1000) as u32;

        let shared = Arc::new(Mutex::new(SharedState::default()));
        let worker_tx = spawn_poll_worker(config.clone(), Arc::clone(&shared), main_hwnd.0 as isize);

        let taskbar_msg_name = to_wide_null("TaskbarCreated");
        let taskbar_created_msg = RegisterWindowMessageW(PCWSTR(taskbar_msg_name.as_ptr()));

        let mut app_state = Box::new(AppUiState {
            main_hwnd,
            popup_hwnd,
            tray_icon: None,
            tray_added: false,
            taskbar_created_msg,
            theme: detect_windows_theme(),
            config,
            shared,
            worker_tx,
            last_hover_poll_req: None,
            menu_open: false,
            menu_closed_at: None,
            suppress_until_cursor_leaves: false,
            hover_timer_armed: false,
            hover_seed_cursor: POINT::default(),
            pinned_by_click: false,
            flyout_visible: false,
            flyout_rect: RECT::default(),
            anim_step: 0,
            outside_ticks: 0,
            rename_menu_targets: Vec::new(),
        });

        APP_STATE_PTR = &mut *app_state as *mut AppUiState;

        // Add initial tray icon immediately (worker updates it within ~100ms once initial poll completes)
        app_state.update_tray_icon();

        // Register WM_DEVICECHANGE notifications for HID devices & Audio endpoints (3.5mm jack / Bluetooth audio)
        let hid_guid = HidD_GetHidGuid();
        let dev_filter = DEV_BROADCAST_DEVICEINTERFACE_W {
            dbcc_size: std::mem::size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
            dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
            dbcc_reserved: 0,
            dbcc_classguid: hid_guid,
            dbcc_name: [0],
        };
        let hdev_notify = RegisterDeviceNotificationW(
            main_hwnd,
            &dev_filter as *const _ as *const std::ffi::c_void,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        )
        .ok();

        let audio_render_guid = GUID::from_u128(0xe6327cad_dcec_4949_ae8a_991e976a79d2);
        let audio_filter = DEV_BROADCAST_DEVICEINTERFACE_W {
            dbcc_size: std::mem::size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
            dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
            dbcc_reserved: 0,
            dbcc_classguid: audio_render_guid,
            dbcc_name: [0],
        };
        let haudio_notify = RegisterDeviceNotificationW(
            main_hwnd,
            &audio_filter as *const _ as *const std::ffi::c_void,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        )
        .ok();

        // Start low-frequency 60-second poll timer
        let _ = SetTimer(main_hwnd, TIMER_POLL, poll_ms, None);

        // Native Win32 message loop (0% CPU when idle, blocked in kernel GetMessageW)
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        if let Some(ha) = haudio_notify {
            let _ = UnregisterDeviceNotification(ha);
        }
        if let Some(hn) = hdev_notify {
            let _ = UnregisterDeviceNotification(hn);
        }

        APP_STATE_PTR = std::ptr::null_mut();
        let _ = DestroyWindow(popup_hwnd);
        drop(app_state);

        GdiplusShutdown(gdiplus_token);
        let _ = CloseHandle(hmutex);
    }
}
