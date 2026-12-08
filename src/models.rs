#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConnectionMode {
    Bluetooth,
    Wireless24G,
    Wired,
}

impl ConnectionMode {
    pub fn label(self) -> &'static str {
        match self {
            ConnectionMode::Bluetooth => "蓝牙",
            ConnectionMode::Wireless24G => "2.4G",
            ConnectionMode::Wired => "有线",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Mouse,
    Keyboard,
    Headset,
    Gamepad,
    Other,
}

impl DeviceKind {
    pub fn from_str_opt(s: Option<&str>) -> Option<Self> {
        match s?.trim().to_ascii_lowercase().as_str() {
            "mouse" => Some(DeviceKind::Mouse),
            "keyboard" => Some(DeviceKind::Keyboard),
            "headset" | "audio" | "earphone" => Some(DeviceKind::Headset),
            "gamepad" | "controller" => Some(DeviceKind::Gamepad),
            "other" => Some(DeviceKind::Other),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DeviceKind::Mouse => "鼠标",
            DeviceKind::Keyboard => "键盘",
            DeviceKind::Headset => "耳机",
            DeviceKind::Gamepad => "手柄",
            DeviceKind::Other => "外设",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargeState {
    Discharging,
    Charging,
    Full,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnlineState {
    /// Device actively responded with live status or is actively connected
    Online,
    /// Wireless receiver/paired device present, but peripheral is asleep / powered off
    Sleeping,
    /// Connected via USB/2.4G, no standard HID battery and no active vendor rule configured
    ConnectedNoTelemetry,
}

#[derive(Debug, Clone)]
pub struct PeripheralDevice {
    /// Stable deduplication key (e.g. "usb:5253:1021:container" or "bt:AA:BB:CC:DD:EE:FF")
    pub key: String,
    pub name: String,
    pub default_name: String,
    pub vid: u16,
    pub pid: u16,
    pub kind: DeviceKind,
    pub connection: ConnectionMode,
    /// Current battery percentage (0..=100), or preserved last valid percentage while sleeping
    pub battery: Option<u8>,
    pub charge_state: ChargeState,
    pub online_state: OnlineState,
    /// Human-readable source tag (e.g. "Bluetooth", "HID 0x85", "VendorRule: MCHOSE V2")
    pub source: String,
    /// Whether the hardware exposes any vendor-defined HID collection (0xFF00..=0xFFFF)
    pub has_vendor_hid: bool,
}

impl PeripheralDevice {
    /// Returns `(exact_key, portable_vidpid_key)` so USB/2.4G renames persist even across different USB ports.
    pub fn custom_name_keys(&self) -> (String, Option<String>) {
        let portable = if self.vid != 0 || self.pid != 0 {
            Some(format!("usb:{:04X}:{:04X}", self.vid, self.pid))
        } else {
            None
        };
        (self.key.clone(), portable)
    }
}

#[derive(Debug, Clone)]
pub struct HidInterfaceRecord {
    pub path: String,
    pub instance_id: String,
    pub container_id: String,
    pub vid: u16,
    pub pid: u16,
    pub version: u16,
    pub interface_num: Option<i32>,
    pub collection_num: Option<i32>,
    pub manufacturer: String,
    pub product: String,
    pub bus_reported_desc: String,
    pub friendly_name: String,
    pub usage_page: u16,
    pub usage: u16,
    pub input_report_len: u16,
    pub output_report_len: u16,
    pub feature_report_len: u16,
    pub feature_caps_summary: Vec<String>,
    pub input_caps_summary: Vec<String>,
    pub is_bluetooth_hid: bool,
    pub is_internal_or_virtual: bool,
}

impl HidInterfaceRecord {
    pub fn best_name(&self) -> String {
        for candidate in [&self.product, &self.bus_reported_desc, &self.friendly_name] {
            let trimmed = candidate.trim();
            if !trimmed.is_empty()
                && !is_generic_windows_hid_name(trimmed)
            {
                return trimmed.to_string();
            }
        }
        format!("HID 设备 ({:04X}:{:04X})", self.vid, self.pid)
    }
}

pub fn is_generic_windows_hid_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "usb input device"
            | "hid keyboard device"
            | "hid-compliant mouse"
            | "hid-compliant vendor-defined device"
            | "hid-compliant consumer control device"
            | "hid-compliant system controller"
            | "hid-compliant wireless radio controls"
    ) || name.contains("符合 HID 标准")
        || name == "USB 输入设备"
        || name == "HID Keyboard Device"
}
