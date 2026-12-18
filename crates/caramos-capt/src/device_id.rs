#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use thiserror::Error;

/// 5 mẫu máy in Canon CAPT được `printer-driver-captdriver` hỗ trợ khớp chính xác (status 0).
pub const EXPECTED_CAPTDRIVER_PRINTERS: &[(&str, &str)] = &[
    ("LBP2900", "CanonLBP-2900-3000.ppd"),
    ("LBP3010/LBP3018/LBP3050", "CanonLBP-3010-3018-3050.ppd"),
    ("LBP6000/LBP6018", "CanonLBP-6000.ppd"),
    ("LBP3000", "CanonLBP-3000.ppd"),
    ("LBP3100/LBP3108/LBP3150", "CanonLBP-3100-3108-3150.ppd"),
];

#[derive(Debug, Error)]
pub enum DeviceIdError {
    #[error("Không đọc được thư mục PPD '{0}': {1}")]
    Io(String, #[source] std::io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PpdRecord {
    pub file_name: String,
    pub device_id: Option<String>,
    pub model_name: Option<String>,
    pub short_nick_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatchStatus {
    Exact = 0,
    Close = 1,
    Generic = 2,
    None = 3,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchResult {
    pub status: MatchStatus,
    pub ppd_file: Option<String>,
}

pub fn parse_ieee1284_id(raw: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for part in raw.split(';') {
        let trimmed = part.trim();
        let Some((k, v)) = trimmed.split_once(':') else {
            continue;
        };
        let key = match k.trim().to_ascii_uppercase().as_str() {
            "MANUFACTURER" => "MFG".to_string(),
            "MODEL" => "MDL".to_string(),
            "COMMAND SET" => "CMD".to_string(),
            "DESCRIPTION" => "DES".to_string(),
            "CLASS" => "CLS".to_string(),
            other => other.to_string(),
        };
        map.insert(key, v.trim().to_string());
    }
    map
}

fn extract_quoted_value(line: &str) -> Option<String> {
    let (_, rhs) = line.split_once(':')?;
    let trimmed = rhs.trim();
    let inner = trimmed.strip_prefix('"')?.strip_suffix('"')?;
    Some(inner.to_string())
}

pub fn parse_ppd_record(file_name: &str, content: &str) -> PpdRecord {
    let mut rec = PpdRecord {
        file_name: file_name.to_string(),
        device_id: None,
        model_name: None,
        short_nick_name: None,
    };
    for line in content.lines() {
        let t = line.trim();
        if t.starts_with("*1284DeviceID:") {
            rec.device_id = extract_quoted_value(t);
        } else if t.starts_with("*ModelName:") {
            rec.model_name = extract_quoted_value(t);
        } else if t.starts_with("*ShortNickName:") {
            rec.short_nick_name = extract_quoted_value(t);
        }
    }
    rec
}

pub fn load_ppd_dir(dir: &Path) -> Result<Vec<PpdRecord>, DeviceIdError> {
    let mut records = Vec::new();
    let rd = fs::read_dir(dir).map_err(|e| DeviceIdError::Io(dir.display().to_string(), e))?;
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("ppd") {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let content = fs::read_to_string(&path)
            .map_err(|e| DeviceIdError::Io(path.display().to_string(), e))?;
        records.push(parse_ppd_record(name, &content));
    }
    records.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    Ok(records)
}

pub fn match_ppd_for_device_id(records: &[PpdRecord], device_id: &str) -> MatchResult {
    let query = parse_ieee1284_id(device_id);
    let q_mfg = query.get("MFG").map(|s| s.to_ascii_lowercase());
    let q_mdl = query.get("MDL").map(|s| s.to_ascii_lowercase());
    let q_cmd = query.get("CMD").map(|s| s.to_ascii_lowercase());

    let mut best: Option<(MatchStatus, &str)> = None;
    for rec in records {
        let Some(ref ppd_id) = rec.device_id else {
            continue;
        };
        let parsed = parse_ieee1284_id(ppd_id);
        let p_mfg = parsed.get("MFG").map(|s| s.to_ascii_lowercase());
        let p_mdl = parsed.get("MDL").map(|s| s.to_ascii_lowercase());
        let p_cmd = parsed.get("CMD").map(|s| s.to_ascii_lowercase());

        if q_mfg.is_some() && q_mfg == p_mfg && q_mdl.is_some() && q_mdl == p_mdl {
            let status = if q_cmd.is_none() || p_cmd.is_none() || q_cmd == p_cmd {
                MatchStatus::Exact
            } else {
                MatchStatus::Close
            };
            if best.map(|(bs, _)| status < bs).unwrap_or(true) {
                best = Some((status, rec.file_name.as_str()));
            }
        }
    }

    match best {
        Some((status, file)) => MatchResult {
            status,
            ppd_file: Some(file.to_string()),
        },
        None => MatchResult {
            status: MatchStatus::None,
            ppd_file: None,
        },
    }
}

pub fn verify_captdriver_ppds(ppd_dir: &Path) -> Result<Vec<String>, DeviceIdError> {
    let records = load_ppd_dir(ppd_dir)?;
    let mut failures = Vec::new();
    for rec in &records {
        if let Some(ref sn) = rec.short_nick_name {
            if sn.len() > 31 {
                failures.push(format!(
                    "{}: ShortNickName quá 31 ký tự ({} bytes): {}",
                    rec.file_name,
                    sn.len(),
                    sn
                ));
            }
        }
    }
    for (mdl, expected) in EXPECTED_CAPTDRIVER_PRINTERS {
        let id = format!(
            "MFG:Canon;MDL:{m};CMD:CAPT;VER:2.1;CLS:PRINTER;DES:Canon {m}",
            m = mdl
        );
        let res = match_ppd_for_device_id(&records, &id);
        let ok = res.status == MatchStatus::Exact && res.ppd_file.as_deref() == Some(*expected);
        if !ok {
            failures.push(format!(
                "{}: mong đợi {} (Exact), nhận được {:?} ({:?})",
                mdl, expected, res.ppd_file, res.status
            ));
        }
    }
    Ok(failures)
}
