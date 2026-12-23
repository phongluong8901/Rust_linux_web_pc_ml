- Nhóm 6: Bảo mật Mã nguồn & Chuỗi cung ứng Phần mềm (SAST & Supply Chain)
Tự động hóa rà soát an toàn ngay trong pipeline CI/CD và trước khi git commit.
git-secret-scanner (walkdir + regex + aho-corasick + rayon): Công cụ quét API key, token, private key bị lộ trong mã nguồn song song nhiều luồng; kết hợp tính Shannon Entropy để giảm báo động giả và xuất mã lỗi dùng làm pre-commit hook.
rust-ast-security-linter (syn + walkdir + serde_json): Công cụ phân tích tĩnh (SAST) duyệt cây cú pháp AST của chính project Rust để thống kê khối unsafe, phát hiện Command::new ghép chuỗi đầu vào, unwrap() trong luồng xử lý request hoặc dùng hàm băm yếu (md5/sha1).
cargo-sbom-auditor (toml + serde + semver + sha2): Đọc Cargo.lock để sinh danh sách thành phần phần mềm (SBOM định dạng CycloneDX JSON rút gọn), phát hiện trùng nhiều phiên bản crate và đối chiếu offline với file JSON lỗ hổng/advisory đã biết.

# ---
cargo new git-secret-scanner
cd git-secret-scanner

- 
cargo new rust-ast-security-linter
cd rust-ast-security-linter

- 
cargo new cargo-sbom-auditor
cd cargo-sbom-auditor