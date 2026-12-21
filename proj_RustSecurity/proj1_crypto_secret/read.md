- Nhóm 1: Mật mã học Ứng dụng & Quản lý Bí mật (Applied Crypto & Secrets)
Nắm vững cách ghép nối các primitive mật mã chuẩn công nghiệp (AEAD, KDF, ECC, xóa sạch bộ nhớ) thay vì tự chế thuật toán.
mini-age-vault (chacha20poly1305 + x25519-dalek + hkdf + zeroize + rand): Công cụ CLI mã hóa tệp/thư mục bất đối xứng theo mô hình lai (hybrid encryption) kiểu age — trao đổi khóa X25519, dẫn xuất khóa qua HKDF, mã hóa phân mảnh bằng ChaCha20-Poly1305 và tự xóa khóa khỏi RAM bằng Zeroize khi thoát.
cli-pass-manager (argon2 + aes-gcm + rusqlite + totp-rs + subtle): Két mật khẩu cục bộ dùng KDF Argon2id + AES-256-GCM, lưu vault trong SQLite, tích hợp sinh mã 2FA TOTP (RFC 6238) và so sánh khóa/hash theo thời gian hằng (ConstantTimeEq) để tránh tấn công timing.
shamir-secret-splitter (rand + sha2 + zeroize): Tự cài đặt thuật toán chia sẻ bí mật Shamir's Secret Sharing ($k$-of-$n$) trên trường hữu hạn $GF(2^8)$ để tách một master key thành $n$ mảnh, chỉ cần bất kỳ $k$ mảnh là khôi phục được nguyên vẹn.

# ---
cargo new mini-age-vault
cd mini-age-vault

- 
cargo new cli-pass-manager
cd cli-pass-manager

- 
cargo new shamir-secret-splitter
cd shamir-secret-splitter