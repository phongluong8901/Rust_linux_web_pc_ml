import random
import time
import fast_vec

NUM_VECS = 10_000
DIM = 384
TOP_K = 5
NUM_QUERIES = 50
random.seed(42)

corpus_flat = [random.uniform(-1.0, 1.0) for _ in range(NUM_VECS * DIM)]
queries = [[random.uniform(-1.0, 1.0) for _ in range(DIM)] for _ in range(NUM_QUERIES)]

# 1. Nạp corpus vào VectorIndex 1 lần duy nhất
t0 = time.perf_counter()
index = fast_vec.VectorIndex(DIM)
index.add_batch(corpus_flat)
t_build = (time.perf_counter() - t0) * 1000

# 2. Chạy 50 truy vấn liên tiếp
t0 = time.perf_counter()
for q in queries:
    res = index.search(q, TOP_K)
t_search_total = (time.perf_counter() - t0) * 1000
t_per_query = t_search_total / NUM_QUERIES

print(f"VectorIndex ({index.len():,} vecs x {DIM}D)")
print(f"  - Nap index (1 lan)      : {t_build:.2f} ms")
print(f"  - 50 truy van lien tiep  : {t_search_total:.2f} ms")
print(f"  - Trung binh / 1 truy van: {t_per_query:.3f} ms (so voi Python ~451 ms -> ~{451.78 / t_per_query:.0f}x)")
print(f"  - Mau ket qua cuoi Top-1 : idx={res[0][0]}, score={res[0][1]:.6f}")