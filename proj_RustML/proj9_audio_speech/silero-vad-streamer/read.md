Sang Project 2 của Nhóm 9: silero-vad-streamer (cpal + ort) — chạy mô hình Silero VAD (Voice Activity Detection) theo thời gian thực trên luồng micro (hoặc file WAV) để tự động cắt đúng đoạn có giọng nói và bỏ qua khoảng lặng.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của Silero VAD:

Khung đầu vào cố định theo sample rate:
Ở 16 kHz, Silero VAD xử lý từng cửa sổ 512 mẫu (32 ms), kèm theo trạng thái ẩn state (hoặc h/c ở bản ONNX cũ) được giữ qua từng khung để mô hình nhớ ngữ cảnh âm thanh liên tiếp.
Hysteresis / Hangover (tránh chớp nháy khi nói ngắt quãng):
Dùng 2 ngưỡng: ngưỡng bật (vd 0.55) để bắt đầu ghi đoạn giọng nói, và bộ đệm đuôi (hangover) (vd 10–15 khung ~ 300–480 ms) sau khi xác suất tụt xuống để không cắt cụt phụ âm cuối câu.
Chế độ kép (Micro thật + Fallback offline):
Nếu có file silero_vad.onnx, ta chạy suy luận ONNX thật qua ort; nếu chưa tải model, ta vẫn dựng sẵn bộ tính năng lượng RMS + chuyển trạng thái VAD để kiểm chứng luồng cpal và logic cắt đoạn.