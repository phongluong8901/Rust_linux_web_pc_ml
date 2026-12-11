Bắt đầu Nhóm 1 (Tầng 5) với Project 1/3: fast-astar (Lõi A* Pathfinding & 2D LiDAR Raycast cho Python bằng pyo3 + maturin).

Lộ trình 4 bước của fast-astar:

Bước 1: Dựng khung pyo3 + maturin, biên dịch ra .pyd và import fast_astar thành công trong Python.

Bước 2: Viết lõi A Pathfinding* trên lưới 2D trong Rust và benchmark so trực tiếp với Python thuần.

Bước 3: Giải phóng GIL (py.allow_threads) kết hợp rayon để tìm hàng trăm đường đi song song đa nhân.

Bước 4: Thêm 2D LiDAR Raycast (bắn tia quét vật cản đa luồng) trả mảng khoảng cách về Python.

# ---
maturin develop --release
python -c "import fast_astar; print(fast_astar.hello_rust('Phong'))"

cargo add rayon