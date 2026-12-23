- Nhóm 7: Phân tích Binary & Diệt mã độc Phòng thủ (Binary Triage & Static Analysis)
Làm việc trực tiếp với định dạng tệp thực thi PE/ELF/Mach-O, chữ ký và mã hợp ngữ.
bin-triage-inspector (goblin + sha2 + memmap2): Trình phân tích tĩnh ELF/PE/Mach-O — đọc header, liệt kê section kèm điểm entropy (phát hiện vùng bị nén/packed), thống kê hàm import/export nhạy cảm, rút chuỗi ASCII/UTF-16 và băm SHA-256.
mini-yara-scanner (memmap2 + aho-corasick + regex + rayon): Động cơ quét luật kiểu YARA rút gọn đa luồng — hỗ trợ khớp chuỗi văn bản, chuỗi byte hex có wildcard (??), regex và biểu thức điều kiện (AND/OR, kích thước file, magic bytes).
capstone-disasm-cli (goblin + capstone): Công cụ tháo gỡ mã máy x86_64/ARM cơ bản — xác định entry point/symbol trong file ELF hoặc PE, in mã hợp ngữ kèm đánh dấu các lệnh call, syscall/svc và chuỗi tham chiếu.

# ---
cargo new bin-triage-inspector
cd bin-triage-inspector

- 
cargo new mini-yara-scanner
cd mini-yara-scanner

- 
cargo new capstone-disasm-cli
cd capstone-disasm-cli