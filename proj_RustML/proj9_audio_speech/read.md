- Nhóm 9: Âm thanh, Giọng nói & Tín hiệu (Audio & Speech AI)
Xử lý tín hiệu số (DSP) kết hợp mô hình AI cho âm thanh thời gian thực.
mel-spectrogram-dsp (rustfft + hound): Tự tính biến đổi Fourier ngắn hạn (STFT), bộ lọc Mel và xuất phổ Mel-Spectrogram chuẩn đầu vào cho các mô hình âm thanh.
silero-vad-streamer (cpal + ort): Chạy mô hình Silero VAD (Voice Activity Detection) theo thời gian thực trên luồng micro để tự động cắt đúng đoạn có giọng nói và bỏ qua khoảng lặng.
local-tts-synthesizer (ort + cpal): Nạp mô hình Text-to-Speech nhẹ dạng ONNX (như Piper/Kokoro) để chuyển văn bản thành giọng nói offline và phát trực tiếp ra loa.