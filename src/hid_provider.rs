use std::collections::HashMap;

use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceInterfaceDetailW, DIGCF_DEVICEINTERFACE,
    DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature, HidD_GetHidGuid,
    HidD_GetManufacturerString, HidD_GetPreparsedData, HidD_GetProductString, HidD_SetFeature,
    HidP_Feature, HidP_GetCaps, HidP_GetUsageValue, HidP_GetValueCaps, HidP_Input, HIDD_ATTRIBUTES,
    HIDP_CAPS, HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Devices::Properties::DEVPROPKEY;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_IO_PENDING, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Threading::{CreateEventW, Sleep, WaitForSingleObject};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use crate::bluetooth::{get_devprop_guid_string, get_devprop_string};
use crate::config::{AppConfig, ParsedVendorReply, VendorProtocolRule};
use crate::models::{
    ChargeState, ConnectionMode, DeviceKind, HidInterfaceRecord, OnlineState, PeripheralDevice,
};

// DEVPKEY_NAME
const DEVPKEY_NAME: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac),
    pid: 10,
};

// DEVPKEY_Device_FriendlyName
const DEVPKEY_DEVICE_FRIENDLY_NAME: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

// DEVPKEY_Device_BusReportedDeviceDesc: {540B947E-8B40-45BC-A8A2-6A0B894CBDA2}, 4
const DEVPKEY_BUS_REPORTED_DESC: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x540b947e_8b40_45bc_a8a2_6a0b894cbda2),
    pid: 4,
};

// DEVPKEY_Device_ContainerId: {8C7ED206-3F8A-4827-B3AB-AE9E1FAEFC6C}, 2
const DEVPKEY_CONTAINER_ID: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c),
    pid: 2,
};

struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end]).trim().to_string()
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn parse_tag_number(text: &str, prefix: &str) -> Option<i32> {
    let upper = text.to_ascii_uppercase();
    let idx = upper.find(prefix)?;
    let rest = &upper[idx + prefix.len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    if digits.is_empty() {
        None
    } else {
        i32::from_str_radix(&digits, 16).ok()
    }
}

fn detect_internal_or_virtual(
    instance_id: &str,
    path: &str,
    container_id: &str,
    manufacturer: &str,
    product: &str,
) -> bool {
    let cid_lower = container_id.to_ascii_lowercase();
    // Microsoft GUID_CONTAINER_COMPUTER: built-in motherboard/laptop keyboard, touchpad, RGB controller
    if cid_lower.contains("00000000-0000-0000-ffff-ffffffffffff") {
        return true;
    }
    let inst = instance_id.to_ascii_lowercase();
    let p = path.to_ascii_lowercase();
    let mfg = manufacturer.to_ascii_lowercase();
    let prod = product.to_ascii_lowercase();

    inst.contains("tencentmyappshidbus")
        || p.contains("tencentmyappshidbus")
        || inst.contains("elan")
        || inst.contains("synaptics")
        || inst.contains("acpi\\")
        || inst.contains("virtual")
        || inst.contains("vhid")
        || inst.contains("vmulti")
        || inst.contains("vigem")
        || prod.contains("virtual hid")
        || prod.contains("hidi2c")
        || (mfg.contains("ite tech") && prod.contains("ite device"))
}

fn detect_bluetooth_hid(instance_id: &str, path: &str) -> bool {
    let inst = instance_id.to_ascii_uppercase();
    let p = path.to_ascii_uppercase();
    inst.contains("BTHENUM")
        || inst.contains("BTHLE")
        || inst.contains("00001812")
        || inst.contains("00001124")
        || p.contains("00001812")
        || p.contains("00001124")
        || p.contains("BTHLE")
}

/// Enumerate all connected HID interfaces in 100% read-only metadata mode (`dwDesiredAccess = 0`, `FILE_SHARE_READ | FILE_SHARE_WRITE`).
/// Zero packets are sent to any device.
pub fn enumerate_hid_interfaces() -> Vec<HidInterfaceRecord> {
    let mut list = Vec::new();
    unsafe {
        let hid_guid = HidD_GetHidGuid();
        let Ok(hdev) = SetupDiGetClassDevsW(
            Some(&hid_guid),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        ) else {
            return list;
        };

        let mut index = 0u32;
        loop {
            let mut iface_data = SP_DEVICE_INTERFACE_DATA {
                cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInterfaces(hdev, None, &hid_guid, index, &mut iface_data).is_err() {
                break;
            }
            index += 1;

            let mut required_size = 0u32;
            let _ = SetupDiGetDeviceInterfaceDetailW(
                hdev,
                &iface_data,
                None,
                0,
                Some(&mut required_size),
                None,
            );
            if required_size < 6 {
                continue;
            }

            let mut buf = vec![0u8; required_size as usize];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            let mut devinfo = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };

            if SetupDiGetDeviceInterfaceDetailW(
                hdev,
                &iface_data,
                Some(detail),
                required_size,
                None,
                Some(&mut devinfo),
            )
            .is_err()
            {
                continue;
            }

            let path_ptr = std::ptr::addr_of!((*detail).DevicePath) as *const u16;
            let max_u16 = ((required_size as usize) - 4) / 2;
            let path_slice = std::slice::from_raw_parts(path_ptr, max_u16);
            let path_str = wide_to_string(path_slice);

            let mut inst_buf = [0u16; 512];
            let instance_id =
                if SetupDiGetDeviceInstanceIdW(hdev, &devinfo, Some(&mut inst_buf), None).is_ok() {
                    wide_to_string(&inst_buf)
                } else {
                    String::new()
                };

            let container_id =
                get_devprop_guid_string(hdev, &devinfo, &DEVPKEY_CONTAINER_ID).unwrap_or_default();
            let friendly_name = get_devprop_string(hdev, &devinfo, &DEVPKEY_DEVICE_FRIENDLY_NAME)
                .or_else(|| get_devprop_string(hdev, &devinfo, &DEVPKEY_NAME))
                .unwrap_or_default();
            let bus_reported_desc =
                get_devprop_string(hdev, &devinfo, &DEVPKEY_BUS_REPORTED_DESC).unwrap_or_default();

            let interface_num =
                parse_tag_number(&instance_id, "MI_").or_else(|| parse_tag_number(&path_str, "MI_"));
            let collection_num = parse_tag_number(&instance_id, "COL")
                .or_else(|| parse_tag_number(&path_str, "COL"));

            // Open with dwDesiredAccess = 0 (metadata query only) and FILE_SHARE_READ | FILE_SHARE_WRITE
            let handle = match CreateFileW(
                PCWSTR(path_ptr),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            ) {
                Ok(h) if h != INVALID_HANDLE_VALUE => h,
                _ => continue,
            };
            let _guard = HandleGuard(handle);

            let mut attrs = HIDD_ATTRIBUTES {
                Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32,
                ..Default::default()
            };
            let _ = HidD_GetAttributes(handle, &mut attrs);

            let mut prod_buf = [0u16; 256];
            let product = if HidD_GetProductString(
                handle,
                prod_buf.as_mut_ptr() as *mut _,
                (prod_buf.len() * 2) as u32,
            )
            .as_bool()
            {
                wide_to_string(&prod_buf)
            } else {
                String::new()
            };

            let mut mfg_buf = [0u16; 256];
            let manufacturer = if HidD_GetManufacturerString(
                handle,
                mfg_buf.as_mut_ptr() as *mut _,
                (mfg_buf.len() * 2) as u32,
            )
            .as_bool()
            {
                wide_to_string(&mfg_buf)
            } else {
                String::new()
            };

            let mut usage_page = 0u16;
            let mut usage = 0u16;
            let mut in_len = 0u16;
            let mut out_len = 0u16;
            let mut feat_len = 0u16;
            let mut feature_caps_summary = Vec::new();
            let mut input_caps_summary = Vec::new();

            let mut preparsed = PHIDP_PREPARSED_DATA::default();
            if HidD_GetPreparsedData(handle, &mut preparsed).as_bool() {
                let mut caps = HIDP_CAPS::default();
                if HidP_GetCaps(preparsed, &mut caps) == HIDP_STATUS_SUCCESS {
                    usage_page = caps.UsagePage;
                    usage = caps.Usage;
                    in_len = caps.InputReportByteLength;
                    out_len = caps.OutputReportByteLength;
                    feat_len = caps.FeatureReportByteLength;

                    if caps.NumberFeatureValueCaps > 0 {
                        let mut len = caps.NumberFeatureValueCaps;
                        let mut vcaps = vec![HIDP_VALUE_CAPS::default(); len as usize];
                        if HidP_GetValueCaps(HidP_Feature, vcaps.as_mut_ptr(), &mut len, preparsed)
                            == HIDP_STATUS_SUCCESS
                        {
                            for vc in &vcaps[..len as usize] {
                                let u = if vc.IsRange.as_bool() {
                                    vc.Anonymous.Range.UsageMin
                                } else {
                                    vc.Anonymous.NotRange.Usage
                                };
                                feature_caps_summary.push(format!(
                                    "RID=0x{:02X} UP=0x{:04X} U=0x{:04X}",
                                    vc.ReportID, vc.UsagePage, u
                                ));
                            }
                        }
                    }

                    if caps.NumberInputValueCaps > 0 {
                        let mut len = caps.NumberInputValueCaps;
                        let mut vcaps = vec![HIDP_VALUE_CAPS::default(); len as usize];
                        if HidP_GetValueCaps(HidP_Input, vcaps.as_mut_ptr(), &mut len, preparsed)
                            == HIDP_STATUS_SUCCESS
                        {
                            for vc in &vcaps[..len as usize] {
                                let u = if vc.IsRange.as_bool() {
                                    vc.Anonymous.Range.UsageMin
                                } else {
                                    vc.Anonymous.NotRange.Usage
                                };
                                if vc.UsagePage == 0x84
                                    || vc.UsagePage == 0x85
                                    || vc.UsagePage == 0x06
                                    || vc.UsagePage >= 0xFF00
                                {
                                    input_caps_summary.push(format!(
                                        "RID=0x{:02X} UP=0x{:04X} U=0x{:04X}",
                                        vc.ReportID, vc.UsagePage, u
                                    ));
                                }
                            }
                        }
                    }
                }
                let _ = HidD_FreePreparsedData(preparsed);
            }

            let is_bluetooth_hid = detect_bluetooth_hid(&instance_id, &path_str);
            let is_internal_or_virtual = detect_internal_or_virtual(
                &instance_id,
                &path_str,
                &container_id,
                &manufacturer,
                &product,
            );

            list.push(HidInterfaceRecord {
                path: path_str,
                instance_id,
                container_id,
                vid: attrs.VendorID,
                pid: attrs.ProductID,
                version: attrs.VersionNumber,
                interface_num,
                collection_num,
                manufacturer,
                product,
                bus_reported_desc,
                friendly_name,
                usage_page,
                usage,
                input_report_len: in_len,
                output_report_len: out_len,
                feature_report_len: feat_len,
                feature_caps_summary,
                input_caps_summary,
                is_bluetooth_hid,
                is_internal_or_virtual,
            });
        }

        let _ = SetupDiDestroyDeviceInfoList(hdev);
    }
    list
}

/// Attempt 100% read-only Standard HID Battery Feature Report query (`0x85`, `0x84`, or `0x06:0x20`).
/// Never writes or calls `HidD_SetFeature`.
pub fn try_read_standard_hid_battery(rec: &HidInterfaceRecord) -> Option<(u8, ChargeState)> {
    if rec.feature_report_len == 0 {
        return None;
    }
    // Quick pre-filter: check if feature_caps_summary advertised standard battery pages
    let has_std_batt_cap = rec.feature_caps_summary.iter().any(|s| {
        s.contains("UP=0x0085")
            || s.contains("UP=0x0084")
            || (s.contains("UP=0x0006") && s.contains("U=0x0020"))
    });
    if !has_std_batt_cap {
        return None;
    }

    unsafe {
        let wide_path = to_wide_null(&rec.path);
        let handle = CreateFileW(
            PCWSTR(wide_path.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .or_else(|_| {
            CreateFileW(
                PCWSTR(wide_path.as_ptr()),
                FILE_GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        })
        .ok()?;

        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let _guard = HandleGuard(handle);

        let mut preparsed = PHIDP_PREPARSED_DATA::default();
        if !HidD_GetPreparsedData(handle, &mut preparsed).as_bool() {
            return None;
        }

        let mut result = None;
        let mut caps = HIDP_CAPS::default();
        if HidP_GetCaps(preparsed, &mut caps) == HIDP_STATUS_SUCCESS
            && caps.NumberFeatureValueCaps > 0
            && caps.FeatureReportByteLength > 0
        {
            let mut len = caps.NumberFeatureValueCaps;
            let mut vcaps = vec![HIDP_VALUE_CAPS::default(); len as usize];
            if HidP_GetValueCaps(HidP_Feature, vcaps.as_mut_ptr(), &mut len, preparsed)
                == HIDP_STATUS_SUCCESS
            {
                let mut battery_pct: Option<u8> = None;
                let mut charging = ChargeState::Unknown;

                for vc in &vcaps[..len as usize] {
                    let usage = if vc.IsRange.as_bool() {
                        vc.Anonymous.Range.UsageMin
                    } else {
                        vc.Anonymous.NotRange.Usage
                    };
                    let is_level = (vc.UsagePage == 0x85 && (usage == 0x66 || usage == 0x65))
                        || (vc.UsagePage == 0x84 && (usage == 0x66 || usage == 0x65))
                        || (vc.UsagePage == 0x06 && usage == 0x20);
                    let is_charging_flag = vc.UsagePage == 0x85 && usage == 0x44;

                    if !is_level && !is_charging_flag {
                        continue;
                    }

                    let mut report = vec![0u8; caps.FeatureReportByteLength as usize];
                    report[0] = vc.ReportID;
                    if !HidD_GetFeature(
                        handle,
                        report.as_mut_ptr() as *mut _,
                        report.len() as u32,
                    )
                    .as_bool()
                    {
                        continue;
                    }

                    let mut raw_val = 0u32;
                    if HidP_GetUsageValue(
                        HidP_Feature,
                        vc.UsagePage,
                        vc.LinkCollection,
                        usage,
                        &mut raw_val,
                        preparsed,
                        &report,
                    ) == HIDP_STATUS_SUCCESS
                    {
                        if is_level {
                            let max_v = if vc.LogicalMax > vc.LogicalMin && vc.LogicalMax > 0 {
                                (vc.LogicalMax - vc.LogicalMin) as u32
                            } else {
                                100
                            };
                            let adj = raw_val.saturating_sub(vc.LogicalMin.max(0) as u32);
                            let pct = ((adj * 100) / max_v.max(1)).min(100) as u8;
                            battery_pct = Some(pct);
                        } else if is_charging_flag {
                            charging = if raw_val != 0 {
                                ChargeState::Charging
                            } else {
                                ChargeState::Discharging
                            };
                        }
                    }
                }

                if let Some(pct) = battery_pct {
                    result = Some((pct, charging));
                }
            }
        }

        let _ = HidD_FreePreparsedData(preparsed);
        result
    }
}

/// Extensible Vendor HID Protocol Layer (`VendorHidProvider`)
/// Strict safety contract:
/// 1. Only runs on interfaces explicitly matching an `enabled: true` rule in `protocols.json`.
/// 2. Always opens with `FILE_SHARE_READ | FILE_SHARE_WRITE` so vendor drivers / WebHID never lose access.
/// 3. Short-lived RAII handles closed immediately after millisecond-level transaction.
pub struct VendorHidProvider;

impl VendorHidProvider {
    pub fn find_matching_rule<'a>(
        rec: &HidInterfaceRecord,
        rules: &'a [VendorProtocolRule],
    ) -> Option<&'a VendorProtocolRule> {
        rules.iter().find(|r| {
            if !r.enabled {
                return false;
            }
            if r.vid_u16() != Some(rec.vid) || r.pid_u16() != Some(rec.pid) {
                return false;
            }
            if r.usage_page_u16() != Some(rec.usage_page) {
                return false;
            }
            if let Some(expected_usage) = r.usage_u16() {
                if expected_usage != rec.usage {
                    return false;
                }
            }
            if let Some(expected_iface) = r.interface {
                if rec.interface_num != Some(expected_iface) {
                    return false;
                }
            }
            if let Some(prod_sub) = r.product_contains.as_deref() {
                if !prod_sub.is_empty() {
                    let sub_lower = prod_sub.to_ascii_lowercase();
                    let matched = rec.product.to_ascii_lowercase().contains(&sub_lower)
                        || rec
                            .bus_reported_desc
                            .to_ascii_lowercase()
                            .contains(&sub_lower);
                    if !matched {
                        return false;
                    }
                }
            }
            true
        })
    }

    pub fn execute_rule(
        rec: &HidInterfaceRecord,
        rule: &VendorProtocolRule,
    ) -> Option<ParsedVendorReply> {
        match rule.method.trim().to_ascii_lowercase().as_str() {
            "get_feature" => Self::exec_get_feature(rec, rule),
            "set_get_feature" => Self::exec_set_get_feature(rec, rule),
            "write_read" => Self::exec_write_read(rec, rule, false),
            "set_feature_read_input" => Self::exec_write_read(rec, rule, true),
            _ => None,
        }
    }

    fn exec_get_feature(
        rec: &HidInterfaceRecord,
        rule: &VendorProtocolRule,
    ) -> Option<ParsedVendorReply> {
        let feat_len = (rec.feature_report_len as usize).max(rule.frame_length);
        if feat_len == 0 {
            return None;
        }
        unsafe {
            let wide_path = to_wide_null(&rec.path);
            let handle = CreateFileW(
                PCWSTR(wide_path.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
            .ok()?;
            if handle == INVALID_HANDLE_VALUE {
                return None;
            }
            let _guard = HandleGuard(handle);

            let mut resp = vec![0u8; feat_len];
            resp[0] = rule.report_id_u8();
            if !HidD_GetFeature(handle, resp.as_mut_ptr() as *mut _, resp.len() as u32).as_bool() {
                return None;
            }
            rule.parse_response(&resp, &[])
        }
    }

    fn exec_set_get_feature(
        rec: &HidInterfaceRecord,
        rule: &VendorProtocolRule,
    ) -> Option<ParsedVendorReply> {
        let feat_len = (rec.feature_report_len as usize).max(rule.frame_length);
        if feat_len == 0 {
            return None;
        }
        unsafe {
            let wide_path = to_wide_null(&rec.path);
            // Prefer access = 0 so Windows never locks input/output pipes; fallback to Read|Write only if needed
            let handle = CreateFileW(
                PCWSTR(wide_path.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
            .or_else(|_| {
                CreateFileW(
                    PCWSTR(wide_path.as_ptr()),
                    (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            })
            .ok()?;
            if handle == INVALID_HANDLE_VALUE {
                return None;
            }
            let _guard = HandleGuard(handle);

            let req = rule.build_request_buffer(feat_len);
            let attempts = rule.retries.clamp(1, 5);
            let mut sleeping_candidate: Option<ParsedVendorReply> = None;

            for attempt in 0..attempts {
                let mut send_buf = req.clone();
                if !HidD_SetFeature(
                    handle,
                    send_buf.as_mut_ptr() as *mut _,
                    send_buf.len() as u32,
                )
                .as_bool()
                {
                    if attempt + 1 < attempts {
                        Sleep(rule.delay_ms.min(200));
                    }
                    continue;
                }

                if rule.delay_ms > 0 {
                    Sleep(rule.delay_ms.min(300));
                }

                let mut resp = vec![0u8; feat_len];
                resp[0] = rule.report_id_u8();
                if !HidD_GetFeature(handle, resp.as_mut_ptr() as *mut _, resp.len() as u32)
                    .as_bool()
                {
                    continue;
                }

                if let Some(parsed) = rule.parse_response(&resp, &req) {
                    if !parsed.is_sleeping {
                        return Some(parsed);
                    }
                    sleeping_candidate = Some(parsed);
                }

                if attempt + 1 < attempts {
                    Sleep(60);
                }
            }

            sleeping_candidate.or(Some(ParsedVendorReply {
                battery: None,
                charge_state: ChargeState::Unknown,
                is_sleeping: true,
                connection_override: None,
                model_name_override: None,
            }))
        }
    }

    fn exec_write_read(
        rec: &HidInterfaceRecord,
        rule: &VendorProtocolRule,
        use_set_feature: bool,
    ) -> Option<ParsedVendorReply> {
        let out_caps_len = if use_set_feature {
            rec.feature_report_len as usize
        } else {
            rec.output_report_len as usize
        };
        let in_caps_len = rec.input_report_len as usize;
        if out_caps_len == 0 || in_caps_len == 0 {
            return None;
        }

        unsafe {
            let wide_path = to_wide_null(&rec.path);
            let handle = CreateFileW(
                PCWSTR(wide_path.as_ptr()),
                (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
            .ok()?;
            if handle == INVALID_HANDLE_VALUE {
                return None;
            }
            let _file_guard = HandleGuard(handle);

            let req = rule.build_request_buffer(out_caps_len);
            let attempts = rule.retries.clamp(1, 3);

            for _attempt in 0..attempts {
                if use_set_feature {
                    let mut send_buf = req.clone();
                    if !HidD_SetFeature(
                        handle,
                        send_buf.as_mut_ptr() as *mut _,
                        send_buf.len() as u32,
                    )
                    .as_bool()
                    {
                        continue;
                    }
                } else if !overlapped_write(handle, &req, 250) {
                    continue;
                }

                if rule.delay_ms > 0 {
                    Sleep(rule.delay_ms.min(100));
                }

                // Read up to 4 frames within timeout budget
                for _ in 0..4 {
                    let Some(resp) = overlapped_read(handle, in_caps_len, rule.timeout_ms.clamp(80, 1500))
                    else {
                        break;
                    };
                    if let Some(parsed) = rule.parse_response(&resp, &req) {
                        return Some(parsed);
                    }
                }
            }

            // Timeout or silent receiver means wireless keyboard/mouse behind the 2.4G dongle is asleep
            Some(ParsedVendorReply {
                battery: None,
                charge_state: ChargeState::Unknown,
                is_sleeping: true,
                connection_override: None,
                model_name_override: None,
            })
        }
    }
}

unsafe fn overlapped_write(handle: HANDLE, data: &[u8], timeout_ms: u32) -> bool {
    let Ok(ev) = CreateEventW(None, true, false, PCWSTR::null()) else {
        return false;
    };
    let _ev_guard = HandleGuard(ev);

    let mut ov = OVERLAPPED {
        hEvent: ev,
        ..Default::default()
    };
    let mut written = 0u32;
    let res = WriteFile(handle, Some(data), Some(&mut written), Some(&mut ov));
    if res.is_err() {
        if GetLastError() != ERROR_IO_PENDING {
            return false;
        }
        if WaitForSingleObject(ev, timeout_ms) != WAIT_OBJECT_0 {
            let _ = CancelIoEx(handle, Some(&ov));
            let _ = GetOverlappedResult(handle, &ov, &mut written, true);
            return false;
        }
        if GetOverlappedResult(handle, &ov, &mut written, false).is_err() {
            return false;
        }
    }
    written as usize == data.len()
}

unsafe fn overlapped_read(handle: HANDLE, buf_len: usize, timeout_ms: u32) -> Option<Vec<u8>> {
    let ev = CreateEventW(None, true, false, PCWSTR::null()).ok()?;
    let _ev_guard = HandleGuard(ev);

    let mut buf = vec![0u8; buf_len];
    let mut ov = OVERLAPPED {
        hEvent: ev,
        ..Default::default()
    };
    let mut read_bytes = 0u32;
    let res = ReadFile(handle, Some(&mut buf), Some(&mut read_bytes), Some(&mut ov));
    if res.is_err() {
        if GetLastError() != ERROR_IO_PENDING {
            return None;
        }
        if WaitForSingleObject(ev, timeout_ms) != WAIT_OBJECT_0 {
            // Cancel pending IRP and wait for kernel completion before dropping stack/heap buffer!
            let _ = CancelIoEx(handle, Some(&ov));
            let _ = GetOverlappedResult(handle, &ov, &mut read_bytes, true);
            return None;
        }
        if GetOverlappedResult(handle, &ov, &mut read_bytes, false).is_err() {
            return None;
        }
    }
    buf.truncate(read_bytes as usize);
    if buf.is_empty() {
        None
    } else {
        Some(buf)
    }
}

fn infer_usb_device_kind(records: &[&HidInterfaceRecord], name: &str) -> DeviceKind {
    let lower = name.to_ascii_lowercase();
    if lower.contains("headset")
        || lower.contains("headphone")
        || lower.contains("earphone")
        || lower.contains("audio")
        || lower.contains("7.1")
        || lower.contains("ikf")
        || lower.contains("barracuda")
        || lower.contains("arctis")
        || lower.contains("耳机")
    {
        return DeviceKind::Headset;
    }
    if lower.contains("mouse") || lower.contains("鼠标") {
        return DeviceKind::Mouse;
    }
    if lower.contains("keyboard") || lower.contains("键盘") {
        return DeviceKind::Keyboard;
    }

    // Check primary MI_00 boot interface first (critical for composite gaming mice/keyboards!)
    for r in records {
        if r.interface_num == Some(0) || r.interface_num.is_none() {
            if r.usage_page == 0x0001 && r.usage == 0x0002 {
                return DeviceKind::Mouse;
            }
            if r.usage_page == 0x0001 && r.usage == 0x0006 {
                return DeviceKind::Keyboard;
            }
        }
    }

    for r in records {
        if r.usage_page == 0x000B {
            return DeviceKind::Headset;
        }
        if r.usage_page == 0x0001 && (r.usage == 0x0004 || r.usage == 0x0005) {
            return DeviceKind::Gamepad;
        }
        if r.usage_page == 0x0001 && r.usage == 0x0002 {
            return DeviceKind::Mouse;
        }
        if r.usage_page == 0x0001 && r.usage == 0x0006 {
            return DeviceKind::Keyboard;
        }
    }

    // Composite USB Audio headsets expose UAC audio on MI_00..MI_02 and HID Consumer Control (0x000C) on MI_01+ without Mouse/Keyboard
    if records
        .iter()
        .any(|r| r.usage_page == 0x000C && r.interface_num.unwrap_or(0) >= 1)
    {
        return DeviceKind::Headset;
    }

    DeviceKind::Other
}

fn infer_usb_connection_mode(records: &[&HidInterfaceRecord], name: &str) -> ConnectionMode {
    let mut combined = name.to_ascii_lowercase();
    for r in records {
        combined.push(' ');
        combined.push_str(&r.product.to_ascii_lowercase());
        combined.push(' ');
        combined.push_str(&r.bus_reported_desc.to_ascii_lowercase());
    }

    // Also match well-known 2.4G USB Audio headset dongles whose USB ProductString omits "2.4G"/"Receiver"
    if combined.contains("2.4g")
        || combined.contains("receiver")
        || combined.contains("dongle")
        || combined.contains("wireless")
        || combined.contains("adapter")
        || combined.contains("接收器")
        || combined.contains("ikf-v11")
        || combined.contains("ikf-v")
        || combined.contains("barracuda x")
        || combined.contains("g733")
        || combined.contains("g435")
        || combined.contains("g535")
    {
        ConnectionMode::Wireless24G
    } else {
        ConnectionMode::Wired
    }
}

/// Scan all USB / 2.4G / Wired HID external peripherals, trying:
/// 1) Read-only Standard HID Battery (`0x84` / `0x85` / `0x06:0x20`)
/// 2) Matched & explicitly enabled `VendorProtocolRule` from `protocols.json`
/// 3) Wired / Unconfigured external peripheral connection presence (zero blind writes!)
pub fn scan_usb_hid_peripherals(
    all_records: &[HidInterfaceRecord],
    config: &AppConfig,
) -> Vec<PeripheralDevice> {
    // Group external non-Bluetooth HID interfaces by physical device ContainerId (or VID:PID fallback)
    let mut groups: HashMap<String, Vec<&HidInterfaceRecord>> = HashMap::new();

    for rec in all_records {
        if rec.is_bluetooth_hid || rec.is_internal_or_virtual {
            continue;
        }
        let group_key = if !rec.container_id.is_empty() {
            format!("usb:{:04X}:{:04X}:{}", rec.vid, rec.pid, rec.container_id)
        } else {
            format!("usb:{:04X}:{:04X}", rec.vid, rec.pid)
        };
        groups.entry(group_key).or_default().push(rec);
    }

    let mut devices = Vec::new();

    for (group_key, recs) in groups {
        // Ignore pure non-input USB HID devices unless they expose mouse/keyboard/gamepad/headset/consumer or match a rule
        let has_peripheral_usage = recs.iter().any(|r| {
            (r.usage_page == 0x0001 && matches!(r.usage, 0x0002 | 0x0004 | 0x0005 | 0x0006))
                || r.usage_page == 0x000B
                || r.usage_page == 0x000C
                || VendorHidProvider::find_matching_rule(r, &config.rules).is_some()
        });
        if !has_peripheral_usage {
            continue;
        }

        let vid = recs[0].vid;
        let pid = recs[0].pid;
        let base_name = recs
            .iter()
            .map(|r| r.best_name())
            .find(|n| !n.starts_with("HID 设备"))
            .unwrap_or_else(|| recs[0].best_name());

        let mut final_name = base_name.clone();
        let mut kind = infer_usb_device_kind(&recs, &base_name);
        let mut connection = infer_usb_connection_mode(&recs, &base_name);
        let mut battery: Option<u8> = None;
        let mut charge_state = ChargeState::Unknown;
        let mut online_state = OnlineState::ConnectedNoTelemetry;
        let mut source = "USB / HID 在线检测".to_string();

        // Step 1: Try read-only Standard HID Battery (0x84 / 0x85 / 0x06:0x20)
        for r in &recs {
            if let Some((pct, chg)) = try_read_standard_hid_battery(r) {
                battery = Some(pct);
                charge_state = chg;
                online_state = OnlineState::Online;
                source = "Standard HID Battery".to_string();
                break;
            }
        }

        // Step 2: If no standard HID battery, try matched & enabled VendorHidProvider rule
        if battery.is_none() {
            for r in &recs {
                if let Some(rule) = VendorHidProvider::find_matching_rule(r, &config.rules) {
                    if let Some(k) = rule.device_kind() {
                        kind = k;
                    }
                    if let Some(conn_hint) = rule.connection_hint_mode() {
                        connection = conn_hint;
                    }
                    if let Some(disp) = rule.display_name.as_deref() {
                        if !disp.trim().is_empty() {
                            final_name = disp.trim().to_string();
                        }
                    }

                    source = format!("VendorRule: {}", rule.name);
                    if let Some(reply) = VendorHidProvider::execute_rule(r, rule) {
                        if let Some(model_name) = reply.model_name_override {
                            final_name = model_name;
                        }
                        if let Some(conn_ov) = reply.connection_override {
                            connection = conn_ov;
                        }
                        if reply.is_sleeping {
                            online_state = OnlineState::Sleeping;
                        } else if let Some(pct) = reply.battery {
                            battery = Some(pct);
                            charge_state = reply.charge_state;
                            online_state = OnlineState::Online;
                        }
                    }
                    break;
                }
            }
        }

        let has_vendor_hid = recs.iter().any(|r| r.usage_page >= 0xFF00);

        devices.push(PeripheralDevice {
            key: group_key,
            default_name: final_name.clone(),
            name: final_name,
            vid,
            pid,
            kind,
            connection,
            battery,
            charge_state,
            online_state,
            source,
            has_vendor_hid,
        });
    }

    // Sort consistently: Mice -> Keyboards -> Headsets -> Others, then by VID:PID
    devices.sort_by_key(|d| {
        let k_order = match d.kind {
            DeviceKind::Mouse => 0,
            DeviceKind::Keyboard => 1,
            DeviceKind::Headset => 2,
            DeviceKind::Gamepad => 3,
            DeviceKind::Other => 4,
        };
        (k_order, d.vid, d.pid, d.name.clone())
    });

    devices
}
