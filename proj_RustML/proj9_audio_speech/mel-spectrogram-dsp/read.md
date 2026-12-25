Bắt đầu Nhóm 9 (Âm thanh, Giọng nói & Tín hiệu — Audio & Speech AI) với Project 1: mel-spectrogram-dsp (rustfft + hound) — tự tính biến đổi Fourier ngắn hạn (STFT), bộ lọc Mel và xuất phổ Log-Mel Spectrogram chuẩn đầu vào cho các mô hình âm thanh (như Whisper, Silero VAD hay các bộ mã hóa giọng nói).

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của pipeline DSP âm thanh:

Khung trượt (Framing) & Cửa sổ Hann (Hann Window):
Tín hiệu WAV thường ở 16 kHz (mẫu f32 chuẩn hóa về [-1.0, 1.0]). Ta chia thành các khung độ dài n_fft (ví dụ 400 mẫu = 25 ms), bước nhảy hop_length (160 mẫu = 10 ms), rồi nhân với cửa sổ Hann để giảm rò rỉ phổ (spectral leakage) ở hai đầu khung.
STFT & Phổ năng lượng (Power Spectrum):
Chạy FFT trên từng khung bằng rustfft, lấy $\vert{}X(k)\vert{}^2$ (bình phương biên độ) cho n_fft / 2 + 1 dải tần tuyến tính.
Mel Filterbank & Log-Mel:
Tai người nghe tần số theo thang logarit gần đúng hơn thang Hz. Công thức đổi chuẩn:
$$\text{mel}(f) = 2595 \cdot \log_{10}\!\left(1 + \frac{f}{700}\right)$$
Ánh xạ các dải tần tuyến tính qua bộ lọc tam giác n_mels (ví dụ 80), rồi nén logarit $\log_{10}(\max(E, 10^{-10}))$ để tạo ma trận [frames][n_mels].

Lộ trình 2 bước cho mel-spectrogram-dsp:

Bước 1: Tự sinh file WAV mẫu (sine_sweep.wav bằng hound nếu chưa có file thật), dựng Framing + Hann Window + STFT (rustfft) + Mel Filterbank + Log-Mel, in bản đồ nhiệt ASCII và thống kê kích thước ma trận phổ.
Bước 2: Bổ sung đọc file WAV thật qua tham số CLI, xuất ma trận Log-Mel ra file nhị phân/CSV cho pipeline AI và kiểm chứng tính bất biến khi đổi độ dài khung.