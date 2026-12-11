import random
import time
import fast_astar

WIDTH, HEIGHT = 250, 250
NUM_FRAMES = 1000
NUM_RAYS = 360
MAX_RANGE = 60.0
random.seed(42)

grid = [1 if random.random() < 0.15 else 0 for _ in range(WIDTH * HEIGHT)]
free_cells = [(float(i % WIDTH) + 0.5, float(i // WIDTH) + 0.5) for i, v in enumerate(grid) if v == 0]
origins = [random.choice(free_cells) for _ in range(NUM_FRAMES)]

t0 = time.perf_counter()
scans = fast_astar.lidar_scan_batch(grid, WIDTH, HEIGHT, origins, NUM_RAYS, MAX_RANGE)
elapsed_ms = (time.perf_counter() - t0) * 1000

total_rays = NUM_FRAMES * NUM_RAYS
print(f"LiDAR Batch: {NUM_FRAMES} frames x {NUM_RAYS} rays = {total_rays:,} rays")
print(f"  - Tong thoi gian : {elapsed_ms:.2f} ms")
print(f"  - Toc do         : {total_rays / (elapsed_ms / 1000):,.0f} rays/sec")
print(f"  - Mau 5 tia dau  : {[round(d, 2) for d in scans[0][:5]]}")