import json
import os
import random
import time
import fast_jsonl

LOG_FILE = "sample_logs.jsonl"
NUM_LINES = 500_000

# 1. Tạo file log mẫu ~45MB nếu chưa có
if not os.path.exists(LOG_FILE):
    print(f"Dang tao {NUM_LINES:,} dong log mau...")
    levels = ["INFO", "INFO", "INFO", "WARN", "ERROR"]
    services = ["auth", "gateway", "rag-search", "worker-ai", "db-sync"]
    random.seed(42)
    with open(LOG_FILE, "w", encoding="utf-8") as f:
        for i in range(NUM_LINES):
            lvl = levels[i % len(levels)]
            srv = services[i % len(services)]
            lat = round(random.uniform(1.5, 250.0), 2)
            f.write(f'{{"id":{i},"level":"{lvl}","service":"{srv}","latency_ms":{lat},"msg":"ok"}}\n')

file_mb = os.path.getsize(LOG_FILE) / (1024 * 1024)


def analyze_python(path):
    valid = 0
    levels = {}
    srv_sum = {}
    srv_cnt = {}
    with open(path, "r", encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            obj = json.loads(line)
            valid += 1
            lvl = obj["level"]
            srv = obj["service"]
            levels[lvl] = levels.get(lvl, 0) + 1
            srv_sum[srv] = srv_sum.get(srv, 0.0) + obj["latency_ms"]
            srv_cnt[srv] = srv_cnt.get(srv, 0) + 1
    avg = {k: srv_sum[k] / srv_cnt[k] for k in srv_sum}
    return valid, levels, avg


t0 = time.perf_counter()
py_valid, py_levels, py_avg = analyze_python(LOG_FILE)
t_py = (time.perf_counter() - t0) * 1000

t0 = time.perf_counter()
rs_valid, rs_levels, rs_avg = fast_jsonl.analyze_jsonl(LOG_FILE)
t_rs = (time.perf_counter() - t0) * 1000

print(f"File: {LOG_FILE} ({file_mb:.1f} MB | {rs_valid:,} lines)")
print(f"  - Khop ket qua : valid={py_valid == rs_valid}, levels={py_levels == rs_levels}")
print(f"  - Python       : {t_py:.2f} ms ({file_mb / (t_py / 1000):.1f} MB/s)")
print(f"  - Rust (Rayon) : {t_rs:.2f} ms ({file_mb / (t_rs / 1000):.1f} MB/s)")
print(f"  - Speedup      : {t_py / t_rs:.1f}x")