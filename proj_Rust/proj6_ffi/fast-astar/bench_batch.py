import random
import time
import fast_astar

WIDTH, HEIGHT = 250, 250
NUM_QUERIES = 200
random.seed(42)

# Tạo bản đồ 250x250 với ~25% vật cản
grid = [1 if random.random() < 0.25 else 0 for _ in range(WIDTH * HEIGHT)]
free_cells = [(i % WIDTH, i // WIDTH) for i, v in enumerate(grid) if v == 0]

# Tạo ngẫu nhiên 200 cặp (start, goal) hợp lệ
queries = [
    (random.choice(free_cells), random.choice(free_cells))
    for _ in range(NUM_QUERIES)
]

# 1. Gọi Rust tuần tự từng truy vấn từ vòng lặp Python (mỗi lần đều copy grid qua FFI)
t0 = time.perf_counter()
seq_res = [fast_astar.find_path(grid, WIDTH, HEIGHT, s, g) for s, g in queries]
t_seq = (time.perf_counter() - t0) * 1000

# 2. Gọi Rust Batch: chỉ truyền grid 1 lần + nhả GIL + Rayon chạy song song đa nhân
t0 = time.perf_counter()
par_res = fast_astar.find_paths_batch(grid, WIDTH, HEIGHT, queries)
t_par = (time.perf_counter() - t0) * 1000

found_seq = sum(1 for p in seq_res if p is not None)
found_par = sum(1 for p in par_res if p is not None)

print(f"Batch {NUM_QUERIES} queries | Map {WIDTH}x{HEIGHT} | Found: {found_seq} == {found_par}")
print(f"  - Rust tuan tu (Python loop)    : {t_seq:.2f} ms")
print(f"  - Rust song song (GIL + Rayon)  : {t_par:.2f} ms")
print(f"  - Tang toc them (Batch/Rayon)   : {t_seq / t_par:.1f}x")