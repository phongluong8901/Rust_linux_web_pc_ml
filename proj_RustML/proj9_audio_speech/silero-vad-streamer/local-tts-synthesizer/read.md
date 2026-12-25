Sang Project 3 (project cuối cùng của Nhóm 9 — Audio & Speech AI): local-tts-synthesizer (ort + cpal) — nạp mô hình Text-to-Speech nhẹ dạng ONNX (như Piper / Kokoro) để chuyển văn bản thành giọng nói offline, lưu file .wav dự phòng và phát trực tiếp ra loa qua cpal.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của pipeline TTS cục bộ:

Text $\rightarrow$ Phoneme / Token IDs:
Các mô hình như Piper (VITS) hoặc Kokoro thường nhận chuỗi input_ids (i64, shape [1, L]) đã ánh xạ từ âm vị/ký tự (kèm lengths, scales hoặc sid tùy bản export).
ONNX Vocoder / Acoustic Model $\rightarrow$ Waveform f32:
Đầu ra của session là mảng mẫu PCM chuẩn hóa [-1.0, 1.0] ở 22050 Hz hoặc 24000 Hz.
Phát loa thời gian thực (cpal output stream) + Chế độ fallback:
Nếu có file tts_model.onnx, chương trình chạy suy luận ONNX qua ort; nếu chưa tải model, bộ tổng hợp âm mẫu (harmonic + envelope + formant đơn giản) vẫn sinh ra sóng âm thật để kiểm chứng toàn bộ đường ống ghi .wav và đẩy buffer ra loa.