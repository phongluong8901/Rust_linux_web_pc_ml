- Nhóm 5: Tinh chỉnh Hiệu quả & Căn chỉnh (Fine-tuning, LoRA & Alignment)
Tùy biến mô hình lớn trên phần cứng hạn chế mà không cần huấn luyện lại toàn bộ trọng số.
lora-adapter-trainer (candle): Tự viết lớp LoRA (Low-Rank Adaptation) đóng băng ma trận trọng số gốc $W$ và chỉ cập nhật 2 ma trận hạng thấp $A \times B$, sau đó gộp (merge) lại thành 1 file safetensors.
dpo-preference-trainer (burn / candle): Hiện thực hàm mất mát DPO (Direct Preference Optimization) để căn chỉnh mô hình theo cặp câu trả lời (chosen vs. rejected) mà không cần mạng Reward riêng.
knowledge-distillation-lab (burn): Cài đặt quá trình chưng cất tri thức (KL Divergence trên soft logits + Temperature) truyền năng lực từ mô hình Teacher lớn sang Student nhỏ.