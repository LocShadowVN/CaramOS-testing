#![forbid(unsafe_code)]

use image::{GrayImage, Luma};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum HiscoaError {
    #[error("Hết dữ liệu bit Hi-SCoA sớm")]
    UnexpectedEof,
    #[error("Khoảng cách LONGREP{0} không hợp lệ: {1}")]
    InvalidDistance(usize, i32),
    #[error("Chỉ số stash REPBYTE vượt giới hạn: {0}")]
    InvalidStashIndex(usize),
    #[error("Thiếu dữ liệu header Hi-SCoA (cần 8 byte)")]
    InvalidHeader,
    #[error("line_size bằng 0")]
    ZeroLineSize,
    #[error("Lỗi IO '{0}': {1}")]
    Io(String, #[source] std::io::Error),
    #[error("Lỗi JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Lỗi ghi ảnh PNG: {0}")]
    Image(#[from] image::ImageError),
}

#[derive(Debug, Clone, Copy)]
pub struct HiscoaParams {
    pub o3: i8,
    pub o5: i8,
    pub o0: i8,
    pub o2: i8,
    pub o4: i16,
}

impl HiscoaParams {
    pub fn from_bytes(raw: &[u8]) -> Result<Self, HiscoaError> {
        if raw.len() < 8 {
            return Err(HiscoaError::InvalidHeader);
        }
        let o4 = i16::from_le_bytes([raw[6], raw[7]]);
        Ok(Self {
            o3: raw[0] as i8,
            o5: raw[1] as i8,
            o0: raw[4] as i8,
            o2: raw[5] as i8,
            o4,
        })
    }
}

struct BitReader {
    data: Vec<u8>,
    bit_len: usize,
    pos: usize,
}

impl BitReader {
    fn new(raw: &[u8]) -> Self {
        let data: Vec<u8> = raw.iter().map(|b| b ^ 0x43).collect();
        let bit_len = data.len().saturating_mul(8);
        Self {
            data,
            bit_len,
            pos: 0,
        }
    }

    fn bit(&mut self) -> Result<u8, HiscoaError> {
        if self.pos >= self.bit_len {
            return Err(HiscoaError::UnexpectedEof);
        }
        let byte = self.data[self.pos >> 3];
        let b = (byte >> (7 - (self.pos & 7))) & 1;
        self.pos += 1;
        Ok(b)
    }

    fn bits(&mut self, k: usize) -> Result<usize, HiscoaError> {
        let mut v = 0usize;
        for _ in 0..k {
            v = (v << 1) | usize::from(self.bit()?);
        }
        Ok(v)
    }

    fn align_32(&mut self) {
        self.pos = (self.pos.saturating_add(31)) & !31;
    }

    fn unused_bits(&self) -> usize {
        self.bit_len.saturating_sub(self.pos)
    }
}

fn read_len(bs: &mut BitReader) -> Result<usize, HiscoaError> {
    let mut k = 0usize;
    while k < 6 && bs.bit()? == 1 {
        k += 1;
    }
    if k == 6 {
        return Ok(0);
    }
    if k == 0 {
        return if bs.bit()? == 0 {
            Ok(1)
        } else if bs.bit()? == 1 {
            Ok(2)
        } else {
            Ok(3)
        };
    }
    let nb = k + 1;
    Ok(((1usize << (nb + 1)) - 1).saturating_sub(bs.bits(nb)?))
}

fn decode_band(
    bs: &mut BitReader,
    line_size: usize,
    params: HiscoaParams,
) -> Result<(Vec<u8>, usize), HiscoaError> {
    let ls = line_size as i32;
    let mut origin = [
        i32::from(params.o0) + ls,
        0,
        i32::from(params.o2) + ls,
        i32::from(params.o3),
        i32::from(params.o4),
        i32::from(params.o5),
    ];
    let mut out = Vec::new();
    let mut stash: Vec<u8> = Vec::with_capacity(16);
    let mut prefix = 0usize;

    loop {
        let mut k = 0usize;
        while k < 8 && bs.bit()? == 1 {
            k += 1;
        }
        if k == 8 {
            continue;
        }
        if k == 1 {
            let idx = 15usize.saturating_sub(bs.bits(4)?);
            if idx >= stash.len() {
                return Err(HiscoaError::InvalidStashIndex(idx));
            }
            let b = stash.remove(idx);
            stash.insert(0, b);
            out.push(b);
            continue;
        }
        if k == 2 && bs.bit()? == 1 {
            let b = bs.bits(8)? as u8;
            stash.insert(0, b);
            stash.truncate(16);
            out.push(b);
            continue;
        }
        if k == 6 {
            if bs.bit()? == 1 {
                stash.insert(0, 0);
                stash.truncate(16);
                out.push(0);
            } else {
                let nb = bs.bits(2)?;
                prefix = 128 * ((1usize << (nb + 1)) - 1).saturating_sub(bs.bits(nb)?);
            }
            continue;
        }
        if k == 7 {
            let flag = bs.bits(2)?;
            return Ok((out, flag));
        }
        let n = prefix.saturating_add(read_len(bs)?);
        prefix = 0;
        let d = origin[k];
        if d <= 0 {
            return Err(HiscoaError::InvalidDistance(k, d));
        }
        let dist = d as usize;
        for _ in 0..n {
            let byte = if out.len() >= dist {
                out[out.len() - dist]
            } else {
                0
            };
            out.push(byte);
        }
        if k == 2 {
            origin.swap(0, 2);
        } else if k == 5 {
            origin.swap(3, 5);
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DecodeSummary {
    pub bands: usize,
    pub width: usize,
    pub height: usize,
    pub expected_lines: Option<usize>,
    pub last_band_flag: Option<usize>,
    pub black_pixels: u64,
    pub unused_bits: usize,
}

#[derive(Debug, Clone)]
pub struct DecodedPage {
    pub raster: Vec<u8>,
    pub line_size: usize,
    pub summary: DecodeSummary,
}

pub fn decode_hiscoa_page(
    raw: &[u8],
    line_size: usize,
    params: HiscoaParams,
    expected_lines: Option<usize>,
) -> Result<DecodedPage, HiscoaError> {
    if line_size == 0 {
        return Err(HiscoaError::ZeroLineSize);
    }
    let mut bs = BitReader::new(raw);
    let mut raster = Vec::new();
    let mut bands = 0usize;
    let mut last_flag = None;
    while bs.pos < bs.bit_len && last_flag != Some(1) {
        let (band, flag) = decode_band(&mut bs, line_size, params)?;
        raster.extend_from_slice(&band);
        bands += 1;
        last_flag = Some(flag);
        bs.align_32();
    }
    let height = raster.len() / line_size;
    let width = line_size * 8;
    let black_pixels: u64 = raster.iter().map(|b| u64::from(b.count_ones())).sum();
    Ok(DecodedPage {
        raster,
        line_size,
        summary: DecodeSummary {
            bands,
            width,
            height,
            expected_lines,
            last_band_flag: last_flag,
            black_pixels,
            unused_bits: bs.unused_bits(),
        },
    })
}

#[derive(Debug, Deserialize)]
struct SavedMetaInput {
    line_size: usize,
    hiscoa: String,
    #[serde(default)]
    lines: Option<usize>,
}

pub fn render_saved_page(base: &Path) -> Result<DecodeSummary, HiscoaError> {
    let json_path = base.with_extension("json");
    let capt_path = base.with_extension("capt");
    let meta_str = fs::read_to_string(&json_path)
        .map_err(|e| HiscoaError::Io(json_path.display().to_string(), e))?;
    let meta: SavedMetaInput = serde_json::from_str(&meta_str)?;
    let raw =
        fs::read(&capt_path).map_err(|e| HiscoaError::Io(capt_path.display().to_string(), e))?;
    let hdr_bytes = hex::decode(&meta.hiscoa).map_err(|_| HiscoaError::InvalidHeader)?;
    let params = HiscoaParams::from_bytes(&hdr_bytes)?;
    let decoded = decode_hiscoa_page(&raw, meta.line_size, params, meta.lines)?;

    let w = decoded.summary.width as u32;
    let h = decoded.summary.height as u32;
    if w > 0 && h > 0 {
        let mut full = GrayImage::new(w, h);
        for y in 0..decoded.summary.height {
            let row = &decoded.raster[y * decoded.line_size..(y + 1) * decoded.line_size];
            for (bx, &byte) in row.iter().enumerate() {
                for bit in 0..8 {
                    let is_black = ((byte >> (7 - bit)) & 1) == 1;
                    let px = (bx * 8 + bit) as u32;
                    full.put_pixel(px, y as u32, Luma([if is_black { 0 } else { 255 }]));
                }
            }
        }
        full.save(base.with_extension("png"))?;

        let pw = decoded.line_size as u32;
        let ph = (decoded.summary.height / 8) as u32;
        if pw > 0 && ph > 0 {
            let mut prev = GrayImage::new(pw, ph);
            for by in 0..(decoded.summary.height / 8) {
                let mut acc = vec![0u32; decoded.line_size];
                for y in (by * 8)..(by * 8 + 8) {
                    let row = &decoded.raster[y * decoded.line_size..(y + 1) * decoded.line_size];
                    for (x, &byte) in row.iter().enumerate() {
                        acc[x] += byte.count_ones();
                    }
                }
                for (x, &sum) in acc.iter().enumerate() {
                    let lum = 255u8.saturating_sub(((sum * 255) / 64) as u8);
                    prev.put_pixel(x as u32, by as u32, Luma([lum]));
                }
            }
            let prev_name = format!(
                "{}-preview.png",
                base.file_name().and_then(|n| n.to_str()).unwrap_or("page")
            );
            prev.save(base.with_file_name(prev_name))?;
        }
    }

    let summary_name = format!(
        "{}.decoded.json",
        base.file_name().and_then(|n| n.to_str()).unwrap_or("page")
    );
    let summary_path = base.with_file_name(summary_name);
    let out_json = serde_json::to_string_pretty(&decoded.summary)?;
    fs::write(&summary_path, out_json)
        .map_err(|e| HiscoaError::Io(summary_path.display().to_string(), e))?;
    Ok(decoded.summary)
}
