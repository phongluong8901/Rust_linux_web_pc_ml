Bắt đầu Nhóm 1 (RustPC — OS & TUI) với Project 1: mini-htop (ratatui + sysinfo).

Lộ trình 3 bước cho mini-htop:

Bước 1: Dựng giao diện Terminal (TUI) bằng ratatui + đọc thông số CPU tổng, RAM, Swap theo thời gian thực bằng sysinfo, vẽ thanh trạng thái (Gauge) và bấm q để thoát.

Bước 2: Thêm Bảng tiến trình (Process Table) sắp xếp theo CPU/RAM, di chuyển lên/xuống bằng phím mũi tên và bấm k để kill tiến trình.

Bước 3: Thêm Biểu đồ CPU từng nhân, Tìm kiếm tiến trình (/) và theo dõi Lưu lượng Mạng.