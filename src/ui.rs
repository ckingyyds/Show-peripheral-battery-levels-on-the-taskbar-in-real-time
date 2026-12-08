use windows::core::{GUID, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE, WIN32_ERROR};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetMonitorInfoW,
    MonitorFromPoint, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Graphics::GdiPlus::{
    FillModeAlternate, FontStyleBold, FontStyleRegular, GdipAddPathArc, GdipClosePathFigure,
    GdipCreateBitmapFromScan0, GdipCreateFont, GdipCreateFontFamilyFromName, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipCreateStringFormat, GdipDeleteBrush, GdipDeleteFont,
    GdipDeleteFontFamily, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen,
    GdipDeleteStringFormat, GdipDrawEllipse, GdipDrawLine, GdipDrawPath, GdipDrawString,
    GdipFillEllipse, GdipFillPath, GdipFillPolygon, GdipFillRectangle, GdipGetImageGraphicsContext,
    GdipGraphicsClear, GdipSetPixelOffsetMode, GdipSetSmoothingMode, GdipSetStringFormatAlign,
    GdipSetStringFormatLineAlign, GdipSetTextRenderingHint, GpBitmap,
    GpFont, GpFontFamily, GpGraphics, GpImage, GpPath, GpPen, GpSolidFill, GpStringFormat,
    PixelOffsetModeHalf, PointF, RectF, SmoothingModeAntiAlias, StringAlignmentCenter,
    StringAlignmentFar, StringAlignmentNear, StringFormatFlagsNoWrap,
    TextRenderingHintAntiAliasGridFit, UnitPixel,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
    REG_VALUE_TYPE,
};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Shell::{Shell_NotifyIconGetRect, NOTIFYICONIDENTIFIER};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, GetSystemMetrics, SetWindowPos, ShowWindow, UpdateLayeredWindow, HICON,
    HWND_TOPMOST, ICONINFO, SM_CXSMICON, SM_CYSMICON, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE,
    ULW_ALPHA,
};

use crate::models::{
    ChargeState, ConnectionMode, DeviceKind, OnlineState, PeripheralDevice,
};

const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026_200A;

#[derive(Debug, Clone, Copy)]
pub struct ThemeInfo {
    pub app_dark: bool,
    pub taskbar_dark: bool,
}

pub fn detect_windows_theme() -> ThemeInfo {
    let app_light = read_personalize_dword("AppsUseLightTheme").unwrap_or(0);
    let sys_light = read_personalize_dword("SystemUsesLightTheme").unwrap_or(0);
    ThemeInfo {
        app_dark: app_light == 0,
        taskbar_dark: sys_light == 0,
    }
}

fn read_personalize_dword(value_name: &str) -> Option<u32> {
    unsafe {
        let subkey: Vec<u16> =
            "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
                .encode_utf16()
                .collect();
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        ) != WIN32_ERROR(0)
        {
            return None;
        }
        let name_w: Vec<u16> = value_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut val_type = REG_VALUE_TYPE::default();
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut val_type),
            Some(&mut data as *mut u32 as *mut u8),
            Some(&mut size),
        ) == WIN32_ERROR(0)
            && val_type == REG_DWORD;
        let _ = RegCloseKey(hkey);
        if ok {
            Some(data)
        } else {
            None
        }
    }
}

#[inline]
const fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

pub fn system_dpi_scale() -> f32 {
    unsafe {
        let dpi = GetDpiForSystem();
        if dpi == 0 {
            1.0
        } else {
            (dpi as f32) / 96.0
        }
    }
}

unsafe fn create_rounded_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
    let mut path: *mut GpPath = std::ptr::null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path).0 != 0 || path.is_null() {
        return std::ptr::null_mut();
    }
    let d = (r * 2.0).min(w).min(h);
    if d <= 0.5 {
        let _ = GdipAddPathArc(path, x, y, 0.1, 0.1, 180.0, 90.0);
        let _ = GdipClosePathFigure(path);
        return path;
    }
    let _ = GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    let _ = GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    let _ = GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    let _ = GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    let _ = GdipClosePathFigure(path);
    path
}

unsafe fn fill_rounded_rect(g: *mut GpGraphics, x: f32, y: f32, w: f32, h: f32, r: f32, color: u32) {
    let path = create_rounded_path(x, y, w, h, r);
    if path.is_null() {
        return;
    }
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    if GdipCreateSolidFill(color, &mut brush).0 == 0 && !brush.is_null() {
        let _ = GdipFillPath(g, brush as *mut _, path);
        let _ = GdipDeleteBrush(brush as *mut _);
    }
    let _ = GdipDeletePath(path);
}

unsafe fn stroke_rounded_rect(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: u32,
    width: f32,
) {
    let path = create_rounded_path(x, y, w, h, r);
    if path.is_null() {
        return;
    }
    let mut pen: *mut GpPen = std::ptr::null_mut();
    if GdipCreatePen1(color, width, UnitPixel, &mut pen).0 == 0 && !pen.is_null() {
        let _ = GdipDrawPath(g, pen, path);
        let _ = GdipDeletePen(pen);
    }
    let _ = GdipDeletePath(path);
}

unsafe fn create_ui_font(size_px: f32, bold: bool) -> (*mut GpFontFamily, *mut GpFont) {
    for family_name in ["Segoe UI Variable Text\0", "Microsoft YaHei UI\0", "Segoe UI\0"] {
        let wide: Vec<u16> = family_name.encode_utf16().collect();
        let mut fam: *mut GpFontFamily = std::ptr::null_mut();
        if GdipCreateFontFamilyFromName(PCWSTR(wide.as_ptr()), std::ptr::null_mut(), &mut fam).0
            == 0
            && !fam.is_null()
        {
            let mut font: *mut GpFont = std::ptr::null_mut();
            let style = if bold {
                FontStyleBold.0
            } else {
                FontStyleRegular.0
            };
            if GdipCreateFont(fam, size_px, style, UnitPixel, &mut font).0 == 0 && !font.is_null() {
                return (fam, font);
            }
            let _ = GdipDeleteFontFamily(fam);
        }
    }
    (std::ptr::null_mut(), std::ptr::null_mut())
}

unsafe fn draw_text(
    g: *mut GpGraphics,
    text: &str,
    font: *mut GpFont,
    rect: RectF,
    color: u32,
    h_align: i32,
    v_align: i32,
) {
    if font.is_null() || text.is_empty() {
        return;
    }
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    if GdipCreateSolidFill(color, &mut brush).0 != 0 || brush.is_null() {
        return;
    }
    let mut fmt: *mut GpStringFormat = std::ptr::null_mut();
    if GdipCreateStringFormat(StringFormatFlagsNoWrap.0, 0, &mut fmt).0 == 0 && !fmt.is_null() {
        let _ = GdipSetStringFormatAlign(fmt, windows::Win32::Graphics::GdiPlus::StringAlignment(h_align));
        let _ = GdipSetStringFormatLineAlign(
            fmt,
            windows::Win32::Graphics::GdiPlus::StringAlignment(v_align),
        );
        let wide: Vec<u16> = text.encode_utf16().collect();
        let _ = GdipDrawString(
            g,
            PCWSTR(wide.as_ptr()),
            wide.len() as i32,
            font,
            &rect,
            fmt,
            brush as *mut _,
        );
        let _ = GdipDeleteStringFormat(fmt);
    }
    let _ = GdipDeleteBrush(brush as *mut _);
}

unsafe fn draw_lightning_bolt(g: *mut GpGraphics, cx: f32, cy: f32, scale: f32, color: u32) {
    let pts = [
        PointF {
            X: cx + 1.2 * scale,
            Y: cy - 5.5 * scale,
        },
        PointF {
            X: cx - 3.6 * scale,
            Y: cy + 0.6 * scale,
        },
        PointF {
            X: cx - 0.3 * scale,
            Y: cy + 0.6 * scale,
        },
        PointF {
            X: cx - 1.4 * scale,
            Y: cy + 5.5 * scale,
        },
        PointF {
            X: cx + 3.6 * scale,
            Y: cy - 0.6 * scale,
        },
        PointF {
            X: cx + 0.3 * scale,
            Y: cy - 0.6 * scale,
        },
    ];
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    if GdipCreateSolidFill(color, &mut brush).0 == 0 && !brush.is_null() {
        let _ = GdipFillPolygon(
            g,
            brush as *mut _,
            pts.as_ptr(),
            pts.len() as i32,
            FillModeAlternate,
        );
        let _ = GdipDeleteBrush(brush as *mut _);
    }
}

unsafe fn draw_device_vector_icon(
    g: *mut GpGraphics,
    kind: DeviceKind,
    cx: f32,
    cy: f32,
    s: f32,
    color: u32,
) {
    let mut pen: *mut GpPen = std::ptr::null_mut();
    if GdipCreatePen1(color, (1.5 * s).max(1.2), UnitPixel, &mut pen).0 != 0 || pen.is_null() {
        return;
    }

    match kind {
        DeviceKind::Mouse => {
            // Crisp rounded mouse body + scroll wheel
            let mw = 11.0 * s;
            let mh = 16.0 * s;
            stroke_rounded_rect(g, cx - mw * 0.5, cy - mh * 0.5, mw, mh, 5.2 * s, color, 1.5 * s);
            let _ = GdipDrawLine(g, pen, cx, cy - mh * 0.28, cx, cy - mh * 0.05);
        }
        DeviceKind::Keyboard => {
            // Keyboard frame + key dots
            let kw = 17.0 * s;
            let kh = 11.5 * s;
            let x0 = cx - kw * 0.5;
            let y0 = cy - kh * 0.5;
            stroke_rounded_rect(g, x0, y0, kw, kh, 2.5 * s, color, 1.4 * s);
            let mut brush: *mut GpSolidFill = std::ptr::null_mut();
            if GdipCreateSolidFill(color, &mut brush).0 == 0 && !brush.is_null() {
                for row in 0..2 {
                    for col in 0..4 {
                        let kx = x0 + (2.7 + col as f32 * 3.3) * s;
                        let ky = y0 + (2.5 + row as f32 * 3.0) * s;
                        let _ = GdipFillRectangle(g, brush as *mut _, kx, ky, 1.8 * s, 1.6 * s);
                    }
                }
                // Spacebar
                let _ = GdipFillRectangle(
                    g,
                    brush as *mut _,
                    cx - 4.2 * s,
                    y0 + 8.3 * s,
                    8.4 * s,
                    1.4 * s,
                );
                let _ = GdipDeleteBrush(brush as *mut _);
            }
        }
        DeviceKind::Headset => {
            // Headband arc + earcups
            let r = 6.5 * s;
            let _ = GdipDrawEllipse(g, pen, cx - r, cy - r, r * 2.0, r * 2.0);
            fill_rounded_rect(g, cx - 8.0 * s, cy - 0.5 * s, 3.2 * s, 6.2 * s, 1.5 * s, color);
            fill_rounded_rect(g, cx + 4.8 * s, cy - 0.5 * s, 3.2 * s, 6.2 * s, 1.5 * s, color);
        }
        DeviceKind::Gamepad | DeviceKind::Other => {
            let w = 15.0 * s;
            let h = 11.0 * s;
            stroke_rounded_rect(g, cx - w * 0.5, cy - h * 0.5, w, h, 3.5 * s, color, 1.5 * s);
            let _ = GdipDrawEllipse(g, pen, cx - 2.0 * s, cy - 2.0 * s, 4.0 * s, 4.0 * s);
        }
    }

    let _ = GdipDeletePen(pen);
}

/// Render dynamic system tray icon sized to `SM_CXSMICON x SM_CYSMICON`, reflecting lowest peripheral battery.
pub fn render_tray_icon(
    devices: &[PeripheralDevice],
    low_threshold: u8,
    theme: ThemeInfo,
) -> Option<HICON> {
    unsafe {
        let w = GetSystemMetrics(SM_CXSMICON).clamp(16, 64);
        let h = GetSystemMetrics(SM_CYSMICON).clamp(16, 64);

        // Determine lowest battery among online devices first; fallback to sleeping cached battery
        let min_online = devices
            .iter()
            .filter(|d| d.online_state == OnlineState::Online)
            .filter_map(|d| d.battery)
            .min();
        let min_any = min_online.or_else(|| devices.iter().filter_map(|d| d.battery).min());
        let any_charging = devices.iter().any(|d| {
            d.online_state == OnlineState::Online
                && matches!(d.charge_state, ChargeState::Charging | ChargeState::Full)
        });

        let fill_color = match min_any {
            Some(pct) if pct <= low_threshold => argb(255, 239, 68, 68), // Red warning
            Some(_) if any_charging => argb(255, 56, 189, 248),          // Charging sky-cyan
            Some(pct) if pct <= 45 => argb(255, 245, 158, 11),           // Amber mid
            Some(_) => argb(255, 34, 197, 94),                           // Emerald normal
            None => argb(255, 148, 163, 184),                            // Neutral slate
        };

        let border_color = if min_any.map(|p| p <= low_threshold).unwrap_or(false) {
            argb(255, 248, 113, 113)
        } else if theme.taskbar_dark {
            argb(245, 244, 244, 246)
        } else {
            argb(245, 36, 38, 44)
        };

        let mut argb_buf = vec![0u32; (w * h) as usize];
        let mut gp_bmp: *mut GpBitmap = std::ptr::null_mut();
        if GdipCreateBitmapFromScan0(
            w,
            h,
            w * 4,
            PIXEL_FORMAT_32BPP_ARGB,
            Some(argb_buf.as_mut_ptr() as *mut u8),
            &mut gp_bmp,
        )
        .0 != 0
            || gp_bmp.is_null()
        {
            return None;
        }

        let mut g: *mut GpGraphics = std::ptr::null_mut();
        if GdipGetImageGraphicsContext(gp_bmp as *mut GpImage, &mut g).0 == 0 && !g.is_null() {
            let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            let _ = GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
            let _ = GdipGraphicsClear(g, 0);

            let fw = w as f32;
            let _fh = h as f32;
            let s = fw / 16.0;

            // Horizontal crisp battery silhouette
            let bx = (1.2 * s).round();
            let by = (3.4 * s).round();
            let bw = (11.8 * s).round();
            let bh = (9.2 * s).round();
            let stroke_w = (1.35 * s).max(1.1);

            stroke_rounded_rect(g, bx, by, bw, bh, 2.0 * s, border_color, stroke_w);
            // Positive battery nub
            fill_rounded_rect(
                g,
                bx + bw + 0.6 * s,
                by + bh * 0.27,
                (1.5 * s).max(1.2),
                bh * 0.46,
                0.7 * s,
                border_color,
            );

            // Inner battery fill bar
            let pad = (1.9 * s).max(1.6);
            let inner_max_w = (bw - pad * 2.0).max(1.0);
            let inner_h = (bh - pad * 2.0).max(1.0);
            let ratio = min_any.map(|p| (p as f32 / 100.0).clamp(0.12, 1.0)).unwrap_or(0.45);
            let fill_w = (inner_max_w * ratio).max(1.5 * s);
            fill_rounded_rect(
                g,
                bx + pad,
                by + pad,
                fill_w,
                inner_h,
                1.0 * s,
                fill_color,
            );

            if any_charging {
                draw_lightning_bolt(
                    g,
                    bx + bw * 0.5,
                    by + bh * 0.5,
                    0.75 * s,
                    argb(255, 255, 255, 255),
                );
            }

            let _ = GdipDeleteGraphics(g);
        }
        let _ = windows::Win32::Graphics::GdiPlus::GdipDisposeImage(gp_bmp as *mut GpImage);

        // Convert to Win32 HICON via 32-bit DIBSection
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(color_bmp) =
            CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
        else {
            return None;
        };
        if bits_ptr.is_null() {
            let _ = DeleteObject(color_bmp);
            return None;
        }

        std::ptr::copy_nonoverlapping(argb_buf.as_ptr(), bits_ptr as *mut u32, argb_buf.len());
        let mask_bmp: HBITMAP = CreateBitmap(w, h, 1, 1, None);

        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let hicon = CreateIconIndirect(&icon_info).ok();

        let _ = DeleteObject(mask_bmp);
        let _ = DeleteObject(color_bmp);
        hicon
    }
}

pub fn get_tray_icon_rect(main_hwnd: HWND, tray_uid: u32) -> Option<RECT> {
    unsafe {
        let ident = NOTIFYICONIDENTIFIER {
            cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: main_hwnd,
            uID: tray_uid,
            guidItem: GUID::zeroed(),
        };
        Shell_NotifyIconGetRect(&ident).ok()
    }
}

/// Compute popup card dimensions and ideal screen top-left `(x, y)` anchored near the tray icon.
pub fn compute_card_placement(
    device_count: usize,
    anchor_rect: Option<RECT>,
    cursor_pt: POINT,
    scale: f32,
) -> (i32, i32, i32, i32) {
    let rows = device_count.max(1);
    let shadow_pad = (12.0 * scale).round() as i32;
    let header_h = (44.0 * scale).round() as i32;
    let row_h = (60.0 * scale).round() as i32;
    let row_gap = (8.0 * scale).round() as i32;
    let bottom_pad = (14.0 * scale).round() as i32;

    let inner_w = (324.0 * scale).round() as i32;
    let inner_h = header_h + (rows as i32) * row_h + ((rows.saturating_sub(1)) as i32) * row_gap + bottom_pad;

    let total_w = inner_w + shadow_pad * 2;
    let total_h = inner_h + shadow_pad * 2;

    let (ax, ay, icon_top, icon_bottom) = if let Some(r) = anchor_rect {
        ((r.left + r.right) / 2, (r.top + r.bottom) / 2, r.top, r.bottom)
    } else {
        (cursor_pt.x, cursor_pt.y, cursor_pt.y - 12, cursor_pt.y + 12)
    };

    unsafe {
        let hmon = MonitorFromPoint(POINT { x: ax, y: ay }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            }
        };

        let margin = (6.0 * scale).round() as i32;
        let mut x = ax - total_w / 2;
        x = x.clamp(work.left + margin, (work.right - total_w - margin).max(work.left));

        let gap = (10.0 * scale).round() as i32;
        let y = if ay >= work.bottom - 4 {
            // Taskbar at bottom: float cleanly above taskbar with safe clearance
            work.bottom - total_h - gap
        } else if ay <= work.top + 4 {
            // Taskbar at top
            work.top + gap
        } else if icon_top - total_h - gap >= work.top {
            // Inside Windows 11 '^' tray overflow flyout: keep clear gap above icon so cursor/icon is never crowded
            icon_top - total_h - gap
        } else {
            icon_bottom + gap
        };

        (x, y, total_w, total_h)
    }
}

/// Render and present the Windows 11 borderless layered flyout card via `UpdateLayeredWindow`.
pub fn render_and_show_flyout_card(
    popup_hwnd: HWND,
    devices: &[PeripheralDevice],
    low_threshold: u8,
    theme: ThemeInfo,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    master_alpha: u8,
    show_window: bool,
) {
    if w <= 16 || h <= 16 {
        return;
    }

    let scale = system_dpi_scale();
    let mut argb_buf = vec![0u32; (w * h) as usize];

    unsafe {
        let mut gp_bmp: *mut GpBitmap = std::ptr::null_mut();
        if GdipCreateBitmapFromScan0(
            w,
            h,
            w * 4,
            PIXEL_FORMAT_32BPP_ARGB,
            Some(argb_buf.as_mut_ptr() as *mut u8),
            &mut gp_bmp,
        )
        .0 != 0
            || gp_bmp.is_null()
        {
            return;
        }

        let mut g: *mut GpGraphics = std::ptr::null_mut();
        if GdipGetImageGraphicsContext(gp_bmp as *mut GpImage, &mut g).0 == 0 && !g.is_null() {
            let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            let _ = GdipSetTextRenderingHint(g, TextRenderingHintAntiAliasGridFit);
            let _ = GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
            let _ = GdipGraphicsClear(g, 0);

            draw_flyout_contents(g, devices, low_threshold, theme, w as f32, h as f32, scale);

            let _ = GdipDeleteGraphics(g);
        }
        let _ = windows::Win32::Graphics::GdiPlus::GdipDisposeImage(gp_bmp as *mut GpImage);

        // Create 32-bit DIBSection & premultiply alpha for UpdateLayeredWindow (AC_SRC_ALPHA)
        let screen_dc = windows::Win32::Graphics::Gdi::GetDC(None);
        let mem_dc = CreateCompatibleDC(screen_dc);

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        if let Ok(dib) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) {
            if !bits_ptr.is_null() {
                let dst = std::slice::from_raw_parts_mut(bits_ptr as *mut u32, argb_buf.len());
                for (d, &px) in dst.iter_mut().zip(argb_buf.iter()) {
                    let a = (px >> 24) & 0xFF;
                    if a == 0 {
                        *d = 0;
                    } else if a == 255 {
                        *d = px;
                    } else {
                        let r = (((px >> 16) & 0xFF) * a + 127) / 255;
                        let gr = (((px >> 8) & 0xFF) * a + 127) / 255;
                        let b = ((px & 0xFF) * a + 127) / 255;
                        *d = (a << 24) | (r << 16) | (gr << 8) | b;
                    }
                }

                let old_obj = windows::Win32::Graphics::Gdi::SelectObject(mem_dc, dib);
                let pt_dst = POINT { x, y };
                let sz = SIZE { cx: w, cy: h };
                let pt_src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: master_alpha,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };

                let _ = UpdateLayeredWindow(
                    popup_hwnd,
                    screen_dc,
                    Some(&pt_dst),
                    Some(&sz),
                    mem_dc,
                    Some(&pt_src),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );

                if show_window {
                    let _ = ShowWindow(popup_hwnd, SW_SHOWNOACTIVATE);
                    let _ = SetWindowPos(
                        popup_hwnd,
                        HWND_TOPMOST,
                        x,
                        y,
                        w,
                        h,
                        SWP_NOACTIVATE,
                    );
                }

                let _ = windows::Win32::Graphics::Gdi::SelectObject(mem_dc, old_obj);
            }
            let _ = DeleteObject(dib);
        }

        let _ = DeleteDC(mem_dc);
        let _ = windows::Win32::Graphics::Gdi::ReleaseDC(None, screen_dc);
    }
}

pub fn hide_flyout_card(popup_hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(popup_hwnd, SW_HIDE);
    }
}

unsafe fn draw_flyout_contents(
    g: *mut GpGraphics,
    devices: &[PeripheralDevice],
    low_threshold: u8,
    theme: ThemeInfo,
    total_w: f32,
    total_h: f32,
    s: f32,
) {
    let dark = theme.app_dark;
    let pad = (12.0 * s).round();
    let cx = pad;
    let cy = pad;
    let cw = total_w - pad * 2.0;
    let ch = total_h - pad * 2.0;
    let radius = 12.0 * s;

    // Multi-pass soft ambient shadow
    for i in (1..=6).rev() {
        let spread = (i as f32) * 1.6 * s;
        let y_shift = (i as f32) * 0.65 * s;
        let alpha = if dark {
            (28 - i * 4).max(3) as u8
        } else {
            (18 - i * 2).max(2) as u8
        };
        fill_rounded_rect(
            g,
            cx - spread,
            cy - spread + y_shift,
            cw + spread * 2.0,
            ch + spread * 2.0,
            radius + spread * 0.7,
            argb(alpha, 0, 0, 0),
        );
    }

    // Main card surface + crisp 1px Win11 border
    let card_bg = if dark {
        argb(246, 30, 31, 36)
    } else {
        argb(248, 248, 250, 252)
    };
    let card_border = if dark {
        argb(38, 255, 255, 255)
    } else {
        argb(26, 15, 23, 42)
    };
    fill_rounded_rect(g, cx, cy, cw, ch, radius, card_bg);
    stroke_rounded_rect(g, cx + 0.5, cy + 0.5, cw - 1.0, ch - 1.0, radius, card_border, 1.0);

    let text_primary = if dark {
        argb(255, 244, 244, 246)
    } else {
        argb(255, 24, 24, 27)
    };
    let text_muted = if dark {
        argb(255, 156, 163, 175)
    } else {
        argb(255, 107, 114, 128)
    };
    let row_bg = if dark {
        argb(255, 42, 44, 52)
    } else {
        argb(255, 255, 255, 255)
    };
    let row_border = if dark {
        argb(20, 255, 255, 255)
    } else {
        argb(16, 15, 23, 42)
    };

    let (fam_title, font_title) = create_ui_font(13.0 * s, true);
    let (fam_name, font_name) = create_ui_font(13.0 * s, true);
    let (fam_tag, font_tag) = create_ui_font(10.5 * s, true);
    let (fam_sub, font_sub) = create_ui_font(11.5 * s, false);
    let (fam_pct, font_pct) = create_ui_font(13.5 * s, true);

    // Header
    let inner_x = cx + 14.0 * s;
    let inner_w = cw - 28.0 * s;
    draw_text(
        g,
        "外设状态监控",
        font_title,
        RectF {
            X: inner_x,
            Y: cy + 10.0 * s,
            Width: inner_w * 0.6,
            Height: 22.0 * s,
        },
        text_primary,
        StringAlignmentNear.0,
        StringAlignmentCenter.0,
    );

    let count_text = format!("共 {} 台设备", devices.len());
    draw_text(
        g,
        &count_text,
        font_sub,
        RectF {
            X: inner_x,
            Y: cy + 10.0 * s,
            Width: inner_w,
            Height: 22.0 * s,
        },
        text_muted,
        StringAlignmentFar.0,
        StringAlignmentCenter.0,
    );

    let mut cur_y = cy + 40.0 * s;
    let row_h = 60.0 * s;
    let row_gap = 8.0 * s;

    if devices.is_empty() {
        fill_rounded_rect(g, inner_x, cur_y, inner_w, row_h, 8.5 * s, row_bg);
        stroke_rounded_rect(g, inner_x, cur_y, inner_w, row_h, 8.5 * s, row_border, 1.0);
        draw_text(
            g,
            "暂未检测到外部鼠标 / 键盘 / 蓝牙外设",
            font_sub,
            RectF {
                X: inner_x,
                Y: cur_y,
                Width: inner_w,
                Height: row_h,
            },
            text_muted,
            StringAlignmentCenter.0,
            StringAlignmentCenter.0,
        );
    } else {
        for dev in devices {
            fill_rounded_rect(g, inner_x, cur_y, inner_w, row_h, 8.5 * s, row_bg);
            stroke_rounded_rect(g, inner_x, cur_y, inner_w, row_h, 8.5 * s, row_border, 1.0);

            // Left icon circle
            let icon_box = 34.0 * s;
            let icon_x = inner_x + 10.0 * s;
            let icon_y = cur_y + (row_h - icon_box) * 0.5;
            let icon_bg = if dark {
                argb(255, 54, 57, 68)
            } else {
                argb(255, 241, 245, 249)
            };
            let mut circle_brush: *mut GpSolidFill = std::ptr::null_mut();
            if GdipCreateSolidFill(icon_bg, &mut circle_brush).0 == 0 && !circle_brush.is_null() {
                let _ = GdipFillEllipse(g, circle_brush as *mut _, icon_x, icon_y, icon_box, icon_box);
                let _ = GdipDeleteBrush(circle_brush as *mut _);
            }

            let icon_tint = if dev.online_state == OnlineState::Sleeping {
                text_muted
            } else {
                text_primary
            };
            draw_device_vector_icon(
                g,
                dev.kind,
                icon_x + icon_box * 0.5,
                icon_y + icon_box * 0.5,
                s,
                icon_tint,
            );

            // Top line: Device Name + Connection Mode Pill
            let content_x = icon_x + icon_box + 10.0 * s;
            let content_w = (inner_x + inner_w - 12.0 * s) - content_x;

            // Connection pill badge
            let (pill_bg, pill_fg) = match dev.connection {
                ConnectionMode::Bluetooth => {
                    if dark {
                        (argb(46, 59, 130, 246), argb(255, 96, 165, 250))
                    } else {
                        (argb(34, 37, 99, 235), argb(255, 29, 78, 216))
                    }
                }
                ConnectionMode::Wireless24G => {
                    if dark {
                        (argb(48, 139, 92, 246), argb(255, 196, 181, 253))
                    } else {
                        (argb(32, 124, 58, 237), argb(255, 109, 40, 217))
                    }
                }
                ConnectionMode::Wired => {
                    if dark {
                        (argb(46, 6, 182, 212), argb(255, 103, 232, 249))
                    } else {
                        (argb(32, 8, 145, 178), argb(255, 14, 116, 144))
                    }
                }
            };

            let pill_w = 40.0 * s;
            let pill_h = 17.0 * s;
            let pill_x = content_x + content_w - pill_w;
            let pill_y = cur_y + 9.0 * s;
            fill_rounded_rect(g, pill_x, pill_y, pill_w, pill_h, 5.0 * s, pill_bg);
            draw_text(
                g,
                dev.connection.label(),
                font_tag,
                RectF {
                    X: pill_x,
                    Y: pill_y,
                    Width: pill_w,
                    Height: pill_h,
                },
                pill_fg,
                StringAlignmentCenter.0,
                StringAlignmentCenter.0,
            );

            // Device Name
            draw_text(
                g,
                &dev.name,
                font_name,
                RectF {
                    X: content_x,
                    Y: cur_y + 8.0 * s,
                    Width: (content_w - pill_w - 6.0 * s).max(40.0),
                    Height: 19.0 * s,
                },
                if dev.online_state == OnlineState::Sleeping {
                    text_muted
                } else {
                    text_primary
                },
                StringAlignmentNear.0,
                StringAlignmentCenter.0,
            );

            // Bottom line: Battery bar + % + Charging / Sleeping / Wired status
            let bar_y = cur_y + 37.0 * s;
            let track_bg = if dark {
                argb(255, 63, 66, 78)
            } else {
                argb(255, 226, 232, 240)
            };

            match (dev.online_state, dev.battery) {
                (OnlineState::Online | OnlineState::ConnectedNoTelemetry, Some(pct)) => {
                    let is_charging =
                        matches!(dev.charge_state, ChargeState::Charging | ChargeState::Full);
                    let bar_color = if pct <= low_threshold && !is_charging {
                        argb(255, 239, 68, 68)
                    } else if is_charging {
                        argb(255, 56, 189, 248)
                    } else if pct <= 45 {
                        argb(255, 245, 158, 11)
                    } else {
                        argb(255, 34, 197, 94)
                    };

                    let right_label_w = if is_charging { 78.0 * s } else { 46.0 * s };
                    let bar_w = (content_w - right_label_w - 6.0 * s).max(40.0 * s);
                    let bar_h = 7.0 * s;

                    fill_rounded_rect(g, content_x, bar_y, bar_w, bar_h, 3.5 * s, track_bg);
                    let fill_w = (bar_w * (pct as f32 / 100.0).clamp(0.04, 1.0)).max(5.0 * s);
                    fill_rounded_rect(g, content_x, bar_y, fill_w, bar_h, 3.5 * s, bar_color);

                    if is_charging {
                        draw_lightning_bolt(
                            g,
                            content_x + bar_w + 10.0 * s,
                            bar_y + bar_h * 0.5,
                            0.85 * s,
                            argb(255, 56, 189, 248),
                        );
                    }

                    let pct_label = match dev.charge_state {
                        ChargeState::Full => format!("已满 {pct}%"),
                        ChargeState::Charging => format!("{pct}%"),
                        _ => format!("{pct}%"),
                    };
                    draw_text(
                        g,
                        &pct_label,
                        font_pct,
                        RectF {
                            X: content_x + bar_w + 4.0 * s,
                            Y: cur_y + 30.0 * s,
                            Width: right_label_w - 4.0 * s,
                            Height: 20.0 * s,
                        },
                        bar_color,
                        StringAlignmentFar.0,
                        StringAlignmentCenter.0,
                    );
                }
                (OnlineState::Sleeping, Some(last_pct)) => {
                    // Sleeping wireless peripheral with preserved last known battery
                    let right_label_w = 104.0 * s;
                    let bar_w = (content_w - right_label_w - 6.0 * s).max(36.0 * s);
                    let bar_h = 6.5 * s;
                    fill_rounded_rect(g, content_x, bar_y, bar_w, bar_h, 3.2 * s, track_bg);
                    let fill_w = (bar_w * (last_pct as f32 / 100.0).clamp(0.04, 1.0)).max(4.0 * s);
                    fill_rounded_rect(
                        g,
                        content_x,
                        bar_y,
                        fill_w,
                        bar_h,
                        3.2 * s,
                        argb(170, 148, 163, 184),
                    );

                    let sleep_txt = format!("休眠 · 上次 {last_pct}%");
                    draw_text(
                        g,
                        &sleep_txt,
                        font_sub,
                        RectF {
                            X: content_x + bar_w + 4.0 * s,
                            Y: cur_y + 31.0 * s,
                            Width: right_label_w - 4.0 * s,
                            Height: 19.0 * s,
                        },
                        text_muted,
                        StringAlignmentFar.0,
                        StringAlignmentCenter.0,
                    );
                }
                (OnlineState::Sleeping, None) => {
                    draw_text(
                        g,
                        "休眠中 / 待唤醒响应",
                        font_sub,
                        RectF {
                            X: content_x,
                            Y: cur_y + 31.0 * s,
                            Width: content_w,
                            Height: 19.0 * s,
                        },
                        text_muted,
                        StringAlignmentNear.0,
                        StringAlignmentCenter.0,
                    );
                }
                (OnlineState::ConnectedNoTelemetry | OnlineState::Online, None) => {
                    let status_text = match dev.connection {
                        ConnectionMode::Wired => {
                            if dev.key.starts_with("jack35mm:") {
                                "3.5mm 音频孔已接入 · 在线"
                            } else {
                                "USB 有线直连 · 在线"
                            }
                        }
                        ConnectionMode::Wireless24G => {
                            if dev.has_vendor_hid {
                                "2.4G 在线 · 可配置协议读取电量"
                            } else {
                                "2.4G 接收器在线 · 不支持电量上报"
                            }
                        }
                        ConnectionMode::Bluetooth => "蓝牙已连接 · 在线",
                    };
                    draw_text(
                        g,
                        status_text,
                        font_sub,
                        RectF {
                            X: content_x,
                            Y: cur_y + 31.0 * s,
                            Width: content_w,
                            Height: 19.0 * s,
                        },
                        text_muted,
                        StringAlignmentNear.0,
                        StringAlignmentCenter.0,
                    );
                }
            }

            cur_y += row_h + row_gap;
        }
    }

    for (fam, font) in [
        (fam_title, font_title),
        (fam_name, font_name),
        (fam_tag, font_tag),
        (fam_sub, font_sub),
        (fam_pct, font_pct),
    ] {
        if !font.is_null() {
            let _ = GdipDeleteFont(font);
        }
        if !fam.is_null() {
            let _ = GdipDeleteFontFamily(fam);
        }
    }
}
