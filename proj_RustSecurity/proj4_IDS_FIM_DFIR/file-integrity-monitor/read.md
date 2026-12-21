Sang Project 2 của Nhóm 4 (Phát hiện Xâm nhập, Giám sát Toàn vẹn & SIEM): file-integrity-monitor (blake3 + rusqlite + notify) — công cụ FIM (File Integrity Monitoring) băm toàn bộ thư mục cấu hình/tệp thực thi bằng BLAKE3, dựng Merkle Root cho cả cây thư mục, lưu baseline vào SQLite và phát hiện mọi thay đổi (sửa nội dung, thêm, xóa, đổi quyền readonly).

Lộ trình 2 bước cho file-integrity-monitor:

Bước 1: Dựng lệnh init (quét thư mục mục tiêu, băm BLAKE3 từng tệp, tính Merkle Root toàn thư mục và lưu baseline vào fim_baseline.db) và lệnh scan (kiểm toán đối chiếu với baseline, báo cáo chính xác tệp bị MODIFIED, ADDED, DELETED, PERM_CHANGED).
Bước 2: Bổ sung chế độ watch giám sát thời gian thực bằng crate notify — tự động băm lại tệp ngay khi có sự kiện ghi/xóa/tạo mới từ hệ điều hành và phát cảnh báo tức thì.