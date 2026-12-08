use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use windows::core::PCWSTR;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::bluetooth::scan_bluetooth_devices;
use crate::config::AppConfig;
use crate::hid_provider::{enumerate_hid_interfaces, VendorHidProvider};

pub fn report_file_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("hid_report.txt");
        }
    }
    PathBuf::from("hid_report.txt")
}

fn format_local_timestamp() -> String {
    unsafe {
        let st = GetLocalTime();
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }
}

pub fn export_and_open_hid_report(config: &AppConfig) -> Result<PathBuf, String> {
    let hid_records = enumerate_hid_interfaces();
    let (bt_devices, bt_diag) = scan_bluetooth_devices();

    let mut out = String::with_capacity(16384);
    let _ = writeln!(out, "================================================================================");
    let _ = writeln!(out, " BatteryTray 外设 HID & 蓝牙诊断报告 (只读共享模式扫描，零探测写入)");
    let _ = writeln!(out, " 生成时间: {}", format_local_timestamp());
    let _ = writeln!(out, " 已加载厂商协议规则数: {} 条 (启用 {} 条)", config.rules.len(), config.rules.iter().filter(|r| r.enabled).count());
    let _ = writeln!(out, "================================================================================\r\n");

    // Section 1: Bluetooth Devices
    let _ = writeln!(out, "[一] 已识别蓝牙外设汇总 ({} 个)", bt_devices.len());
    let _ = writeln!(out, "--------------------------------------------------------------------------------");
    if bt_devices.is_empty() {
        let _ = writeln!(out, "  (当前未检测到已连接或带电量的蓝牙外设)");
    } else {
        for (i, d) in bt_devices.iter().enumerate() {
            let batt_str = d
                .battery
                .map(|b| format!("{b}%"))
                .unwrap_or_else(|| "未上报".to_string());
            let _ = writeln!(
                out,
                "  #{:02} 名称: {:<28} | 类型: {:<4} | 状态: {:?} | 电量: {}",
                i + 1,
                d.name,
                d.kind.label(),
                d.online_state,
                batt_str
            );
        }
    }
    if !bt_diag.is_empty() {
        let _ = writeln!(out, "\r\n  [蓝牙底层 PnP 节点明细]");
        for b in &bt_diag {
            let _ = writeln!(
                out,
                "  - Name='{}' | Connected={:?} | Battery={:?}\r\n    InstanceId={}\r\n    ContainerId={}",
                b.name, b.connected, b.battery, b.instance_id, b.container_id
            );
        }
    }
    let _ = writeln!(out);

    // Section 2: External USB / 2.4G / Bluetooth HID Interfaces
    let external_count = hid_records.iter().filter(|r| !r.is_internal_or_virtual).count();
    let internal_count = hid_records.len().saturating_sub(external_count);

    let _ = writeln!(
        out,
        "[二] 外部 USB / 2.4G / 蓝牙 HID 接口明细 (共 {} 个接口，另有 {} 个内置/虚拟接口见下节)",
        external_count, internal_count
    );
    let _ = writeln!(out, "--------------------------------------------------------------------------------");

    let mut sorted_records: Vec<_> = hid_records.iter().collect();
    sorted_records.sort_by_key(|r| {
        (
            r.is_internal_or_virtual,
            r.vid,
            r.pid,
            r.interface_num.unwrap_or(99),
            r.collection_num.unwrap_or(99),
            r.usage_page,
            r.usage,
        )
    });

    let mut ext_idx = 0usize;
    for rec in sorted_records.iter().filter(|r| !r.is_internal_or_virtual) {
        ext_idx += 1;
        let iface_str = rec
            .interface_num
            .map(|n| format!("MI_{n:02}"))
            .unwrap_or_else(|| "N/A".to_string());
        let col_str = rec
            .collection_num
            .map(|n| format!("COL{n:02}"))
            .unwrap_or_else(|| "N/A".to_string());
        let matched_rule = VendorHidProvider::find_matching_rule(rec, &config.rules);
        let is_vendor_page = rec.usage_page >= 0xFF00;

        let _ = writeln!(
            out,
            "  [{:02}] 名称: {} {}",
            ext_idx,
            rec.best_name(),
            if is_vendor_page { "★ [厂商私有协议接口候选]" } else { "" }
        );
        let _ = writeln!(
            out,
            "       VID: 0x{:04X} | PID: 0x{:04X} | Rev: 0x{:04X} | Interface: {} ({})",
            rec.vid, rec.pid, rec.version, iface_str, col_str
        );
        let _ = writeln!(
            out,
            "       UsagePage: 0x{:04X} | Usage: 0x{:04X} | Report长度 -> Input: {} B, Output: {} B, Feature: {} B",
            rec.usage_page,
            rec.usage,
            rec.input_report_len,
            rec.output_report_len,
            rec.feature_report_len
        );
        let _ = writeln!(
            out,
            "       厂商(Mfg): '{}' | ProductString: '{}' | BusDesc: '{}' | Friendly: '{}'",
            rec.manufacturer, rec.product, rec.bus_reported_desc, rec.friendly_name
        );
        if !rec.feature_caps_summary.is_empty() {
            let _ = writeln!(out, "       Feature Caps: {}", rec.feature_caps_summary.join(", "));
        }
        if !rec.input_caps_summary.is_empty() {
            let _ = writeln!(out, "       Input Caps  : {}", rec.input_caps_summary.join(", "));
        }
        if let Some(rule) = matched_rule {
            let _ = writeln!(out, "       已匹配协议规则: [{}] (method={})", rule.name, rule.method);
        }
        let _ = writeln!(out, "       InstanceId  : {}", rec.instance_id);
        let _ = writeln!(out, "       DevicePath  : {}\r\n", rec.path);
    }

    // Section 3: Internal / Virtual HID Interfaces (kept for completeness so nothing is omitted)
    let _ = writeln!(out, "[三] 系统内置 / 虚拟 HID 接口 ({} 个，托盘卡片默认自动过滤)", internal_count);
    let _ = writeln!(out, "--------------------------------------------------------------------------------");
    for (idx, rec) in sorted_records
        .iter()
        .filter(|r| r.is_internal_or_virtual)
        .enumerate()
    {
        let iface_str = rec
            .interface_num
            .map(|n| format!("MI_{n:02}"))
            .unwrap_or_else(|| "-".to_string());
        let _ = writeln!(
            out,
            "  ({:02}) VID=0x{:04X} PID=0x{:04X} {:<5} UP=0x{:04X} U=0x{:04X} In={:<3} Out={:<3} Feat={:<4} | '{}' ({})",
            idx + 1,
            rec.vid,
            rec.pid,
            iface_str,
            rec.usage_page,
            rec.usage,
            rec.input_report_len,
            rec.output_report_len,
            rec.feature_report_len,
            rec.best_name(),
            rec.instance_id
        );
    }

    let _ = writeln!(out, "\r\n================================================================================");
    let _ = writeln!(out, " 接入新外设说明 (protocols.json 免重编译配置指南):");
    let _ = writeln!(out, " 1. 在上方 [二] 中找到带有 ★ [厂商私有协议接口候选] (UsagePage 0xFF00~0xFFFF) 的条目；");
    let _ = writeln!(out, " 2. 记录其 VID、PID、Interface(MI_xx 数字)、UsagePage、Usage 及 Input/Output/Feature 长度；");
    let _ = writeln!(out, " 3. 在同目录 protocols.json 的 rules 数组中新增规则，保存后右键托盘选择“重载协议配置”即可生效。");
    let _ = writeln!(out, "================================================================================");

    let path = report_file_path();
    fs::write(&path, out).map_err(|e| format!("写入诊断报告失败: {e}"))?;

    // Open automatically with default text viewer (Notepad, etc.)
    unsafe {
        let op: Vec<u16> = "open\0".encode_utf16().collect();
        let file_w: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let _ = ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(file_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }

    Ok(path)
}
