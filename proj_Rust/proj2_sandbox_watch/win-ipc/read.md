Bắt đầu Project 4: Named Pipes IPC & Native Windows Service (win-ipc).

Đây là kiến trúc giao tiếp liên tiến trình (IPC) tốc độ cao và dịch vụ chạy ngầm lõi của Windows (tương đương Unix Domain Sockets + systemd bên Linux) — nền tảng để bạn tự viết các daemon/worker giám sát chạy ngầm cùng hệ điều hành mà không cần phụ thuộc công cụ ngoài như NSSM.

Lộ trình 4 bước thực chiến:

Bước 1: Tạo kênh Named Pipe (\\.\pipe\rust_win_ipc) truyền nhận gói tin 2 chiều (CreateNamedPipeW, ConnectNamedPipe, CreateFileW), tích hợp sẵn 2 chế độ server và client để test giao tiếp giữa 2 tiến trình.

Bước 2: Nâng cấp thành Multi-Client Concurrent Server — vòng lặp sinh instance Pipe liên tục và chia luồng phục vụ nhiều client kết nối đồng thời, kết hợp điều khiển tiến trình / nhận lệnh từ xa.

Bước 3: Bảo mật kênh IPC bằng Client Inspection & Impersonation (GetNamedPipeClientProcessId, ImpersonateNamedPipeClient) và phân quyền truy cập để chặn tiến trình lạ kết nối trái phép.

Bước 4: Tích hợp Windows Service Control Manager (SCM) (StartServiceCtrlDispatcherW, RegisterServiceCtrlHandlerExW, SetServiceStatus) để cài đặt và chạy win-ipc.exe như một dịch vụ hệ thống thật qua sc.exe.

# ---
Không phải nối 2 máy qua Internet — Project 4 (win-ipc) là bài xây dựng kênh giao tiếp nội bộ giữa các tiến trình (IPC) trên cùng 1 máy Windows kết hợp với Windows Service (dịch vụ chạy ngầm).(Về kỹ thuật, Named Pipe có hỗ trợ nối 2 máy trong cùng mạng LAN qua giao thức SMB nếu đổi dấu . thành tên máy \\TEN_MAY\pipe\..., nhưng 99% thực tế dùng cho nội bộ 1 máy).Project này dùng để làm gì trong thực tế?Trong các phần mềm hệ thống trên Windows (như Docker Desktop, phần mềm diệt virus, hay một Agent/Worker giám sát chạy ngầm), người ta luôn tách làm 2 tiến trình riêng biệt:Tiến trình lõi (Server / Windows Service): Chạy ngầm không giao diện, tự khởi động cùng Windows, nắm quyền cao (SYSTEM / Admin) để làm việc nặng hoặc điều khiển hệ thống.Tiến trình điều khiển (Client — UI / CLI / App): Chạy ở quyền User bình thường để người dùng tương tác.Vì là 2 tiến trình khác nhau nên chúng không gọi hàm trực tiếp của nhau được $\rightarrow$ Named Pipe (\\.\pipe\...) chính là đường dây nóng nối 2 tiến trình này lại:Nhanh & sạch hơn localhost (TCP/HTTP): Dữ liệu đi thẳng qua RAM của nhân Windows, không qua tầng mạng và không cần mở port (tránh xung đột port hoặc bị app khác quét).Bảo mật ở tầng nhân OS: Server có thể hỏi thẳng nhân Windows xem PID nào, User nào đang kết nối vào ống (Bước 3) để chặn tiến trình lạ — điều mà socket 127.0.0.1 không làm được.