use std::collections::HashMap;

use windows::core::{GUID, PCWSTR};
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristicUuids, GattCommunicationStatus, GattServiceUuids,
};
use windows::Devices::Bluetooth::{BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice};
use windows::Storage::Streams::DataReader;
use windows::Win32::Devices::Bluetooth::{
    BluetoothFindDeviceClose, BluetoothFindFirstDevice, BluetoothFindNextDevice,
    BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS,
};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDeviceInstanceIdW, SetupDiGetDevicePropertyW, DIGCF_ALLCLASSES, DIGCF_PRESENT,
    SP_DEVINFO_DATA,
};
use windows::Win32::Devices::Properties::{
    DEVPROPKEY, DEVPROPTYPE, DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_BYTE, DEVPROP_TYPE_GUID,
    DEVPROP_TYPE_STRING,
};
use windows::Win32::Foundation::HANDLE;

use crate::models::{
    is_generic_windows_hid_name, ChargeState, ConnectionMode, DeviceKind, OnlineState,
    PeripheralDevice,
};

// DEVPKEY_Device_BatteryLevel: {104EA319-6EE2-4701-BD47-8DDBF425BBE5}, 2
const DEVPKEY_DEVICE_BATTERY_LEVEL: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5),
    pid: 2,
};

// DEVPKEY_NAME: {B725F130-47EF-101A-A5F1-02608C9EEBAC}, 10
const DEVPKEY_NAME: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac),
    pid: 10,
};

// DEVPKEY_Device_FriendlyName: {A45C254E-DF1C-4EFD-8020-67D146A850E0}, 14
const DEVPKEY_DEVICE_FRIENDLY_NAME: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

// DEVPKEY_Device_Class: {A45C254E-DF1C-4EFD-8020-67D146A850E0}, 9
const DEVPKEY_DEVICE_CLASS: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 9,
};

// DEVPKEY_Device_ContainerId: {8C7ED206-3F8A-4827-B3AB-AE9E1FAEFC6C}, 2
const DEVPKEY_DEVICE_CONTAINER_ID: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c),
    pid: 2,
};

// DEVPKEY_Device_IsConnected: {83DA6326-97A6-4088-9453-A1923F573B29}, 15
const DEVPKEY_DEVICE_IS_CONNECTED: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x83da6326_97a6_4088_9453_a1923f573b29),
    pid: 15,
};

#[derive(Debug, Clone)]
pub struct BtDiagEntry {
    pub name: String,
    pub instance_id: String,
    pub container_id: String,
    pub connected: Option<bool>,
    pub battery: Option<u8>,
}

#[derive(Default)]
struct BtGroup {
    container_id: String,
    mac_addr: Option<u64>,
    names: Vec<String>,
    classes: Vec<String>,
    battery: Option<u8>,
    is_connected: Option<bool>,
    has_peripheral_profile: bool,
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end]).trim().to_string()
}

pub unsafe fn get_devprop_string(
    hdev: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    devinfo: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
) -> Option<String> {
    let mut prop_type = DEVPROPTYPE::default();
    let mut req_size = 0u32;
    let _ = SetupDiGetDevicePropertyW(
        hdev,
        devinfo,
        key,
        &mut prop_type,
        None,
        Some(&mut req_size),
        0,
    );
    if req_size < 2 {
        return None;
    }
    let mut buf = vec![0u8; req_size as usize];
    if SetupDiGetDevicePropertyW(
        hdev,
        devinfo,
        key,
        &mut prop_type,
        Some(&mut buf),
        Some(&mut req_size),
        0,
    )
    .is_ok()
        && prop_type == DEVPROP_TYPE_STRING
    {
        let u16_slice =
            std::slice::from_raw_parts(buf.as_ptr() as *const u16, (req_size as usize) / 2);
        let s = wide_to_string(u16_slice);
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

pub unsafe fn get_devprop_byte(
    hdev: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    devinfo: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
) -> Option<u8> {
    let mut prop_type = DEVPROPTYPE::default();
    let mut buf = [0u8; 4];
    let mut req_size = 0u32;
    if SetupDiGetDevicePropertyW(
        hdev,
        devinfo,
        key,
        &mut prop_type,
        Some(&mut buf),
        Some(&mut req_size),
        0,
    )
    .is_ok()
        && prop_type == DEVPROP_TYPE_BYTE
        && req_size >= 1
    {
        Some(buf[0])
    } else {
        None
    }
}

pub unsafe fn get_devprop_bool(
    hdev: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    devinfo: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
) -> Option<bool> {
    let mut prop_type = DEVPROPTYPE::default();
    let mut buf = [0u8; 4];
    let mut req_size = 0u32;
    if SetupDiGetDevicePropertyW(
        hdev,
        devinfo,
        key,
        &mut prop_type,
        Some(&mut buf),
        Some(&mut req_size),
        0,
    )
    .is_ok()
        && prop_type == DEVPROP_TYPE_BOOLEAN
        && req_size >= 1
    {
        Some(buf[0] != 0)
    } else {
        None
    }
}

pub unsafe fn get_devprop_guid_string(
    hdev: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    devinfo: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
) -> Option<String> {
    let mut prop_type = DEVPROPTYPE::default();
    let mut buf = [0u8; 16];
    let mut req_size = 0u32;
    if SetupDiGetDevicePropertyW(
        hdev,
        devinfo,
        key,
        &mut prop_type,
        Some(&mut buf),
        Some(&mut req_size),
        0,
    )
    .is_ok()
        && prop_type == DEVPROP_TYPE_GUID
        && req_size == 16
    {
        let g: GUID = std::ptr::read_unaligned(buf.as_ptr() as *const GUID);
        if g == GUID::zeroed() {
            return None;
        }
        Some(format!("{g:?}"))
    } else {
        None
    }
}

/// Extract 12-hex Bluetooth MAC address from PnP InstanceId such as:
/// `BTHLE\Dev_c45d83a1b2c3\...` or `BTHENUM\Dev_C45D83A1B2C3\...` or `_C45D83A1B2C3`
fn extract_bt_mac_from_instance(instance_id: &str) -> Option<u64> {
    let upper = instance_id.to_ascii_uppercase();
    if let Some(idx) = upper.find("DEV_") {
        let rest = &upper[idx + 4..];
        if rest.len() >= 12 && rest[..12].chars().all(|c| c.is_ascii_hexdigit()) {
            return u64::from_str_radix(&rest[..12], 16).ok();
        }
    }
    for part in upper.split(|c: char| !c.is_ascii_hexdigit()) {
        if part.len() == 12 && part != "000000000000" {
            // Avoid matching 12-hex parts of standard 128-bit Bluetooth base UUID 00001000800000805F9B34FB
            if part != "00805F9B34FB" {
                return u64::from_str_radix(part, 16).ok();
            }
        }
    }
    None
}

fn is_local_system_guid(cid: &str) -> bool {
    let lower = cid.to_ascii_lowercase();
    lower.contains("00000000-0000-0000-ffff-ffffffffffff")
}

/// Query Classic Bluetooth remembered/connected map via Win32 BluetoothFindFirstDevice
fn query_classic_bt_status() -> HashMap<u64, (String, bool)> {
    let mut map = HashMap::new();
    unsafe {
        let params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
            dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
            fReturnAuthenticated: true.into(),
            fReturnRemembered: true.into(),
            fReturnUnknown: false.into(),
            fReturnConnected: true.into(),
            fIssueInquiry: false.into(),
            cTimeoutMultiplier: 0,
            hRadio: HANDLE::default(),
        };
        let mut info = BLUETOOTH_DEVICE_INFO {
            dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
            ..Default::default()
        };
        if let Ok(hfind) = BluetoothFindFirstDevice(&params, &mut info) {
            loop {
                let addr = info.Address.Anonymous.ullLong & 0x0000_FFFF_FFFF_FFFF;
                let name = wide_to_string(&info.szName);
                let connected = info.fConnected.as_bool();
                if addr != 0 {
                    map.insert(addr, (name, connected));
                }
                info = BLUETOOTH_DEVICE_INFO {
                    dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
                    ..Default::default()
                };
                if BluetoothFindNextDevice(hfind, &mut info).is_err() {
                    break;
                }
            }
            let _ = BluetoothFindDeviceClose(hfind);
        }
    }
    map
}

/// Query WinRT BLE connection state, GATT 0x180F Battery Level, and BLE device name
fn query_ble_gatt_battery(bt_addr: u64, need_battery: bool) -> (Option<bool>, Option<u8>, Option<String>) {
    let Ok(async_op) = BluetoothLEDevice::FromBluetoothAddressAsync(bt_addr) else {
        return (None, None, None);
    };
    let Ok(ble_dev) = async_op.get() else {
        return (None, None, None);
    };
    let is_connected = ble_dev
        .ConnectionStatus()
        .map(|s| s == BluetoothConnectionStatus::Connected)
        .ok();
    let ble_name = ble_dev
        .Name()
        .ok()
        .map(|s| s.to_string().trim().to_string())
        .filter(|s| !s.is_empty());

    if !need_battery || is_connected != Some(true) {
        return (is_connected, None, ble_name);
    }

    let Ok(batt_service_uuid) = GattServiceUuids::Battery() else {
        return (is_connected, None, ble_name);
    };
    let Ok(svc_op) =
        ble_dev.GetGattServicesForUuidWithCacheModeAsync(batt_service_uuid, BluetoothCacheMode::Cached)
    else {
        return (is_connected, None, ble_name);
    };
    let Ok(svc_res) = svc_op.get() else {
        return (is_connected, None, ble_name);
    };
    if svc_res.Status().ok() != Some(GattCommunicationStatus::Success) {
        return (is_connected, None, ble_name);
    }
    let Ok(services) = svc_res.Services() else {
        return (is_connected, None, ble_name);
    };
    if services.Size().unwrap_or(0) == 0 {
        return (is_connected, None, ble_name);
    }
    let Ok(service) = services.GetAt(0) else {
        return (is_connected, None, ble_name);
    };
    let Ok(batt_char_uuid) = GattCharacteristicUuids::BatteryLevel() else {
        return (is_connected, None, ble_name);
    };
    let Ok(char_op) = service
        .GetCharacteristicsForUuidWithCacheModeAsync(batt_char_uuid, BluetoothCacheMode::Cached)
    else {
        return (is_connected, None, ble_name);
    };
    let Ok(char_res) = char_op.get() else {
        return (is_connected, None, ble_name);
    };
    let Ok(chars) = char_res.Characteristics() else {
        return (is_connected, None, ble_name);
    };
    if chars.Size().unwrap_or(0) == 0 {
        return (is_connected, None, ble_name);
    }
    let Ok(ch) = chars.GetAt(0) else {
        return (is_connected, None, ble_name);
    };

    // Try cached value first; if connected and cache empty, allow single uncached read
    for mode in [BluetoothCacheMode::Cached, BluetoothCacheMode::Uncached] {
        if mode == BluetoothCacheMode::Uncached && is_connected != Some(true) {
            break;
        }
        if let Ok(read_op) = ch.ReadValueWithCacheModeAsync(mode) {
            if let Ok(read_res) = read_op.get() {
                if read_res.Status().ok() == Some(GattCommunicationStatus::Success) {
                    if let Ok(buf) = read_res.Value() {
                        if let Ok(reader) = DataReader::FromBuffer(&buf) {
                            if let Ok(pct) = reader.ReadByte() {
                                if pct <= 100 {
                                    return (is_connected, Some(pct), ble_name);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    (is_connected, None, ble_name)
}

fn infer_bt_device_kind(name: &str, classes: &[String]) -> DeviceKind {
    for c in classes {
        let cl = c.to_ascii_lowercase();
        if cl == "mouse" {
            return DeviceKind::Mouse;
        }
        if cl == "keyboard" {
            return DeviceKind::Keyboard;
        }
        if cl == "media" || cl == "audioendpoint" {
            return DeviceKind::Headset;
        }
    }
    let lower = name.to_ascii_lowercase();
    if lower.contains("mouse")
        || lower.contains("鼠标")
        || lower.contains("a7")
        || lower.contains("l7")
        || lower.contains("m7")
        || lower.contains("k7")
        || lower.contains("g3")
        || lower.contains("v9")
    {
        DeviceKind::Mouse
    } else if lower.contains("key")
        || lower.contains("键盘")
        || lower.contains("kbd")
        || lower.contains("f75")
        || lower.contains("f87")
        || lower.contains("f99")
        || lower.contains("g75")
        || lower.contains("g87")
        || lower.contains("k99")
    {
        DeviceKind::Keyboard
    } else if lower.contains("airpods")
        || lower.contains("buds")
        || lower.contains("headset")
        || lower.contains("headphone")
        || lower.contains("audio")
        || lower.contains("耳机")
    {
        DeviceKind::Headset
    } else if lower.contains("controller") || lower.contains("xbox") || lower.contains("gamepad") {
        DeviceKind::Gamepad
    } else {
        DeviceKind::Other
    }
}

pub fn scan_bluetooth_devices() -> (Vec<PeripheralDevice>, Vec<BtDiagEntry>) {
    let mut groups: HashMap<String, BtGroup> = HashMap::new();
    let mut diag_entries = Vec::new();
    let classic_map = query_classic_bt_status();

    unsafe {
        let Ok(hdev) = SetupDiGetClassDevsW(None, PCWSTR::null(), None, DIGCF_ALLCLASSES | DIGCF_PRESENT)
        else {
            return (Vec::new(), diag_entries);
        };

        let mut index = 0u32;
        loop {
            let mut devinfo = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInfo(hdev, index, &mut devinfo).is_err() {
                break;
            }
            index += 1;

            let mut inst_buf = [0u16; 512];
            if SetupDiGetDeviceInstanceIdW(hdev, &devinfo, Some(&mut inst_buf), None).is_err() {
                continue;
            }
            let inst = wide_to_string(&inst_buf);
            let upper = inst.to_ascii_uppercase();

            let is_bt_node = upper.starts_with("BTHENUM\\")
                || upper.starts_with("BTHLE\\")
                || upper.starts_with("BTHLEDEVICE\\")
                || (upper.starts_with("HID\\")
                    && (upper.contains("00001812")
                        || upper.contains("00001124")
                        || upper.contains("BTH")));

            if !is_bt_node {
                continue;
            }

            // Exclude built-in Windows Bluetooth service/enumerator pseudo-nodes
            if upper.starts_with("BTHENUM\\{") && !upper.contains("_VID") && !upper.contains("DEV_") && extract_bt_mac_from_instance(&upper).is_none() {
                continue;
            }

            let Some(container_id) = get_devprop_guid_string(hdev, &devinfo, &DEVPKEY_DEVICE_CONTAINER_ID)
            else {
                continue;
            };
            if is_local_system_guid(&container_id) {
                continue;
            }

            let friendly = get_devprop_string(hdev, &devinfo, &DEVPKEY_DEVICE_FRIENDLY_NAME)
                .or_else(|| get_devprop_string(hdev, &devinfo, &DEVPKEY_NAME))
                .unwrap_or_default();
            let class_name = get_devprop_string(hdev, &devinfo, &DEVPKEY_DEVICE_CLASS).unwrap_or_default();
            let batt = get_devprop_byte(hdev, &devinfo, &DEVPKEY_DEVICE_BATTERY_LEVEL)
                .filter(|&b| b <= 100);
            let is_conn = get_devprop_bool(hdev, &devinfo, &DEVPKEY_DEVICE_IS_CONNECTED);
            let mac = extract_bt_mac_from_instance(&upper);

            if batt.is_some() || upper.starts_with("BTHLE\\DEV_") || upper.starts_with("BTHENUM\\DEV_") {
                diag_entries.push(BtDiagEntry {
                    name: friendly.clone(),
                    instance_id: inst.clone(),
                    container_id: container_id.clone(),
                    connected: is_conn,
                    battery: batt,
                });
            }

            let group = groups.entry(container_id.clone()).or_insert_with(|| BtGroup {
                container_id,
                ..Default::default()
            });

            if group.mac_addr.is_none() && mac.is_some() {
                group.mac_addr = mac;
            }
            if !friendly.is_empty() {
                group.names.push(friendly);
            }
            if !class_name.is_empty() {
                group.classes.push(class_name.clone());
            }
            if let Some(b) = batt {
                group.battery = Some(b);
            }
            if let Some(c) = is_conn {
                group.is_connected = Some(group.is_connected.unwrap_or(false) || c);
            }
            // Only mark genuine peripheral profiles (HID Mouse/Keyboard/Gamepad, or Bluetooth Audio A2DP/HFP Headset)
            // Exclude bare phone/IoT BLE GATT service nodes (such as 0x180A Device Information Service without HID or Audio)
            if upper.starts_with("HID\\")
                || upper.contains("00001812")
                || upper.contains("00001124")
                || upper.contains("0000111E")
                || upper.contains("0000110B")
                || upper.contains("BTHHFPAUDIO")
                || matches!(
                    class_name.to_ascii_lowercase().as_str(),
                    "mouse" | "keyboard" | "hidclass" | "audioendpoint" | "media"
                )
            {
                group.has_peripheral_profile = true;
            }
        }

        let _ = SetupDiDestroyDeviceInfoList(hdev);
    }

    let mut devices = Vec::new();
    for (_cid, mut grp) in groups {
        if !grp.has_peripheral_profile {
            continue;
        }

        // Cross-check Classic Bluetooth & WinRT BLE GATT 0x180F
        if let Some(mac) = grp.mac_addr {
            if let Some((classic_name, classic_conn)) = classic_map.get(&mac) {
                if !classic_name.is_empty() {
                    grp.names.insert(0, classic_name.clone());
                }
                if *classic_conn {
                    grp.is_connected = Some(true);
                } else if grp.is_connected.is_none() {
                    grp.is_connected = Some(false);
                }
            }
            if grp.is_connected != Some(false) || grp.names.is_empty() {
                let (ble_conn, ble_batt, ble_name) =
                    query_ble_gatt_battery(mac, grp.battery.is_none());
                if let Some(bn) = ble_name {
                    grp.names.insert(0, bn);
                }
                if let Some(c) = ble_conn {
                    grp.is_connected = Some(grp.is_connected.unwrap_or(false) || c);
                }
                if grp.battery.is_none() && grp.is_connected == Some(true) {
                    grp.battery = ble_batt;
                }
            }
        }

        // Strictly ONLY display currently connected Bluetooth peripherals (hide historical/disconnected pairings)
        let connected = grp.is_connected.unwrap_or(false);
        if !connected {
            continue;
        }

        // Pick best human-readable device name, excluding internal GATT service names (CN & EN)
        let is_gatt_service_label = |n: &str| -> bool {
            n.contains("Bluetooth LE Generic Attribute")
                || n.contains("蓝牙低功耗 GATT")
                || n.contains("Generic Attribute")
                || n.contains("Generic Access")
                || n.contains("Device Information")
                || n.contains("Battery Service")
                || n == "设备信息服务"
                || n == "电池服务"
                || n == "通用属性"
                || n == "通用访问"
                || n.contains("设备信息服务")
                || n.contains("通用属性配置文件")
        };

        let best_name = grp
            .names
            .iter()
            .find(|n| !n.is_empty() && !is_generic_windows_hid_name(n) && !is_gatt_service_label(n))
            .cloned()
            .unwrap_or_default();

        if best_name.is_empty() {
            continue;
        }

        let kind = infer_bt_device_kind(&best_name, &grp.classes);
        let online_state = if grp.battery.is_some() {
            OnlineState::Online
        } else {
            OnlineState::ConnectedNoTelemetry
        };

        let key = if let Some(mac) = grp.mac_addr {
            format!("bt:{mac:012X}")
        } else {
            format!("bt:{}", grp.container_id)
        };

        devices.push(PeripheralDevice {
            key,
            default_name: best_name.clone(),
            name: best_name,
            vid: 0,
            pid: 0,
            kind,
            connection: ConnectionMode::Bluetooth,
            battery: grp.battery,
            charge_state: ChargeState::Discharging,
            online_state,
            source: "Bluetooth (SetupAPI / GATT)".to_string(),
            has_vendor_hid: false,
        });
    }

    (devices, diag_entries)
}
