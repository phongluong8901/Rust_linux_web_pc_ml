import math
import random
import time
import fast_vec

NUM_VECS = 10_000
DIM = 384
TOP_K = 5
random.seed(42)

# Tạo 10,000 vector ngẫu nhiên 384 chiều (dạng phẳng để truyền qua FFI gọn nhất)
query = [random.uniform(-1.0, 1.0) for _ in range(DIM)]
corpus_flat = [random.uniform(-1.0, 1.0) for _ in range(NUM_VECS * DIM)]


def cosine_topk_py(query, corpus_flat, dim, top_k):
    norm_q = math.sqrt(sum(x * x for x in query))
    scores = []
    for i in range(0, len(corpus_flat), dim):
        vec = corpus_flat[i : i + dim]
        dot = sum(a * b for a, b in zip(query, vec))
        norm_b = math.sqrt(sum(b * b for b in vec))
        score = dot / (norm_q * norm_b) if norm_b > 0 else 0.0
        scores.append((i // dim, score))
    scores.sort(key=lambda x: x[1], reverse=True)
    return scores[:top_k]


t0 = time.perf_counter()
py_res = cosine_topk_py(query, corpus_flat, DIM, TOP_K)
t_py = (time.perf_counter() - t0) * 1000

t0 = time.perf_counter()
rs_res = fast_vec.cosine_topk(query, corpus_flat, DIM, TOP_K)
t_rs = (time.perf_counter() - t0) * 1000

print(f"Search {NUM_VECS:,} vecs x {DIM}D | Top-{TOP_K}")
print(f"  - Python Top-1 : idx={py_res[0][0]}, score={py_res[0][1]:.6f} ({t_py:.2f} ms)")
print(f"  - Rust   Top-1 : idx={rs_res[0][0]}, score={rs_res[0][1]:.6f} ({t_rs:.2f} ms)")
print(f"  - Speedup      : {t_py / t_rs:.1f}x")