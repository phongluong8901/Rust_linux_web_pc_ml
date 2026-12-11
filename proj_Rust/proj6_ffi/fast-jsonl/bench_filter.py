import json
import time
import fast_jsonl

IN_FILE = "sample_logs.jsonl"
OUT_PY = "filtered_py.jsonl"
OUT_RS = "filtered_rs.jsonl"


def filter_python(in_path, out_path, level, min_latency):
    count = 0
    with open(in_path, "r", encoding="utf-8") as fin, open(out_path, "w", encoding="utf-8") as fout:
        for line in fin:
            if not line.strip():
                continue
            obj = json.loads(line)
            if obj["level"] == level and obj["latency_ms"] >= min_latency:
                fout.write(line)
                count += 1
    return count


t0 = time.perf_counter()
py_cnt = filter_python(IN_FILE, OUT_PY, "ERROR", 200.0)
t_py = (time.perf_counter() - t0) * 1000

t0 = time.perf_counter()
rs_cnt = fast_jsonl.filter_jsonl(IN_FILE, OUT_RS, "ERROR", 200.0)
t_rs = (time.perf_counter() - t0) * 1000

print(f"Filter (ERROR & latency >= 200ms) | Matched: Python={py_cnt:,} vs Rust={rs_cnt:,}")
print(f"  - Python       : {t_py:.2f} ms")
print(f"  - Rust (Rayon) : {t_rs:.2f} ms")
print(f"  - Speedup      : {t_py / t_rs:.1f}x")