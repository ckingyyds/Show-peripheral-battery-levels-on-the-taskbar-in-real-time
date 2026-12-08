use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, GetMonitorInfoW, GetSysColorBrush, MonitorFromPoint,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_WINDOW, DEFAULT_CHARSET, DEFAULT_PITCH,
    FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, HFONT, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    OUT_DEFAULT_PRECIS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetWindowTextLengthW, GetWindowTextW, IsDialogMessageW, IsWindow, RegisterClassExW,
    SendMessageW, SetForegroundWindow, ShowWindow, TranslateMessage, SW_SHOWNORMAL,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_SETFONT, WNDCLASSEXW, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_GROUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

use crate::models::{ConnectionMode, PeripheralDevice};
use crate::ui::system_dpi_scale;

const ID_OK_BTN: usize = 1;
const ID_CANCEL_BTN: usize = 2;
const ID_EDIT_BOX: usize = 201;
const ID_RESET_BTN: usize = 202;
const ID_RADIO_AUTO: usize = 210;
const ID_RADIO_24G: usize = 211;
const ID_RADIO_WIRED: usize = 212;

const EM_SETSEL: u32 = 0x00B1;
const EM_LIMITTEXT: u32 = 0x00C5;
const ES_AUTOHSCROLL: u32 = 0x0080;
const BS_DEFPUSHBUTTON: u32 = 0x0001;
const BS_AUTORADIOBUTTON: u32 = 0x0009;
const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;
const BST_CHECKED: usize = 1;

#[derive(Debug, Clone)]
pub enum RenameOutcome {
    Cancelled,
    Saved {
        custom_name: Option<String>,
        custom_mode: Option<ConnectionMode>,
    },
    ResetToDefault,
}

struct RenameDialogCtx {
    edit_hwnd: HWND,
    radio_24g: HWND,
    radio_wired: HWND,
    done: bool,
    outcome: RenameOutcome,
}

static mut DIALOG_CTX_PTR: *mut RenameDialogCtx = std::ptr::null_mut();

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn read_edit_text(edit_hwnd: HWND) -> String {
    let len = GetWindowTextLengthW(edit_hwnd);
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize) + 2];
    let copied = GetWindowTextW(edit_hwnd, &mut buf);
    if copied <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..copied as usize])
            .trim()
            .to_string()
    }
}

unsafe fn read_selected_mode(ctx: &RenameDialogCtx) -> Option<ConnectionMode> {
    if !ctx.radio_24g.0.is_null()
        && SendMessageW(ctx.radio_24g, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 as usize == BST_CHECKED
    {
        return Some(ConnectionMode::Wireless24G);
    }
    if !ctx.radio_wired.0.is_null()
        && SendMessageW(ctx.radio_wired, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 as usize
            == BST_CHECKED
    {
        return Some(ConnectionMode::Wired);
    }
    None
}

unsafe extern "system" fn rename_dlg_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ctx_ptr = DIALOG_CTX_PTR;
    match msg {
        WM_COMMAND => {
            if !ctx_ptr.is_null() {
                let ctx = &mut *ctx_ptr;
                let ctrl_id = wparam.0 & 0xFFFF;
                let notify_code = (wparam.0 >> 16) & 0xFFFF;
                if notify_code == 0 {
                    match ctrl_id {
                        ID_OK_BTN => {
                            let input = read_edit_text(ctx.edit_hwnd);
                            let custom_name = if input.is_empty() { None } else { Some(input) };
                            let custom_mode = read_selected_mode(ctx);
                            ctx.outcome = RenameOutcome::Saved {
                                custom_name,
                                custom_mode,
                            };
                            ctx.done = true;
                            let _ = DestroyWindow(hwnd);
                            return LRESULT(0);
                        }
                        ID_RESET_BTN => {
                            ctx.outcome = RenameOutcome::ResetToDefault;
                            ctx.done = true;
                            let _ = DestroyWindow(hwnd);
                            return LRESULT(0);
                        }
                        ID_CANCEL_BTN => {
                            ctx.outcome = RenameOutcome::Cancelled;
                            ctx.done = true;
                            let _ = DestroyWindow(hwnd);
                            return LRESULT(0);
                        }
                        _ => {}
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CLOSE => {
            if !ctx_ptr.is_null() {
                let ctx = &mut *ctx_ptr;
                ctx.outcome = RenameOutcome::Cancelled;
                ctx.done = true;
            }
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn show_rename_dialog(
    owner_hwnd: HWND,
    dev: &PeripheralDevice,
    current_custom_mode: Option<ConnectionMode>,
) -> RenameOutcome {
    unsafe {
        let Ok(hinstance) = GetModuleHandleW(None) else {
            return RenameOutcome::Cancelled;
        };

        let cls_name = to_wide_null("BatteryTrayRenameDialogWnd");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(rename_dlg_proc),
            hInstance: hinstance.into(),
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            lpszClassName: PCWSTR(cls_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let scale = system_dpi_scale();
        let dlg_w = (420.0 * scale).round() as i32;
        let dlg_h = (256.0 * scale).round() as i32;

        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let hmon = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (x, y) = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let work = mi.rcWork;
            (
                work.left + ((work.right - work.left) - dlg_w) / 2,
                work.top + ((work.bottom - work.top) - dlg_h) / 2,
            )
        } else {
            (480, 320)
        };

        let title = to_wide_null("外设改名与模式设置 - BatteryTray");
        let Ok(dlg_hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(cls_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_CAPTION | WS_SYSMENU,
            x,
            y,
            dlg_w,
            dlg_h,
            owner_hwnd,
            None,
            hinstance,
            None,
        ) else {
            return RenameOutcome::Cancelled;
        };

        let face = to_wide_null("Microsoft YaHei UI");
        let font_regular: HFONT = CreateFontW(
            -(13.5 * scale).round() as i32,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face.as_ptr()),
        );
        let font_bold: HFONT = CreateFontW(
            -(14.0 * scale).round() as i32,
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face.as_ptr()),
        );

        let hw_desc = if dev.vid != 0 || dev.pid != 0 {
            format!(
                "设备信息：{} · {}  (VID 0x{:04X} / PID 0x{:04X})",
                dev.kind.label(),
                dev.connection.label(),
                dev.vid,
                dev.pid
            )
        } else {
            format!("设备信息：{} · {}", dev.kind.label(), dev.connection.label())
        };
        let orig_desc = format!("默认识别名：{}", dev.default_name);
        let prompt_desc = "自定义显示名称（留空或点“恢复默认”可还原）：";

        let cls_static = to_wide_null("STATIC");
        let cls_edit = to_wide_null("EDIT");
        let cls_button = to_wide_null("BUTTON");

        let pad_x = (18.0 * scale).round() as i32;
        let content_w = dlg_w - pad_x * 2 - (16.0 * scale).round() as i32;

        let lbl1_txt = to_wide_null(&hw_desc);
        let lbl1 = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(cls_static.as_ptr()),
            PCWSTR(lbl1_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE,
            pad_x,
            (13.0 * scale).round() as i32,
            content_w,
            (20.0 * scale).round() as i32,
            dlg_hwnd,
            None,
            hinstance,
            None,
        )
        .unwrap_or_default();

        let lbl2_txt = to_wide_null(&orig_desc);
        let lbl2 = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(cls_static.as_ptr()),
            PCWSTR(lbl2_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE,
            pad_x,
            (35.0 * scale).round() as i32,
            content_w,
            (20.0 * scale).round() as i32,
            dlg_hwnd,
            None,
            hinstance,
            None,
        )
        .unwrap_or_default();

        let lbl3_txt = to_wide_null(prompt_desc);
        let lbl3 = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(cls_static.as_ptr()),
            PCWSTR(lbl3_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE,
            pad_x,
            (62.0 * scale).round() as i32,
            content_w,
            (20.0 * scale).round() as i32,
            dlg_hwnd,
            None,
            hinstance,
            None,
        )
        .unwrap_or_default();

        let init_txt = to_wide_null(&dev.name);
        let edit_hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(cls_edit.as_ptr()),
            PCWSTR(init_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL),
            pad_x,
            (86.0 * scale).round() as i32,
            content_w,
            (27.0 * scale).round() as i32,
            dlg_hwnd,
            windows::Win32::UI::WindowsAndMessaging::HMENU(ID_EDIT_BOX as *mut _),
            hinstance,
            None,
        )
        .unwrap_or_default();

        // Connection mode override row (useful when a 2.4G USB dongle reports itself without "2.4G" in USB descriptor)
        let mode_y = (124.0 * scale).round() as i32;
        let mode_lbl_txt = to_wide_null("连接标签：");
        let lbl_mode = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(cls_static.as_ptr()),
            PCWSTR(mode_lbl_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE,
            pad_x,
            mode_y + (2.0 * scale).round() as i32,
            (74.0 * scale).round() as i32,
            (22.0 * scale).round() as i32,
            dlg_hwnd,
            None,
            hinstance,
            None,
        )
        .unwrap_or_default();

        let r_auto_txt = to_wide_null("自动识别");
        let radio_auto = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(cls_button.as_ptr()),
            PCWSTR(r_auto_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_GROUP | WS_TABSTOP | WINDOW_STYLE(BS_AUTORADIOBUTTON),
            pad_x + (76.0 * scale).round() as i32,
            mode_y,
            (86.0 * scale).round() as i32,
            (22.0 * scale).round() as i32,
            dlg_hwnd,
            windows::Win32::UI::WindowsAndMessaging::HMENU(ID_RADIO_AUTO as *mut _),
            hinstance,
            None,
        )
        .unwrap_or_default();

        let r_24g_txt = to_wide_null("2.4G 无线");
        let radio_24g = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(cls_button.as_ptr()),
            PCWSTR(r_24g_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(BS_AUTORADIOBUTTON),
            pad_x + (170.0 * scale).round() as i32,
            mode_y,
            (92.0 * scale).round() as i32,
            (22.0 * scale).round() as i32,
            dlg_hwnd,
            windows::Win32::UI::WindowsAndMessaging::HMENU(ID_RADIO_24G as *mut _),
            hinstance,
            None,
        )
        .unwrap_or_default();

        let r_wired_txt = to_wide_null("USB 有线");
        let radio_wired = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(cls_button.as_ptr()),
            PCWSTR(r_wired_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(BS_AUTORADIOBUTTON),
            pad_x + (268.0 * scale).round() as i32,
            mode_y,
            (92.0 * scale).round() as i32,
            (22.0 * scale).round() as i32,
            dlg_hwnd,
            windows::Win32::UI::WindowsAndMessaging::HMENU(ID_RADIO_WIRED as *mut _),
            hinstance,
            None,
        )
        .unwrap_or_default();

        let active_radio = match current_custom_mode {
            Some(ConnectionMode::Wireless24G) => radio_24g,
            Some(ConnectionMode::Wired) => radio_wired,
            _ => radio_auto,
        };
        if !active_radio.0.is_null() {
            let _ = SendMessageW(active_radio, BM_SETCHECK, WPARAM(BST_CHECKED), LPARAM(0));
        }

        let btn_y = (164.0 * scale).round() as i32;
        let btn_h = (30.0 * scale).round() as i32;
        let btn_w = (82.0 * scale).round() as i32;
        let btn_reset_w = (92.0 * scale).round() as i32;
        let gap = (10.0 * scale).round() as i32;

        let cancel_x = pad_x + content_w - btn_w;
        let reset_x = cancel_x - gap - btn_reset_w;
        let ok_x = reset_x - gap - btn_w;

        let ok_txt = to_wide_null("确定");
        let btn_ok = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(cls_button.as_ptr()),
            PCWSTR(ok_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_GROUP | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON),
            ok_x,
            btn_y,
            btn_w,
            btn_h,
            dlg_hwnd,
            windows::Win32::UI::WindowsAndMessaging::HMENU(ID_OK_BTN as *mut _),
            hinstance,
            None,
        )
        .unwrap_or_default();

        let reset_txt = to_wide_null("恢复默认");
        let btn_reset = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(cls_button.as_ptr()),
            PCWSTR(reset_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            reset_x,
            btn_y,
            btn_reset_w,
            btn_h,
            dlg_hwnd,
            windows::Win32::UI::WindowsAndMessaging::HMENU(ID_RESET_BTN as *mut _),
            hinstance,
            None,
        )
        .unwrap_or_default();

        let cancel_txt = to_wide_null("取消");
        let btn_cancel = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(cls_button.as_ptr()),
            PCWSTR(cancel_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            cancel_x,
            btn_y,
            btn_w,
            btn_h,
            dlg_hwnd,
            windows::Win32::UI::WindowsAndMessaging::HMENU(ID_CANCEL_BTN as *mut _),
            hinstance,
            None,
        )
        .unwrap_or_default();

        for ctrl in [
            lbl1,
            lbl2,
            edit_hwnd,
            lbl_mode,
            radio_auto,
            radio_24g,
            radio_wired,
            btn_ok,
            btn_reset,
            btn_cancel,
        ] {
            if !ctrl.0.is_null() {
                let _ = SendMessageW(
                    ctrl,
                    WM_SETFONT,
                    WPARAM(font_regular.0 as usize),
                    LPARAM(1),
                );
            }
        }
        if !lbl3.0.is_null() {
            let _ = SendMessageW(lbl3, WM_SETFONT, WPARAM(font_bold.0 as usize), LPARAM(1));
        }

        if !edit_hwnd.0.is_null() {
            let _ = SendMessageW(edit_hwnd, EM_LIMITTEXT, WPARAM(48), LPARAM(0));
            let _ = SendMessageW(edit_hwnd, EM_SETSEL, WPARAM(0), LPARAM(-1));
        }

        let mut ctx = RenameDialogCtx {
            edit_hwnd,
            radio_24g,
            radio_wired,
            done: false,
            outcome: RenameOutcome::Cancelled,
        };
        DIALOG_CTX_PTR = &mut ctx as *mut RenameDialogCtx;

        let _ = ShowWindow(dlg_hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(dlg_hwnd);
        if !edit_hwnd.0.is_null() {
            let _ = SetFocus(edit_hwnd);
        }

        let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        while !ctx.done && IsWindow(dlg_hwnd).as_bool() {
            let ret = GetMessageW(&mut msg, None, 0, 0);
            if ret.0 <= 0 {
                break;
            }
            if !IsDialogMessageW(dlg_hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        DIALOG_CTX_PTR = std::ptr::null_mut();
        if IsWindow(dlg_hwnd).as_bool() {
            let _ = DestroyWindow(dlg_hwnd);
        }
        if !font_regular.0.is_null() {
            let _ = DeleteObject(font_regular);
        }
        if !font_bold.0.is_null() {
            let _ = DeleteObject(font_bold);
        }

        ctx.outcome
    }
}
