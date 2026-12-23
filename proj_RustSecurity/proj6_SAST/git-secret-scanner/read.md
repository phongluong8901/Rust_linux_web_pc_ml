Bắt đầu Nhóm 6 (Bảo mật Mã nguồn & Chuỗi cung ứng Phần mềm — SAST & Supply Chain) với Project 1: git-secret-scanner (walkdir + regex + aho-corasick + rayon) — công cụ quét bí mật bị lộ trong mã nguồn (AWS Key, GitHub PAT, Private Key PEM, Slack/Stripe token, generic api_key/password) chạy song song đa luồng (rayon), kết hợp Aho-Corasick lọc nhanh và Shannon Entropy để giảm báo động giả, trả về exit code = 1 dùng trực tiếp làm pre-commit hook.

Lộ trình 2 bước cho git-secret-scanner:

Bước 1: Dựng lõi quét song song đa luồng (walkdir + rayon), kết hợp Aho-Corasick (lọc nhanh dòng nghi ngờ) $\rightarrow$ Regex (trích xuất chính xác) $\rightarrow$ Shannon Entropy (loại bỏ chuỗi giả như example_api_key_12345), tự động bỏ qua target/, .git/ và tệp nhị phân, trả về mã thoát 1 nếu phát hiện lộ bí mật.
Bước 2: Bổ sung chế độ --staged (chỉ quét các tệp đang git add để chạy siêu nhanh trong .git/hooks/pre-commit), tệp bỏ qua .secretignore (allowlist) và xuất báo cáo JSON (--json) cho CI/CD.