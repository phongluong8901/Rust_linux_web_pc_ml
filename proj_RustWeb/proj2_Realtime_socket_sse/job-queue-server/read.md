Sang Nhóm 3 — Project 1: job-queue-server (Hàng đợi tác vụ bền vững lưu trên SQLite, đảm bảo job không mất khi server khởi động lại và xử lý an toàn khi nhiều Worker cùng kéo việc).

Lộ trình 4 bước:

Bước 1: Khởi tạo project, tạo bảng jobs trong SQLite và viết 2 API đầu tiên (POST /jobs để đẩy việc vào hàng đợi, GET /jobs để xem danh sách).

Bước 2: Viết API POST /jobs/claim dùng transaction SQLite để cấp phát job nguyên tử (tránh 2 Worker nhận trùng 1 job) kèm thời hạn giữ việc (lease_until).

Bước 3: Hoàn thiện POST /jobs/{id}/ack (báo hoàn thành) và POST /jobs/{id}/fail (tự tăng số lần thử, hẹn giờ thử lại theo backoff hoặc chuyển sang dead khi quá max_attempts).

Bước 4: Chạy tác vụ nền định kỳ (tokio::spawn + interval) tự thu hồi các job bị treo quá hạn lease_until (do Worker sập giữa chừng) về lại trạng thái pending.