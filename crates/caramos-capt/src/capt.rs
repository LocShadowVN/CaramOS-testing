#![forbid(unsafe_code)]

use serde::Serialize;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const DEFAULT_VID: u16 = 0x04A9;
pub const DEFAULT_PID: u16 = 0x2676;
pub const DEFAULT_BCD: u16 = 0x0100;
pub const DEFAULT_MODEL: &str = "LBP2900";
pub const DEFAULT_SERIAL: &str = "0000A1B2C3D4";
pub const DEFAULT_BUSID: &str = "1-1";

pub const INPUT_STATUS_READY: [u8; 18] = [
    0x00, 0x10, 0x00, 0xD0, 0x00, 0x0C, 0xF6, 0x09, 0x68, 0x10, 0x96, 0x00, 0xFD, 0x01, 0x00, 0x00,
    0x00, 0x00,
];

pub const PRINTER_INFO_HEAD: [u8; 20] = [
    0x00, 0x0B, 0x31, 0x2A, 0x01, 0x01, 0xF0, 0xFF, 0x40, 0x00, 0x04, 0x00, 0x41, 0x00, 0x01, 0x00,
    0x00, 0x00, 0x00, 0x00,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusStyle {
    Hybrid,
    Specs,
    Capture,
    JobActive,
}

impl StatusStyle {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "specs" => Self::Specs,
            "capture" => Self::Capture,
            "jobactive" | "job-active" | "job_active" => Self::JobActive,
            _ => Self::Hybrid,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FaultInjection {
    pub out_of_paper: bool,
    pub paper_jam: bool,
    pub force_offline: bool,
}

#[derive(Debug, Clone)]
pub struct CaptConfig {
    pub vid: u16,
    pub pid: u16,
    pub model: String,
    pub serial: String,
    pub busid: String,
    pub status_style: StatusStyle,
    pub print_delay: Duration,
    pub out_dir: Option<PathBuf>,
    pub faults: FaultInjection,
}

impl Default for CaptConfig {
    fn default() -> Self {
        Self {
            vid: DEFAULT_VID,
            pid: DEFAULT_PID,
            model: DEFAULT_MODEL.to_string(),
            serial: DEFAULT_SERIAL.to_string(),
            busid: DEFAULT_BUSID.to_string(),
            status_style: StatusStyle::Hybrid,
            print_delay: Duration::from_millis(50),
            out_dir: None,
            faults: FaultInjection::default(),
        }
    }
}

impl CaptConfig {
    pub fn ieee1284_device_id(&self) -> String {
        format!(
            "MFG:Canon;MDL:{m};CMD:CAPT;VER:2.1;CLS:PRINTER;DES:Canon {m}",
            m = self.model
        )
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PageMeta {
    pub params: String,
    pub hiscoa: String,
    pub margin_w: Option<u16>,
    pub margin_h: Option<u16>,
    pub line_size: Option<u16>,
    pub lines: Option<u16>,
    pub paper_w: Option<u16>,
    pub paper_h: Option<u16>,
    pub size_code: Option<u8>,
    pub toner_density: Option<u8>,
    pub paper_type: Option<u8>,
    pub toner_save: Option<u8>,
    pub chunks: usize,
    pub bytes: usize,
    pub job: u16,
    pub page_in_job: u16,
}

#[derive(Debug, Clone)]
struct ActivePage {
    meta: PageMeta,
    data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct SavedPage {
    pub index: usize,
    pub meta: PageMeta,
    pub data: Vec<u8>,
    pub base_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub tag: &'static str,
    pub text: String,
}

pub fn command_name(cmd: u16) -> &'static str {
    match cmd {
        0xA0A0 => "Nop",
        0xA0A1 => "GetInputStatus",
        0xA0A7 => "A0A7",
        0xA0A8 => "GetExtendedStatus",
        0xA1A0 => "GetIEEE1284ID",
        0xA1A1 => "GetPrinterInfo",
        0xA2A0 => "ReserveUnit",
        0xA3A2 => "Start0",
        0xC0A0 => "VideoData",
        0xC0A4 => "BlackEnd",
        0xD0A0 => "BeginPage",
        0xD0A1 => "BeginData",
        0xD0A2 => "EndPage",
        0xD0A4 => "BlackPlane",
        0xD0A9 => "Multi",
        0xE0A0 => "GetBasicStatus",
        0xE0A2 => "ClearError",
        0xE0A3 => "ClearMisPrint",
        0xE0A4 => "DiscardData",
        0xE0A5 => "GoOnline",
        0xE0A6 => "GoOffline",
        0xE0A7 => "StartPrint",
        0xE0A9 => "ReleaseUnit",
        0xE0BA => "SetPowerDown",
        0xE1A1 => "SetJobInfo2",
        0xE1A2 => "SetLEDStatus",
        _ => "UNKNOWN",
    }
}

pub fn encode_packet(cmd: u16, payload: &[u8]) -> Vec<u8> {
    let total = u16::try_from(4usize.saturating_add(payload.len())).unwrap_or(u16::MAX);
    let mut out = Vec::with_capacity(usize::from(total));
    out.extend_from_slice(&cmd.to_le_bytes());
    out.extend_from_slice(&total.to_le_bytes());
    let body_len = usize::from(total).saturating_sub(4);
    out.extend_from_slice(&payload[..body_len.min(payload.len())]);
    out
}

pub fn is_capt_lead_byte(hi: u8) -> bool {
    matches!(hi >> 4, 0xA | 0xC | 0xD | 0xE)
}

fn read_u16_le(slice: &[u8], off: usize) -> Option<u16> {
    let pair: [u8; 2] = slice.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(pair))
}

fn write_u16_le(dst: &mut [u8], off: usize, val: u16) {
    if let Some(slot) = dst.get_mut(off..off + 2) {
        slot.copy_from_slice(&val.to_le_bytes());
    }
}

pub struct CaptState {
    pub config: CaptConfig,
    pub inbuf: Vec<u8>,
    pub outq: VecDeque<Vec<u8>>,
    timers: Vec<(Instant, u16)>,
    pub logs: Vec<LogEntry>,
    pub saved_pages: Vec<SavedPage>,
    pub junk_packets: usize,
    pub proto_errors: usize,
    pub offline: bool,
    pub reserved: bool,
    pub printing: u16,
    pub dec: u16,
    pub prt: u16,
    pub out: u16,
    pub done: u16,
    pub recv: u16,
    pub pages_in_job: u16,
    pub job: u16,
    pub online_count: u32,
    pub xchanged: bool,
    page: Option<ActivePage>,
}

impl CaptState {
    pub fn new(config: CaptConfig) -> Self {
        let mut s = Self {
            config,
            inbuf: Vec::new(),
            outq: VecDeque::new(),
            timers: Vec::new(),
            logs: Vec::new(),
            saved_pages: Vec::new(),
            junk_packets: 0,
            proto_errors: 0,
            offline: false,
            reserved: false,
            printing: 0,
            dec: 0,
            prt: 0,
            out: 0,
            done: 0,
            recv: 0,
            pages_in_job: 0,
            job: 0,
            online_count: 0,
            xchanged: true,
            page: None,
        };
        s.reset();
        s
    }

    pub fn reset(&mut self) {
        self.offline = self.config.faults.force_offline;
        self.reserved = false;
        self.printing = 0;
        self.dec = 0;
        self.prt = 0;
        self.out = 0;
        self.done = 0;
        self.recv = 0;
        self.pages_in_job = 0;
        self.xchanged = true;
        self.page = None;
    }

    pub fn log(&mut self, tag: &'static str, text: impl Into<String>) {
        self.logs.push(LogEntry {
            tag,
            text: text.into(),
        });
    }

    pub fn soft_reset(&mut self) {
        self.log("USB", "SOFT_RESET: buffers flushed");
        self.inbuf.clear();
        self.outq.clear();
    }

    pub fn feed(&mut self, data: &[u8]) {
        if self.inbuf.is_empty() {
            if let Some(&hi) = data.get(1) {
                if !is_capt_lead_byte(hi) {
                    self.junk_packets = self.junk_packets.saturating_add(1);
                    let preview = String::from_utf8_lossy(&data[..data.len().min(64)]);
                    self.log(
                        "JUNK",
                        format!("{} bytes that are not CAPT: {:?}", data.len(), preview),
                    );
                    return;
                }
            }
        }
        self.inbuf.extend_from_slice(data);
        while self.inbuf.len() >= 4 {
            let Some(cmd) = read_u16_le(&self.inbuf, 0) else {
                break;
            };
            let Some(size) = read_u16_le(&self.inbuf, 2) else {
                break;
            };
            let size_usize = usize::from(size);
            if size_usize < 4 {
                self.proto_errors = self.proto_errors.saturating_add(1);
                let sample = hex::encode(&self.inbuf[..self.inbuf.len().min(32)]);
                self.log(
                    "PROTO",
                    format!(
                        "bad packet size {} for {:04X}; dropped {} bytes: {}",
                        size,
                        cmd,
                        self.inbuf.len(),
                        sample
                    ),
                );
                self.inbuf.clear();
                return;
            }
            if self.inbuf.len() < size_usize {
                return;
            }
            let payload: Vec<u8> = self.inbuf.drain(..size_usize).skip(4).collect();
            self.command(cmd, &payload);
        }
    }

    pub fn pop_out(&mut self, max_len: usize) -> Option<Vec<u8>> {
        let mut msg = self.outq.pop_front()?;
        if msg.len() > max_len {
            let rest = msg.split_off(max_len);
            self.outq.push_front(rest);
        }
        Some(msg)
    }

    pub fn tick(&mut self) {
        let now = Instant::now();
        let mut remaining = Vec::with_capacity(self.timers.len());
        let mut due = Vec::new();
        for (when, page_num) in self.timers.drain(..) {
            if when <= now {
                due.push(page_num);
            } else {
                remaining.push((when, page_num));
            }
        }
        self.timers = remaining;
        for page_num in due {
            self.printing = self.printing.saturating_sub(1);
            self.out = page_num;
            self.done = page_num;
            self.xchanged = true;
            self.log("PAGE", format!("page {} delivered", page_num));
        }
    }

    pub fn has_pending_timers(&self) -> bool {
        !self.timers.is_empty()
    }

    pub fn status_byte_0(&self) -> u8 {
        let mut v: u8 = 0;
        match self.config.status_style {
            StatusStyle::Specs | StatusStyle::Hybrid => {
                if !self.reserved {
                    v |= 0x40;
                }
                if self.printing == 0 {
                    v |= 0x01;
                }
            }
            StatusStyle::JobActive => {
                if !self.reserved {
                    v |= 0x40;
                } else {
                    v |= 0x10;
                }
                if self.printing > 0 {
                    v |= 0x04;
                } else {
                    v |= 0x01;
                }
            }
            StatusStyle::Capture => {
                if self.printing > 0 {
                    v |= 0x04;
                }
            }
        }
        if self.offline || self.config.faults.force_offline {
            v |= 0x10;
        }
        v
    }

    pub fn status_byte_1(&self) -> u8 {
        let mut v = 0x88 | if self.xchanged { 0x01 } else { 0x00 };
        if self.config.faults.out_of_paper {
            v |= 0x04;
        }
        if self.config.faults.paper_jam {
            v |= 0x02;
        }
        v
    }

    pub fn basic_status(&self) -> [u8; 8] {
        [
            self.status_byte_0(),
            self.status_byte_1(),
            0,
            0,
            0x0F,
            0,
            0,
            0,
        ]
    }

    pub fn ext_status(&self) -> [u8; 52] {
        let mut b = [0u8; 52];
        b[0] = self.status_byte_0();
        b[1] = self.status_byte_1() & !0x01;
        b[4] = 0x0F;
        b[8] = if self.printing > 0 { 0x04 } else { 0x00 };
        b[10] = if self.config.faults.out_of_paper {
            0x00
        } else {
            0x80
        };
        if self.config.faults.paper_jam {
            b[9] |= 0x01;
        }
        write_u16_le(&mut b, 14, self.dec);
        write_u16_le(&mut b, 16, self.prt);
        write_u16_le(&mut b, 18, self.out);
        write_u16_le(&mut b, 20, self.done);
        if self.config.status_style == StatusStyle::Specs {
            write_u16_le(&mut b, 24, 0x0050);
            b[32] = 0x55;
            b[33] = (self.online_count & 0xFF) as u8;
        }
        write_u16_le(&mut b, 28, self.job);
        write_u16_le(&mut b, 34, self.recv);
        write_u16_le(&mut b, 40, self.pages_in_job);
        b
    }

    fn enqueue_reply(&mut self, cmd: u16, payload: &[u8]) {
        let msg = encode_packet(cmd, payload);
        self.log(
            "D>H",
            format!(
                "{:04X} {} {}",
                cmd,
                command_name(cmd),
                hex::encode(&payload[..payload.len().min(40)])
            ),
        );
        // Máy in thật tách 6 byte đầu và phần còn lại thành 2 lần truyền bulk-IN.
        if msg.len() > 6 {
            self.outq.push_back(msg[..6].to_vec());
            self.outq.push_back(msg[6..].to_vec());
        } else {
            self.outq.push_back(msg);
        }
    }

    fn current_page_mut(&mut self) -> &mut ActivePage {
        let job = self.job;
        self.page.get_or_insert_with(|| ActivePage {
            meta: PageMeta {
                params: String::new(),
                hiscoa: String::new(),
                margin_w: None,
                margin_h: None,
                line_size: None,
                lines: None,
                paper_w: None,
                paper_h: None,
                size_code: None,
                toner_density: None,
                paper_type: None,
                toner_save: None,
                chunks: 0,
                bytes: 0,
                job,
                page_in_job: 0,
            },
            data: Vec::new(),
        })
    }

    fn begin_page(&mut self, p: &[u8]) {
        self.page = None;
        let params_hex = hex::encode(p);
        let parsed = if p.len() >= 34 {
            Some((
                read_u16_le(p, 22),
                read_u16_le(p, 24),
                read_u16_le(p, 26),
                read_u16_le(p, 28),
                read_u16_le(p, 30),
                read_u16_le(p, 32),
                p.get(4).copied(),
                p.get(8).copied(),
                p.get(12).copied(),
                p.get(19).copied(),
            ))
        } else {
            None
        };
        let pg = self.current_page_mut();
        pg.meta.params = params_hex;
        if let Some((mw, mh, ls, nl, pw, ph, sc, td, pt, ts)) = parsed {
            pg.meta.margin_w = mw;
            pg.meta.margin_h = mh;
            pg.meta.line_size = ls;
            pg.meta.lines = nl;
            pg.meta.paper_w = pw;
            pg.meta.paper_h = ph;
            pg.meta.size_code = sc;
            pg.meta.toner_density = td;
            pg.meta.paper_type = pt;
            pg.meta.toner_save = ts;
            self.log(
                "PAGE",
                format!(
                    "begin: {}x{} px, paper {}x{}, size code {:02x}",
                    ls.unwrap_or(0) * 8,
                    nl.unwrap_or(0),
                    pw.unwrap_or(0),
                    ph.unwrap_or(0),
                    sc.unwrap_or(0)
                ),
            );
        }
    }

    fn end_page(&mut self) {
        let mut pg = self.page.take().unwrap_or_else(|| ActivePage {
            meta: PageMeta {
                params: String::new(),
                hiscoa: String::new(),
                margin_w: None,
                margin_h: None,
                line_size: None,
                lines: None,
                paper_w: None,
                paper_h: None,
                size_code: None,
                toner_density: None,
                paper_type: None,
                toner_save: None,
                chunks: 0,
                bytes: 0,
                job: self.job,
                page_in_job: 0,
            },
            data: Vec::new(),
        });
        self.recv = self.recv.wrapping_add(1);
        self.dec = self.recv;
        self.pages_in_job = self.pages_in_job.wrapping_add(1);
        self.xchanged = true;
        pg.meta.bytes = pg.data.len();
        pg.meta.job = self.job;
        pg.meta.page_in_job = self.dec;
        let index = self.saved_pages.len() + 1;

        let base_path = self.config.out_dir.as_ref().map(|dir| {
            let _ = fs::create_dir_all(dir);
            let base = dir.join(format!("page-{:03}", index));
            let _ = fs::write(base.with_extension("capt"), &pg.data);
            if let Ok(json) = serde_json::to_string_pretty(&pg.meta) {
                let _ = fs::write(base.with_extension("json"), json);
            }
            base
        });

        self.log(
            "PAGE",
            format!(
                "page {} of job {} received: {} bytes in {} chunk(s)",
                self.dec, self.job, pg.meta.bytes, pg.meta.chunks
            ),
        );
        self.saved_pages.push(SavedPage {
            index,
            meta: pg.meta,
            data: pg.data,
            base_path,
        });
    }

    pub fn persist_log_line(path: &Path, entry: &LogEntry) {
        use std::io::Write;
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{:5} {}", entry.tag, entry.text);
        }
    }

    pub fn command(&mut self, cmd: u16, p: &[u8]) {
        let name = command_name(cmd);
        if cmd != 0xC0A0 {
            self.log(
                "H>D",
                format!(
                    "{:04X} {} len={} {}",
                    cmd,
                    name,
                    p.len(),
                    hex::encode(&p[..p.len().min(48)])
                ),
            );
        }
        match cmd {
            0xD0A9 => {
                let mut off = 0usize;
                while off + 4 <= p.len() {
                    let Some(c) = read_u16_le(p, off) else {
                        break;
                    };
                    let Some(s) = read_u16_le(p, off + 2) else {
                        break;
                    };
                    let s_usize = usize::from(s);
                    if s_usize < 4 || off + s_usize > p.len() {
                        break;
                    }
                    self.command(c, &p[off + 4..off + s_usize]);
                    off += s_usize;
                }
                return;
            }
            0xD0A0 => {
                self.begin_page(p);
                return;
            }
            0xD0A4 => {
                self.current_page_mut().meta.hiscoa = hex::encode(p);
                return;
            }
            0xD0A1 | 0xD0A2 => return,
            0xC0A0 => {
                let pg = self.current_page_mut();
                pg.data.extend_from_slice(p);
                pg.meta.chunks = pg.meta.chunks.saturating_add(1);
                return;
            }
            0xC0A4 => {
                self.end_page();
                return;
            }
            _ => {}
        }

        if !matches!(cmd & 0xF000, 0xA000 | 0xE000) {
            self.log(
                "NOTE",
                format!("{:04X}: unknown command without reply", cmd),
            );
            return;
        }

        let payload: Vec<u8> = match cmd {
            0xE0A0 => self.basic_status().to_vec(),
            0xA0A8 => {
                let ext = self.ext_status();
                self.xchanged = false;
                ext.to_vec()
            }
            0xA0A1 => {
                if self.config.faults.out_of_paper {
                    let mut buf = vec![0u8; 18];
                    buf[1] = 0x00;
                    buf
                } else if self.config.status_style == StatusStyle::Specs {
                    let mut buf = vec![0u8; 18];
                    buf[1] = 0x10;
                    buf
                } else {
                    INPUT_STATUS_READY.to_vec()
                }
            }
            0xA1A1 => {
                let mut info = Vec::with_capacity(52);
                info.extend_from_slice(&PRINTER_INFO_HEAD);
                info.resize(52, 0);
                info
            }
            0xA1A0 => {
                let raw = self.config.ieee1284_device_id();
                let bytes = raw.as_bytes();
                let len = u16::try_from(bytes.len() + 2).unwrap_or(u16::MAX);
                let mut frame = Vec::with_capacity(usize::from(len));
                frame.extend_from_slice(&len.to_be_bytes());
                frame.extend_from_slice(bytes);
                self.log("D>H", "A1A0 raw IEEE 1284 ID");
                self.outq.push_back(frame);
                return;
            }
            0xA0A7 => vec![0u8; 136],
            0xA2A0 => {
                self.reset();
                self.reserved = true;
                self.job = (self.job % 0xFFFF) + 1;
                self.log("JOB", format!("unit reserved, job {}", self.job));
                let mut buf = vec![0u8; 4];
                write_u16_le(&mut buf, 2, self.job);
                buf
            }
            0xE1A1 => {
                let flag = p.get(16).copied();
                let what = match flag {
                    Some(1) => "start",
                    Some(2) => "continue",
                    Some(3) => "end (Linux)",
                    Some(4) => "abort",
                    Some(6) => "end",
                    _ => "other",
                };
                self.log("JOB", format!("job info: {}", what));
                vec![0, 0]
            }
            0xE0A5 => {
                self.offline = false;
                self.online_count = self.online_count.saturating_add(1);
                self.xchanged = true;
                vec![0, 0]
            }
            0xE0A6 => {
                self.offline = true;
                self.xchanged = true;
                vec![0, 0]
            }
            0xE0A2 => {
                self.config.faults.paper_jam = false;
                self.xchanged = true;
                vec![0, 0]
            }
            0xE0A4 => {
                self.page = None;
                vec![0, 0]
            }
            0xE0A7 => {
                let n = read_u16_le(p, 0).unwrap_or(self.dec);
                self.prt = n;
                self.printing = self.printing.saturating_add(1);
                self.xchanged = true;
                self.log("PAGE", format!("StartPrint page {}", n));
                self.timers
                    .push((Instant::now() + self.config.print_delay, n));
                vec![0, 0]
            }
            0xE0A9 => {
                self.reserved = false;
                self.xchanged = true;
                self.log(
                    "JOB",
                    format!("unit released after {} printed page(s)", self.done),
                );
                vec![0, 0]
            }
            _ => {
                self.log(
                    "NOTE",
                    format!("{:04X}: unknown command, replied 00 00", cmd),
                );
                vec![0, 0]
            }
        };
        self.enqueue_reply(cmd, &payload);
    }
}
