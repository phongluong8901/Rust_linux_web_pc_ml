Sang Project 2 của Nhóm 7 (Binary Triage & Static Analysis): mini-yara-scanner (memmap2 + aho-corasick + regex + rayon) — động cơ quét luật kiểu YARA rút gọn đa luồng:

Khớp 3 loại chữ ký: Chuỗi văn bản (tăng tốc bằng Aho-Corasick), chuỗi byte Hex có wildcard ?? (vd: 4D 5A 90 ?? 03 00), và Byte Regex (regex::bytes::Regex).
Biểu thức điều kiện: Hỗ trợ ALL (AND) / ANY (OR), kiểm tra Magic Bytes đầu file (MZ, \x7FELF) và giới hạn kích thước file.
Hiệu năng cao: Đọc tệp zero-copy bằng memmap2 và quét song song toàn bộ thư mục bằng rayon.

Lộ trình 2 bước cho mini-yara-scanner:

Bước 1: Dựng lõi động cơ quét đa luồng (memmap2 + aho-corasick + regex::bytes + rayon) với tập luật mẫu tích hợp sẵn (nhận diện PE/ELF, dấu hiệu UPX/packer, chuỗi thực thi lệnh nhạy cảm).
Bước 2: Bổ sung bộ nạp luật từ tệp JSON/TOML bên ngoài (rules.json) và xuất báo cáo quét định dạng JSON (--json) kèm mã thoát cho CI/CD.