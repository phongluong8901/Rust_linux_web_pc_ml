use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::time::{SystemTime, UNIX_EPOCH}; // [M] Lấy thời gian Unix (giây) để chống Replay Attack

type HmacSha256 = Hmac<Sha256>;

pub const WEBHOOK_SECRET: &[u8] = b"super_secret_key_2026";
pub const MAX_SKEW_SECS: u64 = 60; // [M] Chỉ chấp nhận gói tin có timestamp lệch tối đa 60 giây

pub fn now_unix_secs() -> u64 {
    // [M] Trả về Unix timestamp hiện tại tính bằng giây
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

pub fn sign_payload(secret: &[u8], timestamp: u64, body: &[u8]) -> String {
    // [M] Ký trên chuỗi "{timestamp}.{body}"
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC key hop le");
    mac.update(format!("{timestamp}.").as_bytes()); // [M] Gắn timestamp vào dữ liệu ký để chống sửa header X-Timestamp
    mac.update(body);
    let bytes = mac.finalize().into_bytes();
    format!("sha256={}", hex::encode(bytes))
}

pub fn verify_signature(secret: &[u8], timestamp: u64, body: &[u8], sig_header: &str) -> bool {
    // [M] Xác thực kèm timestamp
    let Some(hex_sig) = sig_header.strip_prefix("sha256=") else {
        return false;
    };
    let Ok(sig_bytes) = hex::decode(hex_sig) else {
        return false;
    };
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC key hop le");
    mac.update(format!("{timestamp}.").as_bytes()); // [M] Băm lại đúng định dạng "{timestamp}.{body}"
    mac.update(body);
    mac.verify_slice(&sig_bytes).is_ok()
}
