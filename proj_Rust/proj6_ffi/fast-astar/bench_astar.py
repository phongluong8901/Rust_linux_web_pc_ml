import heapq
import random
import time
import fast_astar

WIDTH, HEIGHT = 250, 250
random.seed(42)

# Tạo bản đồ 250x250 với ~25% vật cản
grid = [1 if random.random() < 0.25 else 0 for _ in range(WIDTH * HEIGHT)]
start = (0, 0)
goal = (WIDTH - 1, HEIGHT - 1)
grid[start[1] * WIDTH + start[0]] = 0
grid[goal[1] * WIDTH + goal[0]] = 0


def astar_python(grid, width, height, start, goal):
    n = width * height
    start_idx = start[1] * width + start[0]
    goal_idx = goal[1] * width + goal[0]
    INF = 10**9

    g_score = [INF] * n
    came_from = [-1] * n
    g_score[start_idx] = 0
    open_heap = [(abs(start[0] - goal[0]) + abs(start[1] - goal[1]), 0, start_idx)]

    while open_heap:
        _, g, idx = heapq.heappop(open_heap)
        if idx == goal_idx:
            path = []
            cur = goal_idx
            while cur != -1:
                path.append((cur % width, cur / width))
                if cur == start_idx:
                    break
                cur = came_from[cur]
            path.reverse()
            return path

        if g > g_score[idx]:
            continue

        x = idx % width
        y = idx // width
        next_g = g + 1

        if x > 0:
            n_idx = idx - 1
            if grid[n_idx] == 0 and next_g < g_score[n_idx]:
                g_score[n_idx] = next_g
                came_from[n_idx] = idx
                heapq.heappush(open_heap, (next_g + abs(x - 1 - goal[0]) + abs(y - goal[1]), next_g, n_idx))
        if x + 1 < width:
            n_idx = idx + 1
            if grid[n_idx] == 0 and next_g < g_score[n_idx]:
                g_score[n_idx] = next_g
                came_from[n_idx] = idx
                heapq.heappush(open_heap, (next_g + abs(x + 1 - goal[0]) + abs(y - goal[1]), next_g, n_idx))
        if y > 0:
            n_idx = idx - width
            if grid[n_idx] == 0 and next_g < g_score[n_idx]:
                g_score[n_idx] = next_g
                came_from[n_idx] = idx
                heapq.heappush(open_heap, (next_g + abs(x - goal[0]) + abs(y - 1 - goal[1]), next_g, n_idx))
        if y + 1 < height:
            n_idx = idx + width
            if grid[n_idx] == 0 and next_g < g_score[n_idx]:
                g_score[n_idx] = next_g
                came_from[n_idx] = idx
                heapq.heappush(open_heap, (next_g + abs(x - goal[0]) + abs(y + 1 - goal[1]), next_g, n_idx))
    return None


t0 = time.perf_counter()
py_path = astar_python(grid, WIDTH, HEIGHT, start, goal)
t_py = (time.perf_counter() - t0) * 1000

t0 = time.perf_counter()
rs_path = fast_astar.find_path(grid, WIDTH, HEIGHT, start, goal)
t_rs = (time.perf_counter() - t0) * 1000

print(f"Map {WIDTH}x{HEIGHT} | Path len: Python={len(py_path)} vs Rust={len(rs_path)}")
print(f"  - Python : {t_py:.2f} ms")
print(f"  - Rust   : {t_rs:.2f} ms")
print(f"  - Speedup: {t_py / t_rs:.1f}x")