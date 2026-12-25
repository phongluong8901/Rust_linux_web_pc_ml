- Nhóm 7: Học Đa phương thức (Multimodal Deep Learning)
Kết hợp đồng thời hình ảnh, văn bản và âm thanh trong cùng một không gian biểu diễn.
vit-patch-encoder (candle): Tự viết Vision Transformer (ViT) cắt ảnh thành các patch $16 \times 16$, chiếu tuyến tính, gắn Positional Embedding và phân loại qua [CLS] token.
contrastive-clip-loss (burn): Hiện thực hàm mất mát đối xứng InfoNCE / Contrastive Loss để kéo vector ảnh và văn bản khớp nhau lại gần trong không gian chung.
vlm-projector-bridge (candle): Dựng cầu nối MLP/Cross-Attention (kiểu LLaVA) chiếu đặc trưng từ Vision Encoder vào không gian embedding của LLM để hỏi đáp trực tiếp trên ảnh.