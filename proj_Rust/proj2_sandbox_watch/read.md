1. Native Terminal Host & ConPTY Shell (win-pty)
Tương đương Linux: rsh + tmux (fork/exec, PTY, signal)

Sản phẩm thực tế: Tự viết một trình chạy shell tương tác thật (dùng chung kiến trúc lõi với Windows Terminal, VS Code Terminal và SSH Server trên Windows) — hỗ trợ chạy cmd/powershell/vim ngay trong stream của bạn, xử lý resize cửa sổ, màu ANSI và bắt Ctrl+C.

Cơ chế Windows đụng tới: ConPTY (CreatePseudoConsole, ResizePseudoConsole), CreatePipe, gắn thuộc tính tiến trình cấp thấp (InitializeProcThreadAttributeList với PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE), CreateProcessW cờ EXTENDED_STARTUPINFO_PRESENT, SetConsoleMode (VT100).

Ứng dụng thật: Gắn thẳng được vào các hệ thống remote terminal / điều khiển máy Windows từ xa thay cho Command::output() chỉ chạy được lệnh một chiều.

2. Windows Code Sandbox & Resource Limiter (win-sandbox)
Tương đương Linux: mini-docker (Namespaces + cgroups)

Sản phẩm thực tế: Một công cụ bọc và nhốt tiến trình không tin cậy (script Python, file .exe lạ, code do AI sinh ra): ép trần RAM (vd 100MB), bóp % CPU, chặn đẻ tiến trình con (chống fork-bomb), cô lập quyền đọc file/registry, và hễ tool tắt là nhân Windows tự quét sạch cả cây tiến trình con.

Cơ chế Windows đụng tới:

Job Objects (CreateJobObjectW, SetInformationJobObject với JOBOBJECT_EXTENDED_LIMIT_INFORMATION & JOBOBJECT_CPU_RATE_CONTROL_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE).

Security Token & AppContainer (CreateRestrictedToken, hạ xuống Low Integrity Level S-1-16-4096 hoặc cô lập hoàn toàn bằng CreateAppContainerProfile — đúng cơ chế sandbox của trình duyệt Edge/Chrome trên Windows).

3. Real-Time Kernel Telemetry & Packet Firewall (win-edr)
Tương đương Linux: eBPF Syscall & XDP Network Monitor

Sản phẩm thực tế: Một bản mini của Process Monitor + Firewall (EDR-lite): theo dõi theo thời gian thực mọi tiến trình vừa bật/tắt, file nào vừa bị sửa, kết nối mạng nào vừa mở trên toàn máy Windows; kết hợp chặn/lọc gói tin TCP/UDP theo IP/Port trước khi tới ứng dụng.

Cơ chế Windows đụng tới:

ETW (Event Tracing for Windows): Nghe trực tiếp luồng sự kiện từ nhân NT (Microsoft-Windows-Kernel-Process, Kernel-File, Kernel-Network) qua StartTraceW, EnableTraceEx2, ProcessTrace — không cần tự viết driver mà vẫn lấy được dữ liệu tầng kernel.

Packet Interception: Dùng WFP (Windows Filtering Platform) hoặc WinDivert để bắt, sửa hoặc drop gói tin mạng cấp thấp ở tầng nhân.

4. Native NT Memory Scanner & Mini-Debugger (nt-spy)
Tương đương Linux: ptrace / /proc/<pid>/mem Inspector

Sản phẩm thực tế: Một công cụ soi ruột và gỡ lỗi tiến trình Windows đang chạy (mini Cheat Engine / Process Hacker / x64dbg): liệt kê toàn bộ vùng bộ nhớ ảo (Heap, Stack, DLL loaded), quét tìm chuỗi/giá trị trong RAM của tiến trình khác, gắn breakpoint phần mềm (INT 3 / 0xCC) để dừng và đọc giá trị thanh ghi CPU (RAX, RIP, RSP).

Cơ chế Windows đụng tới: Gọi thẳng Native NT API từ ntdll.dll (NtQuerySystemInformation), Win32 Memory & Debug API (OpenProcess, VirtualQueryEx, ReadProcessMemory, DebugActiveProcess, WaitForDebugEvent, GetThreadContext).

5. Real Ring 0 Windows Kernel Driver bằng Rust (win-kdrv)
Tương đương Linux: Linux Kernel Module (LKM) / eBPF Kernel Space

Sản phẩm thực tế: Biên dịch ra file driver nhân thật (.sys) bằng Rust #![no_std] sử dụng bộ crate chính chủ của Microsoft (windows-drivers-rs + WDK). Driver chạy thẳng trong Ring 0, chặn hoặc ghi log mỗi khi có tiến trình mới khởi chạy trên hệ thống và giao tiếp 2 chiều với một app CLI bằng Rust ở User-mode.

Cơ chế Windows đụng tới: DriverEntry, kernel callback PsSetCreateProcessNotifyRoutineEx, tạo thiết bị ảo IoCreateDevice, giao tiếp User ↔ Kernel qua IOCTL (IRP_MJ_DEVICE_CONTROL / DeviceIoControl).

Lưu ý thực tế: Dự án 1–4 chạy trực tiếp an toàn trên máy Windows chính của bạn (Ring 3 gọi xuống Kernel); riêng Dự án 5 chạy trong Ring 0 nên bắt buộc test trong máy ảo Windows (Hyper-V/VMware bật Test Signing) vì chỉ cần 1 con trỏ null là màn hình xanh (BSOD) ngay.

# --- 
cargo new win-pty
cd win-pty

cargo new win-sandbox
cd win-sandbox

cargo new nt-spy
cd nt-spy

cargo new win-ipc
cd win-ipc

cargo new win-watch
cd win-watch