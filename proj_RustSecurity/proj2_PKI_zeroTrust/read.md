- Nhóm 2: Hạ tầng Khóa Công Khai, mTLS & Xác thực Hiện đại (PKI & Zero-Trust Auth)
Hiểu sâu vòng đời chứng chỉ X.509, xác thực hai chiều không tin cậy mặc định và chuẩn đăng nhập chống phishing.
mini-ca-pki (rcgen + x509-parser + ed25519-dalek): Xây dựng hệ thống CA nội bộ 3 tầng (Root CA $\rightarrow$ Intermediate CA $\rightarrow$ Leaf Cert), xuất/đọc PEM và DER, kèm công cụ kiểm toán chuỗi tin cậy, ngày hết hạn và kiểm tra thuộc tính SAN/KeyUsage.
mtls-zero-trust-proxy (tokio-rustls + rustls + axum): Reverse proxy bắt buộc xác thực hai chiều (mTLS), chỉ chuyển tiếp request từ client mang chứng chỉ do CA nội bộ ký và trích xuất CN/SAN làm ngữ cảnh phân quyền cho backend.
fido2-passkey-lab (axum + webauthn-rs + tokio + serde_json): Dựng máy chủ thử nghiệm đăng ký và xác thực không mật khẩu theo chuẩn WebAuthn / Passkeys (challenge-response, chống replay bằng counter, xác minh chữ ký khóa công khai).

# ---
cargo new mini-ca-pki
cd mini-ca-pki

- 
cargo new mtls-zero-trust-proxy
cd mtls-zero-trust-proxy

- 
cargo new fido2-passkey-lab
cd fido2-passkey-lab