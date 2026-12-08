use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::models::{ChargeState, ConnectionMode, DeviceKind, PeripheralDevice};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_poll_secs")]
    pub poll_interval_secs: u64,
    #[serde(default = "default_low_battery")]
    pub low_battery_threshold: u8,
    #[serde(default = "default_hover_cooldown_secs")]
    pub hover_refresh_cooldown_secs: u64,
    #[serde(default = "default_hover_delay_ms")]
    pub hover_delay_ms: u32,
    #[serde(default)]
    pub custom_names: BTreeMap<String, String>,
    #[serde(default)]
    pub custom_modes: BTreeMap<String, String>,
    #[serde(default)]
    pub rules: Vec<VendorProtocolRule>,
}

fn default_poll_secs() -> u64 {
    60
}
fn default_low_battery() -> u8 {
    20
}
fn default_hover_cooldown_secs() -> u64 {
    15
}
fn default_hover_delay_ms() -> u32 {
    0
}
fn default_true() -> bool {
    true
}
fn default_timeout_ms() -> u32 {
    350
}
fn default_delay_ms() -> u32 {
    80
}
fn default_retries() -> u32 {
    2
}
fn default_battery_max() -> u8 {
    100
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            poll_interval_secs: default_poll_secs(),
            low_battery_threshold: default_low_battery(),
            hover_refresh_cooldown_secs: default_hover_cooldown_secs(),
            hover_delay_ms: default_hover_delay_ms(),
            custom_names: BTreeMap::new(),
            custom_modes: BTreeMap::new(),
            rules: default_builtin_rules(),
        }
    }
}

impl AppConfig {
    pub fn resolve_custom_name(&self, dev: &PeripheralDevice) -> Option<String> {
        let (exact, portable) = dev.custom_name_keys();
        if let Some(n) = self.custom_names.get(&exact) {
            let t = n.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
        if let Some(pk) = portable {
            if let Some(n) = self.custom_names.get(&pk) {
                let t = n.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
        None
    }

    pub fn set_custom_name(&mut self, dev: &PeripheralDevice, new_name: &str) {
        let trimmed = new_name.trim();
        let (exact, portable) = dev.custom_name_keys();
        if trimmed.is_empty() {
            self.remove_custom_name(dev);
            return;
        }
        // Prefer portable VID:PID key for USB/2.4G devices so moving ports preserves name; keep exact key for Bluetooth
        if let Some(pk) = portable {
            self.custom_names.remove(&exact);
            self.custom_names.insert(pk, trimmed.to_string());
        } else {
            self.custom_names.insert(exact, trimmed.to_string());
        }
    }

    pub fn remove_custom_name(&mut self, dev: &PeripheralDevice) {
        let (exact, portable) = dev.custom_name_keys();
        self.custom_names.remove(&exact);
        if let Some(pk) = portable {
            self.custom_names.remove(&pk);
        }
    }

    pub fn resolve_custom_mode(&self, dev: &PeripheralDevice) -> Option<ConnectionMode> {
        let (exact, portable) = dev.custom_name_keys();
        let val = self
            .custom_modes
            .get(&exact)
            .or_else(|| portable.as_ref().and_then(|pk| self.custom_modes.get(pk)))?;
        match val.trim().to_ascii_lowercase().as_str() {
            "2.4g" | "24g" | "wireless" => Some(ConnectionMode::Wireless24G),
            "wired" | "usb" => Some(ConnectionMode::Wired),
            "bluetooth" | "bt" => Some(ConnectionMode::Bluetooth),
            _ => None,
        }
    }

    pub fn set_custom_mode(&mut self, dev: &PeripheralDevice, mode_opt: Option<ConnectionMode>) {
        let (exact, portable) = dev.custom_name_keys();
        let Some(mode) = mode_opt else {
            self.custom_modes.remove(&exact);
            if let Some(pk) = portable {
                self.custom_modes.remove(&pk);
            }
            return;
        };
        let s = match mode {
            ConnectionMode::Wireless24G => "2.4g",
            ConnectionMode::Wired => "wired",
            ConnectionMode::Bluetooth => "bluetooth",
        };
        if let Some(pk) = portable {
            self.custom_modes.remove(&exact);
            self.custom_modes.insert(pk, s.to_string());
        } else {
            self.custom_modes.insert(exact, s.to_string());
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VendorProtocolRule {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Exact Vendor ID in hex, e.g. "0x5253" or "0x3554"
    pub vid: String,
    /// Exact Product ID in hex, e.g. "0x1021" or "0xFA09"
    pub pid: String,
    /// Target Vendor Usage Page in hex, e.g. "0xFF01" or "0xFF02"
    pub usage_page: String,
    /// Target Usage in hex, e.g. "0x0001" or "0x0002" (optional, "*" or empty matches any usage on usage_page)
    #[serde(default)]
    pub usage: Option<String>,
    /// Optional USB MI_xx interface filter (e.g. 1 or 2)
    #[serde(default)]
    pub interface: Option<i32>,
    /// Optional exact/substring match on USB Product String for shared VID/PID safety
    #[serde(default)]
    pub product_contains: Option<String>,
    /// "mouse" | "keyboard" | "headset" | "gamepad"
    #[serde(default)]
    pub device_type: Option<String>,
    /// Optional friendly display name override (if empty, uses USB Product String)
    #[serde(default)]
    pub display_name: Option<String>,
    /// "auto" | "2.4g" | "wired"
    #[serde(default)]
    pub connection_hint: Option<String>,

    /// Transport method:
    /// - "get_feature": Read-only HidD_GetFeature (sends NO SetFeature / Write)
    /// - "set_get_feature": HidD_SetFeature(request) -> delay_ms -> HidD_GetFeature(report_id)
    /// - "write_read": Overlapped WriteFile(request) -> Overlapped ReadFile(response)
    /// - "set_feature_read_input": HidD_SetFeature(request) -> Overlapped ReadFile(response)
    pub method: String,

    /// Report ID in hex, e.g. "0x11" or "0x13" or "0x00"
    pub report_id: String,
    /// Explicit request packet bytes in hex (including report_id at byte 0), e.g. "13 4A 01"
    #[serde(default)]
    pub request_hex: String,
    /// Total logical frame length before descriptor buffer padding (0 = use HIDP_CAPS length)
    #[serde(default)]
    pub frame_length: usize,
    /// Byte value used to pad request_hex up to frame_length (default "0x00", or "0xFF")
    #[serde(default)]
    pub pad_byte: Option<String>,
    /// Optional checksum over bytes[0..frame_length-1] written into last byte of frame_length:
    /// "none" | "sum8" | "xor8"
    #[serde(default)]
    pub checksum: Option<String>,

    /// Delay between SetFeature and GetFeature in ms
    #[serde(default = "default_delay_ms")]
    pub delay_ms: u32,
    /// Per-read timeout in ms for overlapped ReadFile
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u32,
    /// Number of attempts if device echoes request or is momentarily busy
    #[serde(default = "default_retries")]
    pub retries: u32,

    /// Optional XOR mask applied to response bytes starting from `payload_xor_start` (e.g. "0xFF" from index 2 for MCHOSE V2)
    #[serde(default)]
    pub response_xor: Option<String>,
    #[serde(default)]
    pub response_xor_start: usize,

    /// Expected byte matches in decoded response to validate a genuine reply
    #[serde(default)]
    pub response_match: Vec<ByteMatchRule>,
    /// Optional little-endian u16 allow-list validation (e.g. verify internal VID at offset 2 is 0x5253 or 0x3837)
    #[serde(default)]
    pub validate_u16_le: Option<U16AllowRule>,
    /// Reject response if identical to outgoing request echo
    #[serde(default = "default_true")]
    pub reject_request_echo: bool,

    /// Byte index of battery percentage in decoded response
    pub battery_offset: usize,
    #[serde(default)]
    pub battery_mask: Option<String>,
    #[serde(default = "default_battery_max")]
    pub battery_max: u8,
    /// Treat battery == 0 as wireless device sleeping (retains last valid battery)
    #[serde(default = "default_true")]
    pub zero_means_sleeping: bool,

    /// Optional linked/online bit check; if bit is 0 and not charging, treat as sleeping
    #[serde(default)]
    pub linked_flag: Option<BitFlagRule>,
    /// Optional dynamic connection mode byte/mask (e.g. 0=Wired, 1=2.4G, 2=Bluetooth)
    #[serde(default)]
    pub mode_field: Option<ModeFieldRule>,
    /// Optional charging status extraction rule
    #[serde(default)]
    pub charging: Option<ChargingRule>,
    /// Optional alternate asynchronous notification frame (e.g. Compx 0x13 0x0A ... 0x05 notification)
    #[serde(default)]
    pub alt_response: Option<AltResponseRule>,
    /// Optional internal u16 model lookup table (offset -> hex u16 -> friendly model name)
    #[serde(default)]
    pub model_id_offset: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ByteMatchRule {
    pub offset: usize,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct U16AllowRule {
    pub offset: usize,
    pub allowed: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BitFlagRule {
    pub offset: usize,
    pub mask: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModeFieldRule {
    pub offset: usize,
    pub mask: String,
    pub wired_value: u8,
    pub wireless_24g_value: u8,
    pub bluetooth_value: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChargingRule {
    pub offset: usize,
    #[serde(default)]
    pub shift: u8,
    #[serde(default)]
    pub mask: Option<String>,
    #[serde(default)]
    pub charging_values: Vec<u8>,
    #[serde(default)]
    pub full_values: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AltResponseRule {
    pub response_match: Vec<ByteMatchRule>,
    pub battery_offset: usize,
    #[serde(default)]
    pub charging: Option<ChargingRule>,
}

#[derive(Debug, Clone)]
pub struct ParsedVendorReply {
    pub battery: Option<u8>,
    pub charge_state: ChargeState,
    pub is_sleeping: bool,
    pub connection_override: Option<ConnectionMode>,
    pub model_name_override: Option<String>,
}

pub fn parse_hex_u16(s: &str) -> Option<u16> {
    let t = s.trim();
    let hex = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t);
    u16::from_str_radix(hex, 16).ok()
}

pub fn parse_hex_u8(s: &str) -> Option<u8> {
    let t = s.trim();
    let hex = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t);
    u8::from_str_radix(hex, 16).ok().or_else(|| t.parse::<u8>().ok())
}

pub fn parse_hex_bytes(s: &str) -> Vec<u8> {
    s.split(|c: char| c.is_whitespace() || c == ',' || c == '-' || c == ':')
        .filter(|tok| !tok.is_empty())
        .filter_map(parse_hex_u8)
        .collect()
}

impl VendorProtocolRule {
    pub fn vid_u16(&self) -> Option<u16> {
        parse_hex_u16(&self.vid)
    }

    pub fn pid_u16(&self) -> Option<u16> {
        parse_hex_u16(&self.pid)
    }

    pub fn usage_page_u16(&self) -> Option<u16> {
        parse_hex_u16(&self.usage_page)
    }

    pub fn usage_u16(&self) -> Option<u16> {
        match self.usage.as_deref() {
            None | Some("") | Some("*") => None,
            Some(u) => parse_hex_u16(u),
        }
    }

    pub fn report_id_u8(&self) -> u8 {
        parse_hex_u8(&self.report_id).unwrap_or(0)
    }

    pub fn device_kind(&self) -> Option<DeviceKind> {
        DeviceKind::from_str_opt(self.device_type.as_deref())
    }

    pub fn connection_hint_mode(&self) -> Option<ConnectionMode> {
        match self.connection_hint.as_deref()?.trim().to_ascii_lowercase().as_str() {
            "2.4g" | "24g" | "wireless" => Some(ConnectionMode::Wireless24G),
            "wired" | "usb" => Some(ConnectionMode::Wired),
            "bluetooth" | "bt" | "ble" => Some(ConnectionMode::Bluetooth),
            _ => None,
        }
    }

    /// Build the exact Windows HID request buffer sized to `caps_report_len`.
    pub fn build_request_buffer(&self, caps_report_len: usize) -> Vec<u8> {
        let mut raw = parse_hex_bytes(&self.request_hex);
        if raw.is_empty() {
            raw.push(self.report_id_u8());
        }

        let logical_len = if self.frame_length > 0 {
            self.frame_length
        } else if caps_report_len > 0 {
            caps_report_len
        } else {
            raw.len()
        };

        let pad = self
            .pad_byte
            .as_deref()
            .and_then(parse_hex_u8)
            .unwrap_or(0x00);

        if raw.len() < logical_len {
            raw.resize(logical_len, pad);
        } else if raw.len() > logical_len && logical_len > 0 {
            raw.truncate(logical_len);
        }

        if let Some(cs) = self.checksum.as_deref() {
            if raw.len() >= 2 {
                let last = raw.len() - 1;
                match cs.trim().to_ascii_lowercase().as_str() {
                    "sum8" => {
                        let sum = raw[..last]
                            .iter()
                            .fold(0u8, |acc, &b| acc.wrapping_add(b));
                        raw[last] = sum;
                    }
                    "xor8" => {
                        let x = raw[..last].iter().fold(0u8, |acc, &b| acc ^ b);
                        raw[last] = x;
                    }
                    _ => {}
                }
            }
        }

        let final_len = caps_report_len.max(raw.len());
        if raw.len() < final_len {
            // Buffer tail padding for Windows composite feature collections (e.g. 21-byte report 0x11 inside 65-byte Feature buffer)
            raw.resize(final_len, 0x00);
        }
        raw
    }

    pub fn parse_response(&self, raw_reply: &[u8], sent_request: &[u8]) -> Option<ParsedVendorReply> {
        if raw_reply.is_empty() {
            return None;
        }
        if self.reject_request_echo && !sent_request.is_empty() {
            let cmp_len = raw_reply.len().min(sent_request.len());
            if cmp_len >= 4 && raw_reply[..cmp_len] == sent_request[..cmp_len] {
                return None;
            }
        }

        let mut decoded = raw_reply.to_vec();
        if let Some(xor_str) = self.response_xor.as_deref() {
            if let Some(xor_val) = parse_hex_u8(xor_str) {
                if xor_val != 0 && self.response_xor_start < decoded.len() {
                    for b in &mut decoded[self.response_xor_start..] {
                        *b ^= xor_val;
                    }
                }
            }
        }

        // Check primary response_match
        let primary_matched = self.response_match.iter().all(|m| {
            parse_hex_u8(&m.value)
                .and_then(|v| decoded.get(m.offset).map(|&actual| actual == v))
                .unwrap_or(false)
        });

        if !primary_matched {
            // Check optional alternate notification frame
            if let Some(alt) = &self.alt_response {
                let alt_ok = alt.response_match.iter().all(|m| {
                    parse_hex_u8(&m.value)
                        .and_then(|v| decoded.get(m.offset).map(|&actual| actual == v))
                        .unwrap_or(false)
                });
                if alt_ok {
                    let level = *decoded.get(alt.battery_offset)?;
                    if level > 100 {
                        return None;
                    }
                    if level == 0 && self.zero_means_sleeping {
                        return Some(ParsedVendorReply {
                            battery: None,
                            charge_state: ChargeState::Unknown,
                            is_sleeping: true,
                            connection_override: None,
                            model_name_override: None,
                        });
                    }
                    let charge_state = extract_charging(&decoded, alt.charging.as_ref(), level);
                    return Some(ParsedVendorReply {
                        battery: Some(level),
                        charge_state,
                        is_sleeping: false,
                        connection_override: None,
                        model_name_override: None,
                    });
                }
            }
            return None;
        }

        // Check optional u16 allow-list (e.g. MCHOSE internal VID check; all-zero sleeping frame decodes to 0xFFFF and triggers sleeping)
        if let Some(u16_rule) = &self.validate_u16_le {
            let lo = *decoded.get(u16_rule.offset)? as u16;
            let hi = *decoded.get(u16_rule.offset + 1)? as u16;
            let val = lo | (hi << 8);
            if val == 0x0000 || val == 0xFFFF {
                return Some(ParsedVendorReply {
                    battery: None,
                    charge_state: ChargeState::Unknown,
                    is_sleeping: true,
                    connection_override: None,
                    model_name_override: None,
                });
            }
            let allowed = u16_rule
                .allowed
                .iter()
                .filter_map(|s| parse_hex_u16(s))
                .any(|a| a == val);
            if !allowed {
                return None;
            }
        }

        let raw_batt = *decoded.get(self.battery_offset)?;
        let mask = self
            .battery_mask
            .as_deref()
            .and_then(parse_hex_u8)
            .unwrap_or(0xFF);
        let masked_batt = raw_batt & mask;

        let max_v = self.battery_max.max(1);
        let pct_u16 = if max_v == 100 {
            masked_batt as u16
        } else {
            ((masked_batt as u32 * 100) / (max_v as u32)) as u16
        };
        if pct_u16 > 100 {
            return None;
        }
        let pct = pct_u16 as u8;

        let charge_state = extract_charging(&decoded, self.charging.as_ref(), pct);

        // Check linked flag
        if let Some(lf) = &self.linked_flag {
            if let Some(m) = parse_hex_u8(&lf.mask) {
                if let Some(&b) = decoded.get(lf.offset) {
                    let is_linked = (b & m) != 0;
                    if !is_linked && pct == 0 && charge_state != ChargeState::Charging {
                        return Some(ParsedVendorReply {
                            battery: None,
                            charge_state: ChargeState::Unknown,
                            is_sleeping: true,
                            connection_override: None,
                            model_name_override: None,
                        });
                    }
                }
            }
        }

        if pct == 0 && self.zero_means_sleeping && charge_state != ChargeState::Charging {
            return Some(ParsedVendorReply {
                battery: None,
                charge_state: ChargeState::Unknown,
                is_sleeping: true,
                connection_override: None,
                model_name_override: None,
            });
        }

        let connection_override = self.mode_field.as_ref().and_then(|mf| {
            let m = parse_hex_u8(&mf.mask).unwrap_or(0x07);
            let v = decoded.get(mf.offset).map(|&b| b & m)?;
            if v == mf.wired_value {
                Some(ConnectionMode::Wired)
            } else if v == mf.wireless_24g_value {
                Some(ConnectionMode::Wireless24G)
            } else if mf.bluetooth_value == Some(v) {
                Some(ConnectionMode::Bluetooth)
            } else {
                None
            }
        });

        let model_name_override = self.model_id_offset.and_then(|off| {
            let lo = *decoded.get(off)? as u16;
            let hi = *decoded.get(off + 1)? as u16;
            let model_id = lo | (hi << 8);
            lookup_mchose_model_name(model_id).map(|s| s.to_string())
        });

        Some(ParsedVendorReply {
            battery: Some(pct),
            charge_state,
            is_sleeping: false,
            connection_override,
            model_name_override,
        })
    }
}

fn extract_charging(decoded: &[u8], rule: Option<&ChargingRule>, pct: u8) -> ChargeState {
    let Some(cr) = rule else {
        return ChargeState::Unknown;
    };
    let Some(&raw) = decoded.get(cr.offset) else {
        return ChargeState::Unknown;
    };
    let shifted = raw >> cr.shift;
    let mask = cr
        .mask
        .as_deref()
        .and_then(parse_hex_u8)
        .unwrap_or(0xFF);
    let val = shifted & mask;

    if cr.full_values.contains(&val) {
        ChargeState::Full
    } else if cr.charging_values.contains(&val) {
        if pct >= 100 {
            ChargeState::Full
        } else {
            ChargeState::Charging
        }
    } else {
        ChargeState::Discharging
    }
}

pub fn lookup_mchose_model_name(internal_pid: u16) -> Option<&'static str> {
    match internal_pid {
        16 => Some("MCHOSE A7 Pro"),
        17 => Some("MCHOSE A7 Ultra"),
        32 => Some("MCHOSE M7"),
        48 => Some("MCHOSE M7 Pro"),
        49 => Some("MCHOSE M7 Ultra"),
        112 => Some("MCHOSE A7"),
        161 | 16400 => Some("MCHOSE AX5 V2"),
        176 => Some("MCHOSE L7 Pro"),
        177 => Some("MCHOSE L7 Ultra"),
        192 => Some("MCHOSE L7"),
        4353 => Some("MCHOSE A5 V2 Ultra"),
        16401 => Some("MCHOSE A7X Ultra"),
        16405 => Some("MCHOSE L7 Pro+"),
        16406 => Some("MCHOSE L7 Ultra+"),
        16408 => Some("MCHOSE A7 V2 Pro"),
        16409 => Some("MCHOSE A7 V2 Ultra"),
        16417 => Some("MCHOSE A7 V2 Ultra+"),
        16419 => Some("MCHOSE A7 V2 Pro+"),
        16656 => Some("MCHOSE A7 Ultra (RE)"),
        16720 => Some("MCHOSE K7 Ultra"),
        _ => None,
    }
}

pub fn config_file_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("protocols.json");
        }
    }
    PathBuf::from("protocols.json")
}

pub fn load_or_init_config(path: &Path) -> Result<AppConfig, String> {
    if !path.exists() {
        let cfg = AppConfig::default();
        if let Ok(json) = serde_json::to_string_pretty(&cfg) {
            let _ = fs::write(path, json);
        }
        return Ok(cfg);
    }
    let text = fs::read_to_string(path).map_err(|e| format!("读取 protocols.json 失败: {e}"))?;
    serde_json::from_str::<AppConfig>(&text).map_err(|e| format!("解析 protocols.json 失败: {e}"))
}

pub fn save_config(path: &Path, cfg: &AppConfig) -> Result<(), String> {
    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("序列化 protocols.json 失败: {e}"))?;
    fs::write(path, json).map_err(|e| format!("保存 protocols.json 失败: {e}"))
}

pub fn default_builtin_rules() -> Vec<VendorProtocolRule> {
    vec![
        // 1. Verified MCHOSE Classic / V2 Mouse Receiver & Wired (e.g. MCHOSE A7 Pro 5253:1021, M7/L7/K7 Ultra 5253:1020)
        VendorProtocolRule {
            name: "MCHOSE V2 无线鼠标 (5253:1021 A7 Pro 等)".to_string(),
            enabled: true,
            vid: "0x5253".to_string(),
            pid: "0x1021".to_string(),
            usage_page: "0xFF01".to_string(),
            usage: Some("0x0001".to_string()),
            interface: Some(2),
            product_contains: None,
            device_type: Some("mouse".to_string()),
            display_name: None,
            connection_hint: Some("2.4g".to_string()),
            method: "set_get_feature".to_string(),
            report_id: "0x11".to_string(),
            request_hex: "11 F9".to_string(),
            frame_length: 21,
            pad_byte: Some("0xFF".to_string()),
            checksum: None,
            delay_ms: 90,
            timeout_ms: 300,
            retries: 3,
            response_xor: Some("0xFF".to_string()),
            response_xor_start: 2,
            response_match: vec![
                ByteMatchRule { offset: 0, value: "0x11".to_string() },
                ByteMatchRule { offset: 1, value: "0xF9".to_string() },
            ],
            validate_u16_le: Some(U16AllowRule {
                offset: 2,
                allowed: vec!["0x5253".to_string(), "0x3837".to_string()],
            }),
            reject_request_echo: true,
            battery_offset: 11,
            battery_mask: None,
            battery_max: 100,
            zero_means_sleeping: true,
            linked_flag: Some(BitFlagRule {
                offset: 10,
                mask: "0x08".to_string(),
            }),
            mode_field: Some(ModeFieldRule {
                offset: 10,
                mask: "0x07".to_string(),
                wired_value: 0,
                wireless_24g_value: 1,
                bluetooth_value: Some(2),
            }),
            charging: Some(ChargingRule {
                offset: 12,
                shift: 0,
                mask: None,
                charging_values: vec![1],
                full_values: vec![2],
            }),
            alt_response: None,
            model_id_offset: Some(4),
        },
        // 2. Verified MCHOSE 5253:1020 Receiver (L7 / M7 / K7 Ultra)
        VendorProtocolRule {
            name: "MCHOSE V2 无线鼠标接收器 (5253:1020)".to_string(),
            enabled: true,
            vid: "0x5253".to_string(),
            pid: "0x1020".to_string(),
            usage_page: "0xFF01".to_string(),
            usage: Some("0x0001".to_string()),
            interface: Some(2),
            product_contains: None,
            device_type: Some("mouse".to_string()),
            display_name: None,
            connection_hint: Some("2.4g".to_string()),
            method: "set_get_feature".to_string(),
            report_id: "0x11".to_string(),
            request_hex: "11 F9".to_string(),
            frame_length: 21,
            pad_byte: Some("0xFF".to_string()),
            checksum: None,
            delay_ms: 90,
            timeout_ms: 300,
            retries: 3,
            response_xor: Some("0xFF".to_string()),
            response_xor_start: 2,
            response_match: vec![
                ByteMatchRule { offset: 0, value: "0x11".to_string() },
                ByteMatchRule { offset: 1, value: "0xF9".to_string() },
            ],
            validate_u16_le: Some(U16AllowRule {
                offset: 2,
                allowed: vec!["0x5253".to_string(), "0x3837".to_string()],
            }),
            reject_request_echo: true,
            battery_offset: 11,
            battery_mask: None,
            battery_max: 100,
            zero_means_sleeping: true,
            linked_flag: Some(BitFlagRule {
                offset: 10,
                mask: "0x08".to_string(),
            }),
            mode_field: Some(ModeFieldRule {
                offset: 10,
                mask: "0x07".to_string(),
                wired_value: 0,
                wireless_24g_value: 1,
                bluetooth_value: Some(2),
            }),
            charging: Some(ChargingRule {
                offset: 12,
                shift: 0,
                mask: None,
                charging_values: vec![1],
                full_values: vec![2],
            }),
            alt_response: None,
            model_id_offset: Some(4),
        },
        // 3. Verified MCHOSE 3837:100B 2.4G Receiver (A7 V2 Pro / Ultra)
        VendorProtocolRule {
            name: "MCHOSE V2 2.4G 接收器 (3837:100B)".to_string(),
            enabled: true,
            vid: "0x3837".to_string(),
            pid: "0x100B".to_string(),
            usage_page: "0xFF01".to_string(),
            usage: Some("0x0001".to_string()),
            interface: Some(2),
            product_contains: None,
            device_type: Some("mouse".to_string()),
            display_name: None,
            connection_hint: Some("2.4g".to_string()),
            method: "set_get_feature".to_string(),
            report_id: "0x11".to_string(),
            request_hex: "11 F9".to_string(),
            frame_length: 21,
            pad_byte: Some("0xFF".to_string()),
            checksum: None,
            delay_ms: 90,
            timeout_ms: 300,
            retries: 3,
            response_xor: Some("0xFF".to_string()),
            response_xor_start: 2,
            response_match: vec![
                ByteMatchRule { offset: 0, value: "0x11".to_string() },
                ByteMatchRule { offset: 1, value: "0xF9".to_string() },
            ],
            validate_u16_le: Some(U16AllowRule {
                offset: 2,
                allowed: vec!["0x5253".to_string(), "0x3837".to_string()],
            }),
            reject_request_echo: true,
            battery_offset: 11,
            battery_mask: None,
            battery_max: 100,
            zero_means_sleeping: true,
            linked_flag: Some(BitFlagRule {
                offset: 10,
                mask: "0x08".to_string(),
            }),
            mode_field: Some(ModeFieldRule {
                offset: 10,
                mask: "0x07".to_string(),
                wired_value: 0,
                wireless_24g_value: 1,
                bluetooth_value: Some(2),
            }),
            charging: Some(ChargingRule {
                offset: 12,
                shift: 0,
                mask: None,
                charging_values: vec![1],
                full_values: vec![2],
            }),
            alt_response: None,
            model_id_offset: Some(4),
        },
        // 4. Verified Compx / AULA / MCHOSE 2.4G Wireless Keyboard Receiver (3554:FA09 on FF02:0002, Report 0x13, 20 bytes)
        VendorProtocolRule {
            name: "狼蛛 AULA / 迈从 Compx 2.4G 无线键盘 (3554:FA09)".to_string(),
            enabled: true,
            vid: "0x3554".to_string(),
            pid: "0xFA09".to_string(),
            usage_page: "0xFF02".to_string(),
            usage: Some("0x0002".to_string()),
            interface: Some(1),
            product_contains: Some("2.4G Wireless Receiver".to_string()),
            device_type: Some("keyboard".to_string()),
            display_name: Some("无线键盘 (2.4G Receiver)".to_string()),
            connection_hint: Some("2.4g".to_string()),
            method: "write_read".to_string(),
            report_id: "0x13".to_string(),
            request_hex: "13 4A 01".to_string(),
            frame_length: 20,
            pad_byte: Some("0x00".to_string()),
            checksum: Some("sum8".to_string()),
            delay_ms: 20,
            timeout_ms: 450,
            retries: 2,
            response_xor: None,
            response_xor_start: 0,
            response_match: vec![
                ByteMatchRule { offset: 0, value: "0x13".to_string() },
                ByteMatchRule { offset: 1, value: "0x4A".to_string() },
                ByteMatchRule { offset: 2, value: "0x01".to_string() },
                ByteMatchRule { offset: 3, value: "0x00".to_string() },
            ],
            validate_u16_le: None,
            reject_request_echo: true,
            battery_offset: 5,
            battery_mask: None,
            battery_max: 100,
            zero_means_sleeping: true,
            linked_flag: None,
            mode_field: None,
            charging: Some(ChargingRule {
                offset: 6,
                shift: 4,
                mask: Some("0x0F".to_string()),
                charging_values: vec![1],
                full_values: vec![],
            }),
            alt_response: Some(AltResponseRule {
                response_match: vec![
                    ByteMatchRule { offset: 0, value: "0x13".to_string() },
                    ByteMatchRule { offset: 1, value: "0x0A".to_string() },
                    ByteMatchRule { offset: 5, value: "0x05".to_string() },
                ],
                battery_offset: 6,
                charging: Some(ChargingRule {
                    offset: 7,
                    shift: 4,
                    mask: Some("0x0F".to_string()),
                    charging_values: vec![1],
                    full_values: vec![],
                }),
            }),
            model_id_offset: None,
        },
        // 5. Verified AULA V9Pro+ 2.4G Mouse (320F:22BA, FF1C:0092, Report 0x04, 64 bytes)
        VendorProtocolRule {
            name: "狼蛛 AULA V9Pro+ 无线鼠标 (320F:22BA)".to_string(),
            enabled: true,
            vid: "0x320F".to_string(),
            pid: "0x22BA".to_string(),
            usage_page: "0xFF1C".to_string(),
            usage: Some("0x0092".to_string()),
            interface: Some(1),
            product_contains: Some("AULA-V9Pro+".to_string()),
            device_type: Some("mouse".to_string()),
            display_name: Some("AULA V9Pro+".to_string()),
            connection_hint: Some("2.4g".to_string()),
            method: "write_read".to_string(),
            report_id: "0x04".to_string(),
            request_hex: "04 00 00 1A 00".to_string(),
            frame_length: 64,
            pad_byte: Some("0x00".to_string()),
            checksum: None,
            delay_ms: 20,
            timeout_ms: 350,
            retries: 2,
            response_xor: None,
            response_xor_start: 0,
            response_match: vec![
                ByteMatchRule { offset: 0, value: "0x04".to_string() },
                ByteMatchRule { offset: 1, value: "0x00".to_string() },
                ByteMatchRule { offset: 2, value: "0x00".to_string() },
                ByteMatchRule { offset: 3, value: "0x1A".to_string() },
            ],
            validate_u16_le: None,
            reject_request_echo: true,
            battery_offset: 8,
            battery_mask: None,
            battery_max: 100,
            zero_means_sleeping: true,
            linked_flag: None,
            mode_field: None,
            charging: Some(ChargingRule {
                offset: 9,
                shift: 0,
                mask: None,
                charging_values: vec![1],
                full_values: vec![],
            }),
            alt_response: None,
            model_id_offset: None,
        },
        // 6. Verified AULA F87ProV2 2.4G Keyboard (0C45:FEFE, FF60:0061, MI_03, 33 bytes)
        VendorProtocolRule {
            name: "狼蛛 AULA F87ProV2 无线键盘 (0C45:FEFE)".to_string(),
            enabled: true,
            vid: "0x0C45".to_string(),
            pid: "0xFEFE".to_string(),
            usage_page: "0xFF60".to_string(),
            usage: Some("0x0061".to_string()),
            interface: Some(3),
            product_contains: Some("AULA F87ProV2D Dongle".to_string()),
            device_type: Some("keyboard".to_string()),
            display_name: Some("AULA F87ProV2".to_string()),
            connection_hint: Some("2.4g".to_string()),
            method: "write_read".to_string(),
            report_id: "0x00".to_string(),
            request_hex: "00 AA 10 18 00".to_string(),
            frame_length: 33,
            pad_byte: Some("0x00".to_string()),
            checksum: None,
            delay_ms: 20,
            timeout_ms: 350,
            retries: 2,
            response_xor: None,
            response_xor_start: 0,
            response_match: vec![
                ByteMatchRule { offset: 1, value: "0x55".to_string() },
                ByteMatchRule { offset: 2, value: "0x10".to_string() },
                ByteMatchRule { offset: 3, value: "0x18".to_string() },
                ByteMatchRule { offset: 4, value: "0x00".to_string() },
            ],
            validate_u16_le: None,
            reject_request_echo: true,
            battery_offset: 26,
            battery_mask: None,
            battery_max: 100,
            zero_means_sleeping: true,
            linked_flag: None,
            mode_field: None,
            charging: None,
            alt_response: None,
            model_id_offset: None,
        },
    ]
}
