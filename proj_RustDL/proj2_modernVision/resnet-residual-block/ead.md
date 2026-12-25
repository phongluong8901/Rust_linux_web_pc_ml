Bước 2: Code hoàn chỉnh (src/main.rs)
Dự án này tự dựng đầy đủ kiến trúc ResNet (ResidualBlock có Skip Connection + BatchNorm + Global Average Pooling) và chạy thí nghiệm đối chứng:

Xây 2 mạng sâu 10 block giống hệt nhau: Plain CNN (tắt Skip Connection) vs ResNet (bật Skip Connection).

Chạy Forward + Backward rồi đo độ lớn gradient (L2 norm) tại lớp Conv đầu tiên -> thấy trực tiếp hiện tượng Vanishing Gradient ở Plain CNN và cách Skip Connection giữ đường truyền gradient khỏe ở ResNet.

Chạy vòng lặp train nhanh với CrossEntropyLoss + SGD để verify loss giảm đều.