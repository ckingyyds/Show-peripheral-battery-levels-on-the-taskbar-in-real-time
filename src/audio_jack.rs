use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::WIN32_ERROR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE,
    KEY_READ, REG_DWORD, REG_SZ, REG_VALUE_TYPE,
};

use crate::models::{
    ChargeState, ConnectionMode, DeviceKind, OnlineState, PeripheralDevice,
};

const MMDEVICES_RENDER_KEY: &str =
    "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\MMDevices\\Audio\\Render";

// Windows Core Audio MMDevice DEVICE_STATE_ACTIVE == 0x00000001 (plugged in & active)
const DEVICE_STATE_ACTIVE: u32 = 1;

// PKEY_Device_DeviceDesc (endpoint type name, e.g. "耳机" / "Headphones" / "扬声器")
const PROP_ENDPOINT_DESC: &str = "{a45c254e-df1c-4efd-8020-67d146a850e0},2";
// PKEY_DeviceInterface_FriendlyName (audio adapter name, e.g. "Realtek(R) Audio")
const PROP_ADAPTER_NAME: &str = "{b3f8fa53-0004-438e-9003-51a46e139bfc},6";
// Hardware PnP enumerator path (e.g. "{1}.INTELAUDIO\FUNC_01&VEN_10EC..." or "{1}.HDAUDIO\...")
const PROP_HW_PATH: &str = "{b3f8fa53-0004-438e-9003-51a46e139bfc},2";
// Endpoint icon resource (e.g. "%windir%\system32\mmres.dll,-3011" for 3.5mm Headphones)
const PROP_ICON_PATH: &str = "{259abffc-50a7-47ce-af08-68c9a7d73366},12";

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn reg_read_dword(hkey: HKEY, name: &str) -> Option<u32> {
    let name_w = to_wide_null(name);
    let mut val_type = REG_VALUE_TYPE::default();
    let mut data = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    if RegQueryValueExW(
        hkey,
        PCWSTR(name_w.as_ptr()),
        None,
        Some(&mut val_type),
        Some(&mut data as *mut u32 as *mut u8),
        Some(&mut size),
    ) == WIN32_ERROR(0)
        && val_type == REG_DWORD
    {
        Some(data)
    } else {
        None
    }
}

unsafe fn reg_read_string(hkey: HKEY, name: &str) -> Option<String> {
    let name_w = to_wide_null(name);
    let mut val_type = REG_VALUE_TYPE::default();
    let mut size = 0u32;
    if RegQueryValueExW(
        hkey,
        PCWSTR(name_w.as_ptr()),
        None,
        Some(&mut val_type),
        None,
        Some(&mut size),
    ) != WIN32_ERROR(0)
        || val_type != REG_SZ
        || size < 2
    {
        return None;
    }

    let mut buf = vec![0u8; size as usize];
    if RegQueryValueExW(
        hkey,
        PCWSTR(name_w.as_ptr()),
        None,
        Some(&mut val_type),
        Some(buf.as_mut_ptr()),
        Some(&mut size),
    ) != WIN32_ERROR(0)
    {
        return None;
    }

    let u16_slice = std::slice::from_raw_parts(buf.as_ptr() as *const u16, (size as usize) / 2);
    let end = u16_slice
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(u16_slice.len());
    let s = String::from_utf16_lossy(&u16_slice[..end]).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// Detect plugged-in 3.5mm analog wired headphones/headsets via Windows Core Audio MMDevices state (`DeviceState == 1`).
/// When unplugged from the 3.5mm jack, Realtek/HDAudio Jack Sense marks the endpoint `DEVICE_STATE_UNPLUGGED (8)` and it disappears automatically.
pub fn scan_analog_35mm_headphones() -> Vec<PeripheralDevice> {
    let mut result = Vec::new();
    unsafe {
        let root_w = to_wide_null(MMDEVICES_RENDER_KEY);
        let mut hroot = HKEY::default();
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(root_w.as_ptr()),
            0,
            KEY_READ,
            &mut hroot,
        ) != WIN32_ERROR(0)
        {
            return result;
        }

        let mut idx = 0u32;
        loop {
            let mut name_buf = [0u16; 128];
            let mut name_len = (name_buf.len() - 1) as u32;
            let st = RegEnumKeyExW(
                hroot,
                idx,
                PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                None,
                PWSTR::null(),
                None,
                None,
            );
            if st != WIN32_ERROR(0) {
                break;
            }
            idx += 1;

            let guid_str = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let sub_w = to_wide_null(&guid_str);
            let mut hendpoint = HKEY::default();
            if RegOpenKeyExW(hroot, PCWSTR(sub_w.as_ptr()), 0, KEY_READ, &mut hendpoint)
                != WIN32_ERROR(0)
            {
                continue;
            }

            let state = reg_read_dword(hendpoint, "DeviceState").unwrap_or(0);
            if state != DEVICE_STATE_ACTIVE {
                let _ = RegCloseKey(hendpoint);
                continue;
            }

            let props_w = to_wide_null("Properties");
            let mut hprops = HKEY::default();
            if RegOpenKeyExW(hendpoint, PCWSTR(props_w.as_ptr()), 0, KEY_READ, &mut hprops)
                == WIN32_ERROR(0)
            {
                let desc = reg_read_string(hprops, PROP_ENDPOINT_DESC).unwrap_or_default();
                let adapter = reg_read_string(hprops, PROP_ADAPTER_NAME).unwrap_or_default();
                let hw = reg_read_string(hprops, PROP_HW_PATH).unwrap_or_default();
                let icon = reg_read_string(hprops, PROP_ICON_PATH).unwrap_or_default();
                let _ = RegCloseKey(hprops);

                let hw_upper = hw.to_ascii_uppercase();
                let desc_lower = desc.to_ascii_lowercase();
                let icon_lower = icon.to_ascii_lowercase();

                // Onboard HDAUDIO / INTELAUDIO analog controller (exclude USB, Bluetooth, Virtual ROOT, and GPU HDMI/DP audio)
                let is_onboard_analog = (hw_upper.contains("INTELAUDIO\\")
                    || hw_upper.contains("HDAUDIO\\"))
                    && !hw_upper.contains("VEN_10DE")
                    && !hw_upper.contains("VEN_1002")
                    && !hw_upper.contains("USB\\")
                    && !hw_upper.contains("BTH")
                    && !hw_upper.contains("ROOT\\");

                // Windows mmres.dll icon IDs: -3011 = Headphones, -3012 / -3015 = Headset (whereas -3010 = built-in Speakers, -3017 = HDMI)
                let is_headphone_jack = icon_lower.ends_with(",-3011")
                    || icon_lower.ends_with(",-3012")
                    || icon_lower.ends_with(",-3015")
                    || desc == "耳机"
                    || desc == "耳麦"
                    || desc_lower == "headphones"
                    || desc_lower == "headset";

                if is_onboard_analog && is_headphone_jack {
                    let default_name = if adapter.is_empty() {
                        "3.5mm 有线耳机".to_string()
                    } else {
                        format!("3.5mm 有线耳机 ({adapter})")
                    };
                    result.push(PeripheralDevice {
                        key: format!("jack35mm:{}", guid_str.to_ascii_lowercase()),
                        default_name: default_name.clone(),
                        name: default_name,
                        vid: 0,
                        pid: 0,
                        kind: DeviceKind::Headset,
                        connection: ConnectionMode::Wired,
                        battery: None,
                        charge_state: ChargeState::Unknown,
                        online_state: OnlineState::ConnectedNoTelemetry,
                        source: "3.5mm Audio Jack".to_string(),
                        has_vendor_hid: false,
                    });
                }
            }

            let _ = RegCloseKey(hendpoint);
        }

        let _ = RegCloseKey(hroot);
    }
    result
}
