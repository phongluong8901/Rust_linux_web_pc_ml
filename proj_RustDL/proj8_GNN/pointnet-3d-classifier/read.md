Bước 2: Code hoàn chỉnh (src/main.rs)
Dự án này dựng trọn vẹn kiến trúc PointNet (Qi et al., 2017) trong 1 file duy nhất:

Shared Point-wise MLP (3 -> 32 -> 64 -> 128): Áp cùng một bộ trọng số lên từng điểm (x, y, z) độc lập trên tensor [B, N, 3].

Symmetric Global Max Pooling (max_dim(1)): Nén toàn bộ N điểm thành 1 vector đặc trưng toàn cục [B, 128]. Nhờ hàm max có tính đối xứng, thứ tự các điểm trong đám mây 3D có bị xáo trộn thế nào cũng cho ra cùng một vector duy nhất.

Phân loại 3 hình khối 3D: Tạo đám mây điểm 3D cho 3 vật thể (Hình cầu Sphere, Khối lập phương Cube, Hình trụ Cylinder), huấn luyện mạng phân loại, rồi chạy bài test xáo trộn thứ tự điểm (Permutation Invariance Check) để xác nhận max_diff == 0.0.