Sang Project 3 (project cuối cùng của Nhóm 7 — Binary Triage & Static Analysis): capstone-disasm-cli (goblin + capstone) — công cụ tháo gỡ mã máy (Disassembler) đa kiến trúc cho tệp thực thi PE (Windows) và ELF (Linux):

Tự động định vị Entry Point: Dùng goblin ánh xạ địa chỉ ảo (VA/RVA) của Entry Point sang đúng vị trí byte thực tế (file offset) trong section mã máy (.text).
Hỗ trợ đa kiến trúc: Tự nhận diện x86_64, x86 (32-bit) và ARM64 (AArch64) để khởi tạo engine Capstone tương ứng (cú pháp Intel cho x86).
Đánh dấu lệnh điều khiển quan trọng: Tự động gắn nhãn trực quan các lệnh gọi hàm ([CALL]), gọi hệ thống ([SYSCALL]), và nhảy/thoát ([BRANCH/RET]).

Lộ trình 2 bước cho capstone-disasm-cli:

Bước 1: Dựng lõi tháo gỡ mã máy tại Entry Point của file PE/ELF (x86_64 / x86 / ARM64), in địa chỉ ảo, mã hex, hợp ngữ và đánh dấu call / syscall / svc.
Bước 2: Bổ sung tháo gỡ theo tên symbol (--symbol main) hoặc offset tùy chọn, kèm giải mã chuỗi tham chiếu RIP-relative (lea reg, [rip + disp]) trong vùng .rdata/.rodata.