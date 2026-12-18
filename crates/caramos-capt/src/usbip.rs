#![forbid(unsafe_code)]

use crate::capt::{CaptConfig, CaptState, DEFAULT_BCD};
use std::collections::VecDeque;
use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;

pub const USBIP_VERSION: u16 = 0x0111;
pub const OP_REQ_IMPORT: u16 = 0x8003;
pub const OP_REP_IMPORT: u16 = 0x0003;
pub const OP_REQ_DEVLIST: u16 = 0x8005;
pub const OP_REP_DEVLIST: u16 = 0x0005;
pub const USBIP_CMD_SUBMIT: u32 = 1;
pub const USBIP_CMD_UNLINK: u32 = 2;
pub const USBIP_RET_SUBMIT: u32 = 3;
pub const USBIP_RET_UNLINK: u32 = 4;
pub const EPIPE: i32 = -32;
pub const ECONNRESET: i32 = -104;
pub const VHCI_DIR: &str = "/sys/devices/platform/vhci_hcd.0";

#[derive(Debug, Error)]
pub enum UsbipError {
    #[error("Lỗi IO: {0}")]
    Io(#[from] io::Error),
    #[error("{0}")]
    Protocol(String),
}

pub struct VirtualUsbDevice {
    pub capt: CaptState,
    pub active_config: u8,
}

impl VirtualUsbDevice {
    pub fn new(config: CaptConfig) -> Self {
        Self {
            capt: CaptState::new(config),
            active_config: 0,
        }
    }

    pub fn descriptor(&self, dtype: u8, index: u8) -> Option<Vec<u8>> {
        let cfg = &self.capt.config;
        match dtype {
            1 => {
                let mut d = Vec::with_capacity(18);
                d.extend_from_slice(&[18, 1]);
                d.extend_from_slice(&0x0200u16.to_le_bytes());
                d.extend_from_slice(&[0, 0, 0, 64]);
                d.extend_from_slice(&cfg.vid.to_le_bytes());
                d.extend_from_slice(&cfg.pid.to_le_bytes());
                d.extend_from_slice(&DEFAULT_BCD.to_le_bytes());
                d.extend_from_slice(&[1, 2, 3, 1]);
                Some(d)
            }
            2 => {
                let mut body = Vec::with_capacity(23);
                body.extend_from_slice(&[9, 4, 0, 0, 2, 7, 1, 2, 0]);
                body.extend_from_slice(&[7, 5, 0x01, 2]);
                body.extend_from_slice(&512u16.to_le_bytes());
                body.push(0);
                body.extend_from_slice(&[7, 5, 0x82, 2]);
                body.extend_from_slice(&512u16.to_le_bytes());
                body.push(0);
                let total = (9 + body.len()) as u16;
                let mut d = Vec::with_capacity(usize::from(total));
                d.extend_from_slice(&[9, 2]);
                d.extend_from_slice(&total.to_le_bytes());
                d.extend_from_slice(&[1, 1, 0, 0xC0, 1]);
                d.extend_from_slice(&body);
                Some(d)
            }
            3 => {
                if index == 0 {
                    return Some(vec![4, 3, 0x09, 0x04]);
                }
                let text = match index {
                    1 => "Canon",
                    2 => cfg.model.as_str(),
                    3 => cfg.serial.as_str(),
                    _ => return None,
                };
                let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
                let mut d = Vec::with_capacity(2 + utf16.len());
                d.push((2 + utf16.len()).min(255) as u8);
                d.push(3);
                d.extend_from_slice(&utf16[..utf16.len().min(253)]);
                Some(d)
            }
            6 => {
                let mut d = Vec::with_capacity(10);
                d.extend_from_slice(&[10, 6]);
                d.extend_from_slice(&0x0200u16.to_le_bytes());
                d.extend_from_slice(&[0, 0, 0, 64, 1, 0]);
                Some(d)
            }
            _ => None,
        }
    }

    pub fn control(&mut self, setup: &[u8; 8]) -> (i32, Vec<u8>) {
        let rt = setup[0];
        let req = setup[1];
        let value = u16::from_le_bytes([setup[2], setup[3]]);
        let length = usize::from(u16::from_le_bytes([setup[6], setup[7]]));
        let kind = (rt >> 5) & 3;
        let dir_in = (rt & 0x80) != 0;

        let mut status = EPIPE;
        let mut resp = Vec::new();
        match kind {
            0 => match (req, dir_in) {
                (6, true) => {
                    if let Some(d) = self.descriptor((value >> 8) as u8, (value & 0xFF) as u8) {
                        status = 0;
                        resp = d[..d.len().min(length)].to_vec();
                    }
                }
                (0, true) => {
                    status = 0;
                    let raw: &[u8] = if (rt & 0x1F) == 0 {
                        &[0x01, 0x00]
                    } else {
                        &[0x00, 0x00]
                    };
                    resp = raw[..raw.len().min(length)].to_vec();
                }
                (8, true) => {
                    status = 0;
                    if length > 0 {
                        resp.push(self.active_config);
                    }
                }
                (10, true) => {
                    status = 0;
                    if length > 0 {
                        resp.push(0);
                    }
                }
                (9, _) => {
                    self.active_config = (value & 0xFF) as u8;
                    status = 0;
                }
                (1 | 3 | 5 | 11, _) => status = 0,
                _ => {}
            },
            1 => match (req, dir_in) {
                (0, true) => {
                    let raw = self.capt.config.ieee1284_device_id();
                    let bytes = raw.as_bytes();
                    let total = u16::try_from(bytes.len() + 2).unwrap_or(u16::MAX);
                    let mut frame = Vec::with_capacity(usize::from(total));
                    frame.extend_from_slice(&total.to_be_bytes());
                    frame.extend_from_slice(bytes);
                    status = 0;
                    resp = frame[..frame.len().min(length)].to_vec();
                }
                (1, true) => {
                    status = 0;
                    if length > 0 {
                        let port_status = if self.capt.config.faults.out_of_paper {
                            0x30
                        } else if self.capt.config.faults.paper_jam {
                            0x10
                        } else {
                            0x18
                        };
                        resp.push(port_status);
                    }
                }
                (2, false) => {
                    self.capt.soft_reset();
                    status = 0;
                }
                _ => {}
            },
            _ => {}
        }
        if !(kind == 0 && req == 6) {
            self.capt.log(
                "USB",
                format!(
                    "control {} -> {} {}",
                    hex::encode(setup),
                    status,
                    hex::encode(&resp[..resp.len().min(16)])
                ),
            );
        }
        (status, resp)
    }

    pub fn usbip_device_record(&self) -> Vec<u8> {
        let cfg = &self.capt.config;
        let mut out = Vec::with_capacity(312);
        let mut path_buf = [0u8; 256];
        let sys_path = format!("/sys/devices/pci0000:00/0000:00:1d.0/usb1/{}", cfg.busid);
        let pb = sys_path.as_bytes();
        path_buf[..pb.len().min(255)].copy_from_slice(&pb[..pb.len().min(255)]);
        out.extend_from_slice(&path_buf);

        let mut bus_buf = [0u8; 32];
        let bb = cfg.busid.as_bytes();
        bus_buf[..bb.len().min(31)].copy_from_slice(&bb[..bb.len().min(31)]);
        out.extend_from_slice(&bus_buf);

        out.extend_from_slice(&1u32.to_be_bytes());
        out.extend_from_slice(&2u32.to_be_bytes());
        out.extend_from_slice(&3u32.to_be_bytes());
        out.extend_from_slice(&cfg.vid.to_be_bytes());
        out.extend_from_slice(&cfg.pid.to_be_bytes());
        out.extend_from_slice(&DEFAULT_BCD.to_be_bytes());
        out.extend_from_slice(&[0, 0, 0, 1, 1, 1]);
        out
    }

    pub fn handle_connection(
        &mut self,
        stream: &mut TcpStream,
        stop: &AtomicBool,
    ) -> io::Result<()> {
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut hdr = [0u8; 8];
        if stream.read_exact(&mut hdr).is_err() {
            return Ok(());
        }
        let code = u16::from_be_bytes([hdr[2], hdr[3]]);
        if code == OP_REQ_DEVLIST {
            let mut rep = Vec::with_capacity(12 + 312 + 4);
            rep.extend_from_slice(&USBIP_VERSION.to_be_bytes());
            rep.extend_from_slice(&OP_REP_DEVLIST.to_be_bytes());
            rep.extend_from_slice(&0u32.to_be_bytes());
            rep.extend_from_slice(&1u32.to_be_bytes());
            rep.extend_from_slice(&self.usbip_device_record());
            rep.extend_from_slice(&[7, 1, 2, 0]);
            stream.write_all(&rep)?;
        } else if code == OP_REQ_IMPORT {
            let mut busid_buf = [0u8; 32];
            stream.read_exact(&mut busid_buf)?;
            let requested = String::from_utf8_lossy(
                &busid_buf[..busid_buf.iter().position(|&b| b == 0).unwrap_or(32)],
            )
            .to_string();
            let mut rep = Vec::with_capacity(8 + 312);
            rep.extend_from_slice(&USBIP_VERSION.to_be_bytes());
            rep.extend_from_slice(&OP_REP_IMPORT.to_be_bytes());
            if requested == self.capt.config.busid {
                rep.extend_from_slice(&0u32.to_be_bytes());
                rep.extend_from_slice(&self.usbip_device_record());
                stream.write_all(&rep)?;
                self.capt.inbuf.clear();
                self.capt.outq.clear();
                self.run_urbs(stream, stop)?;
            } else {
                rep.extend_from_slice(&1u32.to_be_bytes());
                stream.write_all(&rep)?;
            }
        }
        Ok(())
    }

    fn run_urbs(&mut self, stream: &mut TcpStream, stop: &AtomicBool) -> io::Result<()> {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(20)));
        let mut pending: VecDeque<(u32, usize)> = VecDeque::new();
        self.capt.log("USB", "attached");

        while !stop.load(Ordering::Relaxed) {
            let mut hdr = [0u8; 48];
            match read_exact_or_timeout(stream, &mut hdr) {
                Ok(true) => {
                    let cmd = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
                    let seq = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
                    let direction = u32::from_be_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
                    let ep = u32::from_be_bytes([hdr[16], hdr[17], hdr[18], hdr[19]]);
                    match cmd {
                        USBIP_CMD_SUBMIT => {
                            let length = usize::try_from(u32::from_be_bytes([
                                hdr[24], hdr[25], hdr[26], hdr[27],
                            ]))
                            .unwrap_or(0);
                            let mut data = Vec::new();
                            if direction == 0 && length > 0 {
                                data.resize(length, 0);
                                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                                if stream.read_exact(&mut data).is_err() {
                                    break;
                                }
                                let _ = stream.set_read_timeout(Some(Duration::from_millis(20)));
                            }
                            if ep == 0 {
                                let mut setup = [0u8; 8];
                                setup.copy_from_slice(&hdr[40..48]);
                                let (st, resp) = self.control(&setup);
                                let actual = if direction != 0 {
                                    resp.len() as i32
                                } else if st == 0 {
                                    data.len() as i32
                                } else {
                                    0
                                };
                                write_ret_submit(stream, seq, st, actual, &resp)?;
                            } else if direction == 0 {
                                self.capt.feed(&data);
                                write_ret_submit(stream, seq, 0, data.len() as i32, &[])?;
                            } else {
                                pending.push_back((seq, length));
                            }
                        }
                        USBIP_CMD_UNLINK => {
                            let victim = u32::from_be_bytes([hdr[20], hdr[21], hdr[22], hdr[23]]);
                            let before = pending.len();
                            pending.retain(|(s, _)| *s != victim);
                            let st = if pending.len() < before {
                                ECONNRESET
                            } else {
                                0
                            };
                            write_ret_unlink(stream, seq, st)?;
                        }
                        _ => {
                            self.capt
                                .log("USB", format!("unknown USB/IP command {}; closing", cmd));
                            break;
                        }
                    }
                }
                Ok(false) => {}
                Err(_) => break,
            }

            self.capt.tick();
            while let Some((seq, length)) = pending.front().copied() {
                if let Some(chunk) = self.capt.pop_out(length) {
                    pending.pop_front();
                    write_ret_submit(stream, seq, 0, chunk.len() as i32, &chunk)?;
                } else {
                    break;
                }
            }
        }
        self.capt.log("USB", "detached");
        Ok(())
    }
}

fn read_exact_or_timeout(stream: &mut TcpStream, buf: &mut [u8]) -> io::Result<bool> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match stream.read(&mut buf[filled..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "peer closed connection",
                ))
            }
            Ok(n) => filled += n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if filled == 0 {
                    return Ok(false);
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

fn write_ret_submit(
    stream: &mut TcpStream,
    seq: u32,
    status: i32,
    actual: i32,
    data: &[u8],
) -> io::Result<()> {
    let mut out = Vec::with_capacity(48 + data.len());
    out.extend_from_slice(&USBIP_RET_SUBMIT.to_be_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&status.to_be_bytes());
    out.extend_from_slice(&actual.to_be_bytes());
    out.extend_from_slice(&0i32.to_be_bytes());
    out.extend_from_slice(&0i32.to_be_bytes());
    out.extend_from_slice(&0i32.to_be_bytes());
    out.extend_from_slice(&[0u8; 8]);
    out.extend_from_slice(data);
    stream.write_all(&out)
}

fn write_ret_unlink(stream: &mut TcpStream, seq: u32, status: i32) -> io::Result<()> {
    let mut out = Vec::with_capacity(48);
    out.extend_from_slice(&USBIP_RET_UNLINK.to_be_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&status.to_be_bytes());
    out.extend_from_slice(&[0u8; 24]);
    stream.write_all(&out)
}

pub fn bind_listener(host: &str, port: u16) -> Result<(TcpListener, SocketAddr), UsbipError> {
    let listener = TcpListener::bind((host, port))?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;
    Ok((listener, addr))
}

pub fn serve_loop(
    listener: TcpListener,
    config: CaptConfig,
    log_path: Option<&Path>,
    stop: Arc<AtomicBool>,
) -> Result<VirtualUsbDevice, UsbipError> {
    if let Some(ref dir) = config.out_dir {
        fs::create_dir_all(dir)?;
    }
    let mut dev = VirtualUsbDevice::new(config);
    let mut flushed = 0usize;
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = dev.handle_connection(&mut stream, &stop);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(UsbipError::Io(e)),
        }
        if let Some(lp) = log_path {
            while flushed < dev.capt.logs.len() {
                CaptState::persist_log_line(lp, &dev.capt.logs[flushed]);
                flushed += 1;
            }
        }
    }
    Ok(dev)
}

pub fn find_free_vhci_hs_port(status_text: &str) -> Option<u32> {
    for line in status_text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 3 && parts[0] == "hs" && parts[2] == "004" {
            if let Ok(port) = parts[1].parse::<u32>() {
                return Some(port);
            }
        }
    }
    None
}

#[cfg(unix)]
pub fn attach_vhci(host: &str, port: u16, busid: &str) -> Result<u32, UsbipError> {
    let mut stream = TcpStream::connect((host, port))?;
    let mut req = Vec::with_capacity(40);
    req.extend_from_slice(&USBIP_VERSION.to_be_bytes());
    req.extend_from_slice(&OP_REQ_IMPORT.to_be_bytes());
    req.extend_from_slice(&0u32.to_be_bytes());
    let mut bus_buf = [0u8; 32];
    let bb = busid.as_bytes();
    bus_buf[..bb.len().min(31)].copy_from_slice(&bb[..bb.len().min(31)]);
    req.extend_from_slice(&bus_buf);
    stream.write_all(&req)?;

    let mut hdr = [0u8; 8];
    stream.read_exact(&mut hdr)?;
    let status = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
    if status != 0 {
        return Err(UsbipError::Protocol(
            "Máy chủ USB/IP từ chối import thiết bị".to_string(),
        ));
    }
    let mut dev = [0u8; 312];
    stream.read_exact(&mut dev)?;
    let busnum = u32::from_be_bytes([dev[288], dev[289], dev[290], dev[291]]);
    let devnum = u32::from_be_bytes([dev[292], dev[293], dev[294], dev[295]]);
    let speed = u32::from_be_bytes([dev[296], dev[297], dev[298], dev[299]]);

    let status_text = fs::read_to_string(format!("{}/status", VHCI_DIR))?;
    let rhport = find_free_vhci_hs_port(&status_text)
        .ok_or_else(|| UsbipError::Protocol("Không còn cổng vhci high-speed trống".to_string()))?;
    let line = format!(
        "{} {} {} {}",
        rhport,
        stream.as_raw_fd(),
        (busnum << 16) | devnum,
        speed
    );
    fs::write(format!("{}/attach", VHCI_DIR), line)?;
    Ok(rhport)
}

pub fn detach_vhci(port: u32) -> Result<(), UsbipError> {
    fs::write(format!("{}/detach", VHCI_DIR), port.to_string())?;
    Ok(())
}
