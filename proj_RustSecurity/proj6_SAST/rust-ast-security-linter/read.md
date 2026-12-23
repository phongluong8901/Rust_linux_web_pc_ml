Sang Project 2 của Nhóm 6 (SAST & Supply Chain): rust-ast-security-linter (syn + proc-macro2 + walkdir + serde_json) — công cụ phân tích tĩnh (SAST) duyệt trực tiếp cây cú pháp trừu tượng (AST) của mã nguồn Rust để phát hiện các mẫu code rủi ro mà Regex thông thường dễ bỏ sót hoặc báo nhầm:

SAST-UNSAFE-01: Thống kê toàn bộ khối unsafe { ... } và hàm unsafe fn.
SAST-CMDI-01 / 02: Phát hiện Command::new(...) truyền tham số động (nguy cơ Command Injection) hoặc gọi thẳng shell (sh, bash, cmd.exe, powershell).
SAST-PANIC-01: Phát hiện .unwrap() / .expect() — đặc biệt nâng mức cảnh báo lên HIGH nếu nằm bên trong async fn (luồng xử lý request/task).
SAST-CRYPTO-01: Phát hiện sử dụng thuật toán băm yếu (md5, sha1, Md5, Sha1).

Lộ trình 2 bước cho rust-ast-security-linter:

Bước 1: Dựng lõi AST Visitor (syn::visit::Visit) lấy chính xác số dòng bằng proc-macro2 (span-locations), quét đệ quy toàn bộ tệp .rs trong project và in báo cáo thống kê.
Bước 2: Bổ sung tự động bỏ qua module #[cfg(test)] (tránh báo động giả .unwrap() trong unit test), xuất báo cáo JSON (--json) và cờ --fail-on-high trả về exit code = 1 cho CI/CD.