use hmac::{Hmac, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

pub const WEBHOOK_SECRET: &[u8] = b"super_secret_key_2026"; // Khóa bí mật chia sẻ giữa Sender và Receiver

pub fn sign_payload(secret: &[u8], body: &[u8]) -> String {
    // Tạo chữ ký dạng "sha256=<hex>" từ raw body
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC key hop le");
    mac.update(body);
    let bytes = mac.finalize().into_bytes();
    format!("sha256={}", hex::encode(bytes))
}

pub fn verify_signature(secret: &[u8], body: &[u8], sig_header: &str) -> bool {
    // Xác thực chữ ký an toàn
    let Some(hex_sig) = sig_header.strip_prefix("sha256=") else {
        return false;
    };
    let Ok(sig_bytes) = hex::decode(hex_sig) else {
        return false;
    };
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC key hop le");
    mac.update(body);
    mac.verify_slice(&sig_bytes).is_ok() // So sánh constant-time, tránh lỗi rò rỉ thời gian (timing attack)
}
