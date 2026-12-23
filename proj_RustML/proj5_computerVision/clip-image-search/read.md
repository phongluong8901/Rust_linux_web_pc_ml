Sang Project 3 (project cuối cùng của Nhóm 5 — Computer Vision): clip-image-search (candle-core + candle-nn + image) — xây dựng kiến trúc CLIP (Vision Encoder + Text Encoder) để tìm kiếm ảnh trong thư mục cục bộ bằng mô tả văn bản tự nhiên.

Để không bị cảm giác "mô phỏng" như bài OCR vừa rồi, lần này ta dùng Candle để tự huấn luyện thật một mạng Mini-CLIP bằng hàm mất mát Contrastive Loss (InfoNCE) ngay trên CPU (chỉ mất chưa tới 1 giây), giúp Vision Encoder và Text Encoder thực sự học cách đưa ảnh và chữ khớp nghĩa về cùng một không gian vector.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của CLIP:

Kiến trúc 2 nhánh độc lập (Dual Encoder):
Vision Encoder nhận ảnh [B, 3, H, W] $\rightarrow$ nén thành vector đặc trưng $v \in \mathbb{R}^D$.
Text Encoder nhận chuỗi token từ câu mô tả $\rightarrow$ nén thành vector đặc trưng $t \in \mathbb{R}^D$ có cùng số chiều $D$.
Chuẩn hóa L2 (L2 Normalization) & Cosine Similarity:
Cả hai vector ảnh và chữ đều được chuẩn hóa về độ dài bằng 1.0 ($\hat{v} = v / \Vert{}v\Vert{}$, $\hat{t} = t / \Vert{}t\Vert{}$). Khi đó, tích vô hướng $\hat{v} \cdot \hat{t}^T$ chính là Cosine Similarity (nằm trong [-1, 1]).
Hàm mất mát tương phản (Symmetric InfoNCE Loss):
Với $N$ cặp (ảnh, chữ) trong 1 batch, ta tính ma trận độ tương đồng $N \times N$. CLIP ép các phần tử trên đường chéo chính (cặp ảnh-chữ đúng của nhau) tiến về 1.0, và đẩy toàn bộ các phần tử ngoài đường chéo (cặp sai) về 0 hoặc âm bằng CrossEntropyLoss theo cả 2 chiều (ảnh $\rightarrow$ chữ và chữ $\rightarrow$ ảnh).

Lộ trình 2 bước cho clip-image-search:

Bước 1: Dựng kiến trúc Mini-CLIP (VisionEncoder + TextEncoder), huấn luyện thật bằng Symmetric InfoNCE Loss trên 4 khái niệm ảnh-chữ, xuất trọng số ra mini_clip.safetensors và kiểm chứng ma trận Cosine Similarity.
Bước 2: Dựng Local Image Search Engine — sinh một thư mục ảnh .png cục bộ, lập chỉ mục (index) vector ảnh bằng VisionEncoder đã học, rồi gõ mô tả văn bản tự nhiên để tìm Top-K ảnh khớp nhất.