- Nhóm 8: Vector Database, RAG & AI Agents
Xây dựng hạ tầng trí nhớ và điều phối công cụ cho ứng dụng AI.
mini-hnsw-vectordb (rayon + serde): Tự cài đặt chỉ mục đồ thị HNSW (Hierarchical Navigable Small World) để tìm kiếm láng giềng gần nhất (ANN) trên hàng trăm nghìn vector trong vài mili-giây.
local-rag-engine (ort + rusqlite + candle): Ghép nối hoàn chỉnh pipeline RAG cục bộ: Chunking → Embedding → Hybrid Search (BM25 + Cosine) → Reranker → Sinh câu trả lời bằng LLM.
rust-agent-runtime (tokio + reqwest + serde_json): Xây dựng bộ điều phối AI Agent chạy vòng lặp ReAct (Think → Tool Call → Observe) với hệ thống plugin công cụ an toàn và bộ nhớ hội thoại SQLite.