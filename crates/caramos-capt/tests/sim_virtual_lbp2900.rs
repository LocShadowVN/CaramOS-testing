#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Bộ kiểm thử giả lập máy in Canon LBP2900 thật qua USB/IP TCP loopback,
//! giao thức CAPT, lỗi giấy/offline/PostScript rác, giải mã Hi-SCoA, khớp PPD IEEE 1284 và upstream diff.

use caramos_capt::capt::{
    encode_packet, CaptConfig, CaptState, FaultInjection, StatusStyle, DEFAULT_BUSID, DEFAULT_PID,
    DEFAULT_VID,
};
use caramos_capt::device_id::{
    match_ppd_for_device_id, parse_ieee1284_id, parse_ppd_record, verify_captdriver_ppds,
    MatchStatus,
};
use caramos_capt::hiscoa::{decode_hiscoa_page, render_saved_page, HiscoaParams};
use caramos_capt::upstream::{
    diff_states, next_upstream_version, parse_snapshot, render_snapshot, set_makefile_var,
    watched_with, MISSING_REF,
};
use caramos_capt::usbip::{
    bind_listener, find_free_vhci_hs_port, serve_loop, OP_REQ_DEVLIST, OP_REQ_IMPORT,
    USBIP_CMD_SUBMIT, USBIP_VERSION,
};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tempfile::tempdir;

fn build_submit_hdr(seq: u32, dir_in: bool, ep: u32, len: u32, setup: [u8; 8]) -> [u8; 48] {
    let mut h = [0u8; 48];
    h[0..4].copy_from_slice(&USBIP_CMD_SUBMIT.to_be_bytes());
    h[4..8].copy_from_slice(&seq.to_be_bytes());
    h[12..16].copy_from_slice(&(if dir_in { 1u32 } else { 0u32 }).to_be_bytes());
    h[16..20].copy_from_slice(&ep.to_be_bytes());
    h[24..28].copy_from_slice(&len.to_be_bytes());
    h[40..48].copy_from_slice(&setup);
    h
}

fn read_ret_submit(stream: &mut TcpStream, dir_in: bool) -> (u32, i32, Vec<u8>) {
    let mut h = [0u8; 48];
    stream.read_exact(&mut h).unwrap();
    let seq = u32::from_be_bytes([h[4], h[5], h[6], h[7]]);
    let status = i32::from_be_bytes([h[20], h[21], h[22], h[23]]);
    let actual = i32::from_be_bytes([h[24], h[25], h[26], h[27]]).max(0) as usize;
    let mut data = Vec::new();
    if dir_in && actual > 0 {
        data.resize(actual, 0);
        stream.read_exact(&mut data).unwrap();
    }
    (seq, status, data)
}

#[test]
fn simulates_usbip_devlist_import_and_full_capt_print_job() {
    let tmp = tempdir().unwrap();
    let (listener, addr) = bind_listener("127.0.0.1", 0).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let out_dir = tmp.path().join("pages");
    let cfg = CaptConfig {
        out_dir: Some(out_dir.clone()),
        print_delay: Duration::from_millis(15),
        ..CaptConfig::default()
    };

    let handle = thread::spawn(move || serve_loop(listener, cfg, None, stop_srv));

    // 1. OP_REQ_DEVLIST (0x8005)
    {
        let mut s = TcpStream::connect(addr).unwrap();
        let mut req = Vec::new();
        req.extend_from_slice(&USBIP_VERSION.to_be_bytes());
        req.extend_from_slice(&OP_REQ_DEVLIST.to_be_bytes());
        req.extend_from_slice(&0u32.to_be_bytes());
        s.write_all(&req).unwrap();
        let mut rep = [0u8; 12 + 312 + 4];
        s.read_exact(&mut rep).unwrap();
        let count = u32::from_be_bytes([rep[8], rep[9], rep[10], rep[11]]);
        assert_eq!(count, 1);
        let vid = u16::from_be_bytes([rep[12 + 300], rep[12 + 301]]);
        let pid = u16::from_be_bytes([rep[12 + 302], rep[12 + 303]]);
        assert_eq!((vid, pid), (DEFAULT_VID, DEFAULT_PID));
        assert_eq!(&rep[12 + 312..12 + 315], &[7, 1, 2]);
    }

    // 2. OP_REQ_IMPORT sai busid -> bị từ chối
    {
        let mut s = TcpStream::connect(addr).unwrap();
        let mut req = [0u8; 40];
        req[0..2].copy_from_slice(&USBIP_VERSION.to_be_bytes());
        req[2..4].copy_from_slice(&OP_REQ_IMPORT.to_be_bytes());
        req[8..11].copy_from_slice(b"9-9");
        s.write_all(&req).unwrap();
        let mut rep = [0u8; 8];
        s.read_exact(&mut rep).unwrap();
        assert_ne!(u32::from_be_bytes([rep[4], rep[5], rep[6], rep[7]]), 0);
    }

    // 3. OP_REQ_IMPORT busid `1-1` -> GET_DEVICE_ID + in trọn 1 trang CAPT
    {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut req = [0u8; 40];
        req[0..2].copy_from_slice(&USBIP_VERSION.to_be_bytes());
        req[2..4].copy_from_slice(&OP_REQ_IMPORT.to_be_bytes());
        req[8..8 + DEFAULT_BUSID.len()].copy_from_slice(DEFAULT_BUSID.as_bytes());
        s.write_all(&req).unwrap();
        let mut rep = [0u8; 8 + 312];
        s.read_exact(&mut rep).unwrap();
        assert_eq!(u32::from_be_bytes([rep[4], rep[5], rep[6], rep[7]]), 0);

        // Class request GET_DEVICE_ID (bmRequestType=0xA1, bRequest=0, wLength=256)
        let setup_id = [0xA1, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01];
        s.write_all(&build_submit_hdr(1, true, 0, 256, setup_id))
            .unwrap();
        let (_, st, id_bytes) = read_ret_submit(&mut s, true);
        assert_eq!(st, 0);
        let id_str = std::str::from_utf8(&id_bytes[2..]).unwrap();
        assert!(id_str.contains("MFG:Canon;MDL:LBP2900;CMD:CAPT"));

        // ReserveUnit (0xA2A0)
        let pkt_res = encode_packet(0xA2A0, &[]);
        s.write_all(&build_submit_hdr(2, false, 1, pkt_res.len() as u32, [0; 8]))
            .unwrap();
        s.write_all(&pkt_res).unwrap();
        assert_eq!(read_ret_submit(&mut s, false).1, 0);

        // Đọc phản hồi (tách 2 chunk 6 + 2 byte)
        s.write_all(&build_submit_hdr(3, true, 2, 64, [0; 8]))
            .unwrap();
        let (_, _, part1) = read_ret_submit(&mut s, true);
        s.write_all(&build_submit_hdr(4, true, 2, 64, [0; 8]))
            .unwrap();
        let (_, _, part2) = read_ret_submit(&mut s, true);
        let mut full = part1;
        full.extend_from_slice(&part2);
        assert_eq!(u16::from_le_bytes([full[0], full[1]]), 0xA2A0);
        assert_eq!(u16::from_le_bytes([full[6], full[7]]), 1);

        // Multi(BeginPage 34B, BlackPlane 8B, BeginData) + VideoData + BlackEnd
        let mut bp = vec![0u8; 34];
        bp[26..28].copy_from_slice(&1u16.to_le_bytes());
        bp[28..30].copy_from_slice(&1u16.to_le_bytes());
        let mut multi_body = Vec::new();
        multi_body.extend_from_slice(&encode_packet(0xD0A0, &bp));
        multi_body.extend_from_slice(&encode_packet(0xD0A4, &[1, 1, 0, 0, 0, 0, 1, 0]));
        multi_body.extend_from_slice(&encode_packet(0xD0A1, &[]));
        let multi = encode_packet(0xD0A9, &multi_body);
        s.write_all(&build_submit_hdr(5, false, 1, multi.len() as u32, [0; 8]))
            .unwrap();
        s.write_all(&multi).unwrap();
        read_ret_submit(&mut s, false);

        // Gửi 1 band Hi-SCoA: 1 ZEROBYTE (11111101) + END flag=1 (11111110 01) -> pad 0xFF, XOR 0x43
        let raw_bits = [
            0b1111_1101 ^ 0x43,
            0b1111_1110 ^ 0x43,
            0b0111_1111 ^ 0x43,
            0xFF ^ 0x43,
        ];
        let vdata = encode_packet(0xC0A0, &raw_bits);
        s.write_all(&build_submit_hdr(6, false, 1, vdata.len() as u32, [0; 8]))
            .unwrap();
        s.write_all(&vdata).unwrap();
        read_ret_submit(&mut s, false);

        let bend = encode_packet(0xC0A4, &[]);
        s.write_all(&build_submit_hdr(7, false, 1, bend.len() as u32, [0; 8]))
            .unwrap();
        s.write_all(&bend).unwrap();
        read_ret_submit(&mut s, false);

        // StartPrint trang 1
        let sp = encode_packet(0xE0A7, &1u16.to_le_bytes());
        s.write_all(&build_submit_hdr(8, false, 1, sp.len() as u32, [0; 8]))
            .unwrap();
        s.write_all(&sp).unwrap();
        read_ret_submit(&mut s, false);

        thread::sleep(Duration::from_millis(60));
    }

    stop.store(true, Ordering::Relaxed);
    let dev = handle.join().unwrap().unwrap();
    assert_eq!(dev.capt.saved_pages.len(), 1);
    assert_eq!(dev.capt.done, 1);
    let base = out_dir.join("page-001");
    assert!(base.with_extension("capt").is_file());
    let summary = render_saved_page(&base).unwrap();
    assert_eq!(summary.bands, 1);
    assert_eq!(summary.width, 8);
    assert_eq!(summary.height, 1);
    assert_eq!(summary.last_band_flag, Some(1));
    assert!(base.with_extension("png").is_file());
}

#[test]
fn detects_postscript_junk_and_simulates_status_styles_and_faults() {
    let mut capt = CaptState::new(CaptConfig::default());
    capt.feed(b"%!PS-Adobe-3.0\n%%Title: test\nshowpage\n");
    assert_eq!(capt.junk_packets, 1);
    assert!(capt.outq.is_empty());

    // Tất cả 4 chế độ STATUS_STYLE
    for style in [
        StatusStyle::Hybrid,
        StatusStyle::Specs,
        StatusStyle::Capture,
        StatusStyle::JobActive,
    ] {
        let mut st = CaptState::new(CaptConfig {
            status_style: style,
            ..CaptConfig::default()
        });
        let s0_idle = st.status_byte_0();
        if style == StatusStyle::Capture {
            assert_eq!(s0_idle & 0x40, 0);
        } else {
            assert_ne!(s0_idle & 0x40, 0);
        }
        st.feed(&encode_packet(0xA2A0, &[]));
        assert!(st.reserved);
        if style == StatusStyle::JobActive {
            assert_ne!(st.status_byte_0() & 0x10, 0);
        }
    }

    // Mô phỏng hết giấy & kẹt giấy
    let mut faulty = CaptState::new(CaptConfig {
        faults: FaultInjection {
            out_of_paper: true,
            paper_jam: true,
            force_offline: true,
        },
        ..CaptConfig::default()
    });
    assert_ne!(faulty.status_byte_0() & 0x10, 0);
    assert_ne!(faulty.status_byte_1() & 0x04, 0);
    assert_ne!(faulty.status_byte_1() & 0x02, 0);
    assert_eq!(faulty.ext_status()[10], 0x00);
    faulty.feed(&encode_packet(0xE0A2, &[]));
    assert_eq!(faulty.status_byte_1() & 0x02, 0);

    // Giải mã Hi-SCoA lỗi header & line_size = 0
    assert!(HiscoaParams::from_bytes(&[0; 4]).is_err());
    let params = HiscoaParams::from_bytes(&[1, 1, 0, 0, 0, 0, 1, 0]).unwrap();
    assert!(decode_hiscoa_page(&[], 0, params, None).is_err());

    // Phân tích cổng trống vhci_hcd
    let vhci = "hub typ sta spd bus dev\nhs 0000 006 003 0001 0002\nhs 0001 004 000 0000 0000\n";
    assert_eq!(find_free_vhci_hs_port(vhci), Some(1));
}

#[test]
fn matches_all_five_captdriver_ppds_without_confusing_lbp3000_and_lbp3010() {
    let dir = tempdir().unwrap();
    let specs = [
        (
            "CanonLBP-2900-3000.ppd",
            "LBP2900",
            "Canon LBP2900/LBP3000 r2c",
        ),
        ("CanonLBP-3000.ppd", "LBP3000", "Canon LBP3000 r2c"),
        (
            "CanonLBP-3010-3018-3050.ppd",
            "LBP3010/LBP3018/LBP3050",
            "Canon LBP3010/3018/3050 r2c",
        ),
        (
            "CanonLBP-3100-3108-3150.ppd",
            "LBP3100/LBP3108/LBP3150",
            "Canon LBP3100/3108/3150 r2c",
        ),
        ("CanonLBP-6000.ppd", "LBP6000/LBP6018", "Canon LBP6000 r2c"),
    ];
    let mut records = Vec::new();
    for (fname, mdl, nick) in specs {
        let content = format!(
            "*PPD-Adobe: \"4.3\"\n*1284DeviceID: \"MFG:Canon;MDL:{mdl};CMD:CAPT;\"\n*ShortNickName: \"{nick}\"\n"
        );
        fs::write(dir.path().join(fname), &content).unwrap();
        records.push(parse_ppd_record(fname, &content));
    }

    let failures = verify_captdriver_ppds(dir.path()).unwrap();
    assert!(failures.is_empty(), "PPD match lỗi: {:?}", failures);

    let unknown = match_ppd_for_device_id(&records, "MFG:Canon;MDL:LBP3300;CMD:CAPT;");
    assert_eq!(unknown.status, MatchStatus::None);
    assert!(unknown.ppd_file.is_none());

    let parsed = parse_ieee1284_id("MANUFACTURER:Canon;MODEL:LBP2900;COMMAND SET:CAPT;");
    assert_eq!(parsed.get("MFG").map(String::as_str), Some("Canon"));
    assert_eq!(parsed.get("MDL").map(String::as_str), Some("LBP2900"));
    assert_eq!(parsed.get("CMD").map(String::as_str), Some("CAPT"));

    // PPD có ShortNickName quá 31 ký tự phải bị báo lỗi
    fs::write(
        dir.path().join("CanonLBP-3000.ppd"),
        "*1284DeviceID: \"MFG:Canon;MDL:LBP3000;CMD:CAPT;\"\n*ShortNickName: \"Canon LBP3000 Super Extra Long Name r2c\"\n",
    )
    .unwrap();
    assert!(!verify_captdriver_ppds(dir.path()).unwrap().is_empty());
}

#[test]
fn simulates_upstream_ref_diffing_and_makefile_pin_updates() {
    let watched = watched_with("https://github.com/mounaiban/captdriver.git");
    let mut before = BTreeMap::new();
    before.insert(
        ("mounaiban".to_string(), "refs/heads/0.2.1-pr".to_string()),
        "1111111111111111111111111111111111111111".to_string(),
    );
    before.insert(
        ("openprinting".to_string(), MISSING_REF.to_string()),
        MISSING_REF.to_string(),
    );

    let roundtrip = parse_snapshot(&render_snapshot(&before));
    assert_eq!(roundtrip, before);

    let mut now = BTreeMap::new();
    now.insert(
        ("mounaiban".to_string(), "refs/heads/0.2.1-pr".to_string()),
        "2222222222222222222222222222222222222222".to_string(),
    );
    now.insert(
        ("valdikss".to_string(), "refs/pull/99/head".to_string()),
        "3333333333333333333333333333333333333333".to_string(),
    );
    now.insert(
        ("openprinting".to_string(), "refs/heads/main".to_string()),
        "4444444444444444444444444444444444444444".to_string(),
    );

    let diff = diff_states(&before, &now, &watched);
    assert!(diff.iter().any(|l| l.contains("moved 1111111 -> 2222222")));
    assert!(diff.iter().any(|l| l.contains("/pull/99")));
    assert!(diff
        .iter()
        .any(|l| l.contains("openprinting: the repository exists now")));

    assert_eq!(
        next_upstream_version("0.2.1~git20260813.f2d2da8", "20261218", "abcdef0"),
        "0.2.1~git20261218.abcdef0"
    );
    assert_eq!(
        next_upstream_version("0.2.1", "20261218", "abcdef0"),
        "0.2.1+git20261218.abcdef0"
    );

    let mk = "UPSTREAM_COMMIT := old\nORIG_SHA256 := deadbeef\n";
    let updated = set_makefile_var(mk, "UPSTREAM_COMMIT", "newsha").unwrap();
    assert!(updated.contains("UPSTREAM_COMMIT := newsha"));
    assert!(set_makefile_var(mk, "NONEXISTENT", "x").is_err());
}
