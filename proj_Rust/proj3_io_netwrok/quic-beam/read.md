Bắt đầu Project 3: quic-beam — Công cụ truyền file P2P siêu tốc qua QUIC (quinn + blake3).

Lộ trình 4 bước thực chiến:

Bước 1: Thiết lập kết nối QUIC/UDP + TLS 1.3 (quinn + tự ký chứng chỉ bằng rcgen), chạy song song 2 chế độ recv (Server) và send (Client) trao đổi qua Bi-directional Stream.

Bước 2: Truyền file có Header Metadata (tên file, kích thước, tổng hash blake3), hiển thị tốc độ truyền (MB/s) và tự động kiểm tra toàn vẹn dữ liệu ở đầu nhận.

Bước 3: Chia file thành các Chunk cố định (vd: 1 MB), mở nhiều QUIC Stream song song (Multiplexing) để tận dụng tối đa băng thông và loại bỏ Head-of-Line blocking.

Bước 4: Hỗ trợ Resume (Truyền tiếp khi rớt mạng) — đầu nhận quét các chunk đã có và khớp mã blake3, báo lại danh sách chunk còn thiếu để đầu gửi chỉ bắn nốt phần thiếu.

