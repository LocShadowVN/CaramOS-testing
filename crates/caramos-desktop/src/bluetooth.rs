//! Bộ quản lý Bluetooth thuần Rust cho CaramOS Settings (`--page bluetooth`),
//! thay thế hoàn toàn `blueman` / `blueman-applet` (Python3 + GTK3) bằng giao tiếp trực tiếp
//! với BlueZ (`bluetoothctl`), `/sys/class/bluetooth` và `/sys/class/rfkill` (0 MiB RAM nền).

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

const SYS_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluetoothDevice {
    pub mac: String,
    pub name: String,
    pub paired: bool,
    pub trusted: bool,
    pub connected: bool,
    pub icon: String,
    pub battery_percent: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluetoothState {
    pub adapter_present: bool,
    pub bluez_available: bool,
    pub powered: bool,
    pub soft_blocked: bool,
    pub controller_name: String,
    pub controller_mac: String,
    pub devices: Vec<BluetoothDevice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtDeviceAction {
    PairAndConnect,
    Connect,
    Disconnect,
    Trust,
    Remove,
}

pub fn validate_bt_mac(mac: &str) -> bool {
    let parts: Vec<&str> = mac.trim().split(':').collect();
    parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn run_bt_cmd(bin: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(bin)
        .env("PATH", SYS_PATH)
        .env("LC_ALL", "C")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Không chạy được {}: {}", bin, e))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        Ok(stdout)
    } else {
        Err(if !stderr.is_empty() {
            stderr
        } else if !stdout.trim().is_empty() {
            stdout.trim().to_string()
        } else {
            format!("Lệnh {} thất bại (mã {:?})", bin, out.status.code())
        })
    }
}

fn has_sysfs_bt_adapter() -> bool {
    fs::read_dir("/sys/class/bluetooth")
        .ok()
        .map(|rd| rd.flatten().next().is_some())
        .unwrap_or(false)
}

fn is_bt_rfkill_soft_blocked() -> bool {
    let Ok(rd) = fs::read_dir("/sys/class/rfkill") else {
        return false;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        let kind = fs::read_to_string(p.join("type")).unwrap_or_default();
        if kind.trim() == "bluetooth" {
            let soft = fs::read_to_string(p.join("soft")).unwrap_or_default();
            if soft.trim() == "1" {
                return true;
            }
        }
    }
    false
}

pub fn parse_bluetoothctl_show(raw: &str) -> (bool, String, String, bool) {
    let mut has_ctrl = false;
    let mut mac = String::new();
    let mut name = String::new();
    let mut powered = false;

    for line in raw.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Controller ") {
            has_ctrl = true;
            if let Some(addr) = rest.split_whitespace().next() {
                if validate_bt_mac(addr) {
                    mac = addr.to_string();
                }
            }
        } else if let Some(v) = t.strip_prefix("Alias:") {
            name = v.trim().to_string();
        } else if let Some(v) = t.strip_prefix("Name:") {
            if name.is_empty() {
                name = v.trim().to_string();
            }
        } else if let Some(v) = t.strip_prefix("Powered:") {
            powered = v.trim().eq_ignore_ascii_case("yes");
        }
    }
    (has_ctrl, name, mac, powered)
}

pub fn parse_bluetoothctl_devices(raw: &str) -> Vec<(String, String)> {
    let mut list = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        let Some(rest) = t.strip_prefix("Device ") else {
            continue;
        };
        let mut parts = rest.splitn(2, ' ');
        let Some(mac) = parts.next().map(str::trim) else {
            continue;
        };
        if !validate_bt_mac(mac) {
            continue;
        }
        let name = parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(mac)
            .to_string();
        list.push((mac.to_string(), name));
    }
    list
}

pub fn parse_bluetoothctl_info(mac: &str, fallback_name: &str, raw: &str) -> BluetoothDevice {
    let mut name = fallback_name.to_string();
    let mut paired = false;
    let mut trusted = false;
    let mut connected = false;
    let mut icon = String::new();
    let mut battery_percent = None;

    for line in raw.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("Alias:") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                name = trimmed.to_string();
            }
        } else if let Some(v) = t.strip_prefix("Paired:") {
            paired = v.trim().eq_ignore_ascii_case("yes");
        } else if let Some(v) = t.strip_prefix("Trusted:") {
            trusted = v.trim().eq_ignore_ascii_case("yes");
        } else if let Some(v) = t.strip_prefix("Connected:") {
            connected = v.trim().eq_ignore_ascii_case("yes");
        } else if let Some(v) = t.strip_prefix("Icon:") {
            icon = v.trim().to_string();
        } else if let Some(v) = t.strip_prefix("Battery Percentage:") {
            // Định dạng BlueZ: `0x5a (90)`
            if let Some(start) = v.find('(') {
                if let Some(end) = v.find(')') {
                    if let Some(num_s) = v.get(start.saturating_add(1)..end) {
                        if let Ok(pct) = num_s.trim().parse::<u8>() {
                            battery_percent = Some(pct.min(100));
                        }
                    }
                }
            }
        }
    }

    BluetoothDevice {
        mac: mac.to_string(),
        name,
        paired,
        trusted,
        connected,
        icon,
        battery_percent,
    }
}

pub fn device_icon_name(bt_icon: &str) -> &'static str {
    match bt_icon {
        "audio-headset" | "audio-headphones" => "audio-headphones-symbolic",
        "audio-card" | "audio-speakers" => "audio-speakers-symbolic",
        "input-keyboard" => "input-keyboard-symbolic",
        "input-mouse" => "input-mouse-symbolic",
        "input-gaming" => "input-gaming-symbolic",
        "phone" => "phone-symbolic",
        "computer" => "computer-symbolic",
        _ => "bluetooth-active-symbolic",
    }
}

pub fn probe_bluetooth_state() -> BluetoothState {
    let bluez_available = Path::new("/usr/bin/bluetoothctl").is_file();
    let sysfs_present = has_sysfs_bt_adapter();
    let soft_blocked = is_bt_rfkill_soft_blocked();

    if !bluez_available {
        return BluetoothState {
            adapter_present: sysfs_present,
            bluez_available: false,
            powered: false,
            soft_blocked,
            controller_name: String::new(),
            controller_mac: String::new(),
            devices: Vec::new(),
        };
    }

    let show_raw = run_bt_cmd("bluetoothctl", &["show"]).unwrap_or_default();
    let (has_ctrl, controller_name, controller_mac, powered) = parse_bluetoothctl_show(&show_raw);
    let adapter_present = sysfs_present || has_ctrl;

    let mut devices = Vec::new();
    if adapter_present {
        let dev_raw = run_bt_cmd("bluetoothctl", &["devices"]).unwrap_or_default();
        for (mac, fallback_name) in parse_bluetoothctl_devices(&dev_raw) {
            let info_raw = run_bt_cmd("bluetoothctl", &["info", &mac]).unwrap_or_default();
            devices.push(parse_bluetoothctl_info(&mac, &fallback_name, &info_raw));
        }
        devices.sort_by(|a, b| {
            b.connected
                .cmp(&a.connected)
                .then(b.paired.cmp(&a.paired))
                .then(
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase()),
                )
        });
    }

    BluetoothState {
        adapter_present,
        bluez_available,
        powered,
        soft_blocked,
        controller_name,
        controller_mac,
        devices,
    }
}

pub fn set_bluetooth_power(enable: bool) -> Result<(), String> {
    if enable {
        let _ = run_bt_cmd("rfkill", &["unblock", "bluetooth"]);
        run_bt_cmd("bluetoothctl", &["power", "on"]).map(|_| ())
    } else {
        run_bt_cmd("bluetoothctl", &["power", "off"]).map(|_| ())
    }
}

pub fn scan_bluetooth_devices(secs: u64) -> Result<BluetoothState, String> {
    let clamped = secs.clamp(3, 15).to_string();
    let _ = run_bt_cmd("bluetoothctl", &["--timeout", &clamped, "scan", "on"]);
    Ok(probe_bluetooth_state())
}

pub fn run_bt_device_action(mac: &str, action: BtDeviceAction) -> Result<String, String> {
    if !validate_bt_mac(mac) {
        return Err(format!("Địa chỉ MAC Bluetooth không hợp lệ: '{}'", mac));
    }
    match action {
        BtDeviceAction::PairAndConnect => {
            let _ = run_bt_cmd("bluetoothctl", &["pair", mac]);
            let _ = run_bt_cmd("bluetoothctl", &["trust", mac]);
            run_bt_cmd("bluetoothctl", &["connect", mac])?;
            Ok("Đã ghép đôi và kết nối thiết bị".to_string())
        }
        BtDeviceAction::Connect => {
            run_bt_cmd("bluetoothctl", &["connect", mac])?;
            Ok("Đã kết nối thiết bị Bluetooth".to_string())
        }
        BtDeviceAction::Disconnect => {
            run_bt_cmd("bluetoothctl", &["disconnect", mac])?;
            Ok("Đã ngắt kết nối thiết bị".to_string())
        }
        BtDeviceAction::Trust => {
            run_bt_cmd("bluetoothctl", &["trust", mac])?;
            Ok("Đã đánh dấu tin cậy thiết bị".to_string())
        }
        BtDeviceAction::Remove => {
            run_bt_cmd("bluetoothctl", &["remove", mac])?;
            Ok("Đã quên thiết bị Bluetooth".to_string())
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn validates_mac_and_parses_bluez_outputs() {
        assert!(validate_bt_mac("AA:BB:CC:11:22:33"));
        assert!(!validate_bt_mac("AA:BB:CC;rm -rf"));
        assert!(!validate_bt_mac("not-a-mac"));

        let show = "Controller 10:20:30:40:50:60 (public)\n\tName: caramos\n\tAlias: CaramOS-PC\n\tPowered: yes\n";
        let (has, name, mac, powered) = parse_bluetoothctl_show(show);
        assert!(has);
        assert_eq!(name, "CaramOS-PC");
        assert_eq!(mac, "10:20:30:40:50:60");
        assert!(powered);

        let devs = "Device AA:BB:CC:11:22:33 Sony WH-1000XM4\nDevice INVALID bad\n";
        let list = parse_bluetoothctl_devices(devs);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].0, "AA:BB:CC:11:22:33");

        let info = "\tAlias: Sony XM4\n\tIcon: audio-headphones\n\tPaired: yes\n\tTrusted: yes\n\tConnected: yes\n\tBattery Percentage: 0x55 (85)\n";
        let parsed = parse_bluetoothctl_info("AA:BB:CC:11:22:33", "fallback", info);
        assert_eq!(parsed.name, "Sony XM4");
        assert!(parsed.paired && parsed.trusted && parsed.connected);
        assert_eq!(parsed.battery_percent, Some(85));
        assert_eq!(device_icon_name(&parsed.icon), "audio-headphones-symbolic");
    }
}
