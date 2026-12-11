Bắt đầu Project 5: Real-Time File System & Registry Watcher với I/O Completion Ports (win-watch).

Đây là nền tảng của các hệ thống EDR / Antivirus / Hot-Reload Engine trên Windows — tương đương bộ đôi inotify + epoll/io_uring bên Linux.

Lộ trình 4 bước thực chiến:

Bước 1: Giám sát thư mục thời gian thực bằng ReadDirectoryChangesW — bắt ngay mọi sự kiện tạo, xóa, sửa, đổi tên file từ nhân Windows.

Bước 2: Nâng cấp sang Overlapped Async I/O + I/O Completion Ports (IOCP) (CreateIoCompletionPort, GetQueuedCompletionStatus) — kiến trúc I/O bất đồng bộ hiệu năng cao nhất của Windows để theo dõi đồng thời nhiều thư mục không bị block.

Bước 3: Giám sát thay đổi Windows Registry thời gian thực (RegNotifyChangeKeyValue) — phát hiện ngay khi có tiến trình sửa khóa tự khởi động (HKCU\...\Run).

Bước 4: Tổng hợp thành Mini-HIDS Monitor có bộ lọc cảnh báo (phát hiện file .exe/.ps1/.bat lạ xuất hiện hoặc Registry bị sửa) và ghi log chuẩn JSONL.