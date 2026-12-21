Sang Project 3 (project cuối cùng của Nhóm 4 — IDS, FIM & DFIR): mini-siem-correlator (evtx + serde_json + regex) — bộ thu thập và tương quan log (hỗ trợ cả Windows Event Log .evtx lẫn Linux auth.log / syslog) theo tập luật phát hiện kiểu Sigma:

SIGMA-AUTH-001 (Brute-Force): Phát hiện $\ge 5$ lần đăng nhập thất bại liên tiếp (Windows EventID 4625 hoặc Linux Failed password) từ cùng một IP nguồn trong cửa sổ 60 giây.
SIGMA-AUTH-002 (Brute-Force Success): Cảnh báo mức CRITICAL nếu IP vừa brute-force lại đăng nhập thành công (4624 / Accepted password).
SIGMA-SVC-001 (Suspicious Service / Command): Phát hiện cài đặt dịch vụ mới (EventID 7045 / 4697) hoặc thực thi lệnh nguy hiểm (powershell -enc, nc -e, /bin/bash -i, mimikatz).

Lộ trình 2 bước cho mini-siem-correlator:

Bước 1: Dựng lõi Log Normalizer + Correlation Engine, đọc trực tiếp file .evtx (Windows) và .log (Linux syslog), kèm chế độ demo tự chạy kịch bản tấn công mẫu để kiểm chứng ngay.
Bước 2: Bổ sung UDP/TCP Syslog Collector bất đồng bộ (tokio) lắng nghe log thời gian thực qua mạng và xuất toàn bộ cảnh báo ra alerts.jsonl.