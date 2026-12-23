Bắt đầu Nhóm 7 (Phân tích Binary & Diệt mã độc Phòng thủ — Binary Triage & Static Analysis) với Project 1: bin-triage-inspector (goblin + sha2 + memmap2) — trình phân tích tĩnh đa nền tảng cho tệp thực thi PE (Windows .exe/.dll), ELF (Linux) và Mach-O (macOS):

Ánh xạ bộ nhớ (memmap2): Đọc file nhị phân lớn mà không cần copy toàn bộ vào Heap.
Định danh & Toàn vẹn: Tính SHA-256 và nhận diện kiến trúc, Entry Point.
Phân tích Section & Entropy: Liệt kê từng section kèm điểm Shannon Entropy — tự động gắn cờ [PACKED/ENCRYPTED?] nếu entropy $\ge 7.0$ (dấu hiệu mã độc bị đóng gói bằng UPX/packer hoặc mã hóa payload).
Phát hiện API nhạy cảm: Quét bảng Import/Export để đánh dấu các hàm thường dùng trong tiêm mã (process injection), thực thi lệnh hoặc leo thang quyền (VirtualAlloc, WriteProcessMemory, CreateRemoteThread, ptrace, mprotect, execve...).

Lộ trình 2 bước cho bin-triage-inspector:

Bước 1: Dựng lõi phân tích tĩnh PE/ELF/Mach-O (Header, SHA-256, Section Entropy, Sensitive Imports/Exports).
Bước 2: Bổ sung bộ trích xuất chuỗi ASCII & UTF-16LE (lọc sẵn URL, IP, đường dẫn Registry/File nhạy cảm) và xuất báo cáo triage JSON (--json).