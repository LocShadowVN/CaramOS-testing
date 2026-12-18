#![forbid(unsafe_code)]
//! Bộ công cụ thuần Rust thay thế hoàn toàn các script Python cũ của `printer-driver-captdriver`:
//! - `capt`: máy trạng thái giao thức Canon CAPT (LBP2900/LBP3000/...) kèm mô phỏng lỗi giấy/offline.
//! - `usbip`: máy chủ/khách USB/IP giả lập thiết bị máy in USB lớp 7/1/2 (không dùng `unsafe`).
//! - `hiscoa`: bộ giải mã luồng nén Hi-SCoA và xuất ảnh PNG kiểm chứng.
//! - `device_id`: phân tích chuỗi IEEE 1284 và đối khớp tệp PPD trong `/usr/share/ppd/captdriver`.
//! - `upstream`: kiểm tra, ghi nhận và nâng commit ghim upstream `captdriver`.

pub mod capt;
pub mod device_id;
pub mod hiscoa;
pub mod upstream;
pub mod usbip;
