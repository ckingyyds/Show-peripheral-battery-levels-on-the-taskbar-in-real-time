use windows::core::PCWSTR;
use windows::Win32::Foundation::WIN32_ERROR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ, REG_VALUE_TYPE,
};

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const APP_VALUE_NAME: &str = "BatteryTray";

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn current_exe_quoted() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\"", exe.to_string_lossy()))
}

pub fn is_autostart_enabled() -> bool {
    let Some(expected) = current_exe_quoted() else {
        return false;
    };
    unsafe {
        let subkey = to_wide_null(RUN_SUBKEY);
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        ) != WIN32_ERROR(0)
        {
            return false;
        }
        let val_name = to_wide_null(APP_VALUE_NAME);
        let mut val_type = REG_VALUE_TYPE::default();
        let mut byte_len = 0u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(val_name.as_ptr()),
            None,
            Some(&mut val_type),
            None,
            Some(&mut byte_len),
        ) == WIN32_ERROR(0)
            && val_type == REG_SZ
            && byte_len >= 4;

        let mut matched = false;
        if ok {
            let mut buf = vec![0u8; byte_len as usize];
            if RegQueryValueExW(
                hkey,
                PCWSTR(val_name.as_ptr()),
                None,
                Some(&mut val_type),
                Some(buf.as_mut_ptr()),
                Some(&mut byte_len),
            ) == WIN32_ERROR(0)
            {
                let u16_slice =
                    std::slice::from_raw_parts(buf.as_ptr() as *const u16, (byte_len as usize) / 2);
                let end = u16_slice
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(u16_slice.len());
                let actual = String::from_utf16_lossy(&u16_slice[..end]).trim().to_string();
                matched = actual.eq_ignore_ascii_case(&expected)
                    || actual.trim_matches('"').eq_ignore_ascii_case(expected.trim_matches('"'));
            }
        }
        let _ = RegCloseKey(hkey);
        matched
    }
}

pub fn set_autostart_enabled(enable: bool) -> Result<(), String> {
    unsafe {
        let subkey = to_wide_null(RUN_SUBKEY);
        let mut hkey = HKEY::default();
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        );
        if status != WIN32_ERROR(0) {
            return Err(format!("打开注册表 Run 键失败: {:?}", status));
        }

        let val_name = to_wide_null(APP_VALUE_NAME);
        let res = if enable {
            let quoted = current_exe_quoted().ok_or("无法获取当前程序路径")?;
            let data_w = to_wide_null(&quoted);
            let bytes =
                std::slice::from_raw_parts(data_w.as_ptr() as *const u8, data_w.len() * 2);
            let st = RegSetValueExW(hkey, PCWSTR(val_name.as_ptr()), 0, REG_SZ, Some(bytes));
            if st == WIN32_ERROR(0) {
                Ok(())
            } else {
                Err(format!("写入自启动注册表项失败: {:?}", st))
            }
        } else {
            let st = RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr()));
            if st == WIN32_ERROR(0) || st == WIN32_ERROR(2) {
                Ok(())
            } else {
                Err(format!("删除自启动注册表项失败: {:?}", st))
            }
        };

        let _ = RegCloseKey(hkey);
        res
    }
}
