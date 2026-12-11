Bắt đầu Project 3: Native NT Memory Scanner & Mini-Debugger (nt-spy).

Đây là công cụ soi ruột và gỡ lỗi tiến trình Windows ở tầng User/Kernel API — dùng chung cơ chế lõi của Process Hacker, Cheat Engine và x64dbg. Ta chia thành 4 bước thực chiến:

Bước 1: Chụp ảnh nhanh toàn bộ tiến trình đang chạy từ nhân Windows (CreateToolhelp32Snapshot / Process32FirstW) và mở tay cầm đọc bộ nhớ (OpenProcess) để phân biệt tiến trình thường với tiến trình được nhân bảo vệ (PPL).

Bước 2: Duyệt bản đồ bộ nhớ ảo 64-bit của tiến trình mục tiêu (VirtualQueryEx) — phân loại vùng RAM đang cấp phát (MEM_COMMIT), vùng code thực thi (PAGE_EXECUTE_READ) và vùng dữ liệu (PAGE_READWRITE).

Bước 3: Đọc trực tiếp RAM của tiến trình khác (ReadProcessMemory), quét tìm chuỗi ký tự / giá trị số đang nằm trong bộ nhớ và xuất Hex Dump.

Bước 4: Gắn cơ chế Debug (CreateProcessW với DEBUG_ONLY_THIS_PROCESS, WaitForDebugEvent), bắt sự kiện nạp DLL / Breakpoint INT 3 (0xCC) và đọc giá trị thanh ghi CPU 64-bit (GetThreadContext 
→
→ RIP, RSP, RAX).

# ---
Bước 1: Tìm danh sách tiến trình & xin giấy phép mở cửa (OpenProcess).

Bước 2 (hiện tại): Bật đèn pin soi xem trong nhà đó phòng nào có đồ thật (MEM_COMMIT, RW-), phòng nào trống (FREE).

Bước 3 (tiếp theo): Bước thẳng vào các phòng có đồ thật (ReadProcessMemory) để tìm kiếm chuỗi/số liệu đang nằm trong RAM.