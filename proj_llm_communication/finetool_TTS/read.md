Vì sao tác giả chọn Spark-TTS để fine-tune?
Model gốc chưa nói được tiếng Việt (dễ thấy rõ hiệu quả fine-tune): Spark-TTS gốc được huấn luyện chủ yếu bằng tiếng Anh và tiếng Trung, nên khi cho đọc tiếng Việt sẽ bị sai dấu và lơ lớ đến mức không nghe ra nội dung [01:06]. Tác giả chọn đúng trường hợp này để làm ví dụ minh họa trực quan cho bài toán "dạy một model chưa biết tiếng Việt nói được tiếng Việt" và dễ so sánh sự cải thiện trước với sau khi fine-tune [01:37].

Kiến trúc cốt lõi là LLM sinh audio token: Thay vì sinh chữ như LLM thông thường, Spark-TTS dùng LLM để sinh ra 2 loại token âm thanh gồm Global token (32 token cho cả câu, mô tả chất giọng nam/nữ, cao độ, âm sắc) và Semantic token (50 token mỗi giây, mô tả nội dung câu nói), sau đó bộ BiCodec decoder sẽ chuyển các token này thành sóng âm [03:05].

Gắn LoRA và train được bằng Unsloth trên Colab miễn phí: Chính vì phần cốt lõi hoạt động như một LLM nhận prompt để dự đoán chuỗi token tiếp theo, tác giả có thể áp dụng thẳng kỹ thuật LoRA quen thuộc cùng thư viện Unsloth (giúp giảm VRAM và tăng tốc) để fine-tune ngay trên GPU T4 miễn phí của Google Colab [01:48].

# ---
Tóm tắt cách làm và kết quả trong video
Chuẩn bị dữ liệu: Dùng bộ dataset tiếng Việt 25 giờ (1 giọng nữ) của InfoRe trên Hugging Face, đổi tên cột, lọc bỏ các đoạn trên 15 giây, chuyển về tần số 16 kHz cho BiCodec và chỉ trích 2.000 câu để làm mẫu demo cho nhanh [07:36].

Chuyển audio thành chuỗi token để train: Dùng BiCodec tách mỗi đoạn audio thành Global token và Semantic token, rồi ghép chung với câu văn bản (transcript) thành chuỗi prompt để LLM học cách sinh ra audio token từ văn bản tiếng Việt [08:52].

Huấn luyện với LoRA & Unsloth: Tác giả cấu hình LoRA (bản gốc tối ưu cho Colab T4 miễn phí với batch size 2, gradient accumulation 4; khi quay video thì chạy trên GPU L4 với batch size 8 cho nhanh) [10:28].

Kết quả thực tế:

Trước khi fine-tune: Đọc câu tiếng Việt hoàn toàn không nghe hiểu nổi [13:40].

Sau 2 epoch (500 step, khoảng 3,5 phút trên L4): Bắt đầu nghe ra được câu tiếng Việt nhưng giọng vẫn còn rất lơ lớ kiểu tiếng Trung [18:54].

Sau 5 epoch (1.250 step): Đọc rõ hơn một chút nhưng vẫn còn lơ lớ do mới train thử trên 2.000 mẫu; tác giả nhấn mạnh muốn đọc hay và tự nhiên hơn thì cần train trên toàn bộ bộ dữ liệu với nhiều bước hơn [21:43].

# ---
1. Nhóm được Unsloth hỗ trợ fine-tune chính thức (cùng kiểu với Spark-TTS)ModelBackbone & CỡAudio CodecTiếng Việt gốcChạy CPU / EdgeĐiểm nổi bậtOrpheus-TTS (Canopy Labs)Llama 3BSNAC (83 tok/s)Chưa tối ưu (cần fine-tune)Nặng (3B, có bản GGUF nhưng CPU chậm)Biểu cảm cực tốt, hỗ trợ thẻ cảm xúc như <laugh>, <sigh>, độ trễ streaming thấp trên GPU.Sesame CSM-1BLlama 1BMimiChưa tối ưuTrung bình - nặng trên CPU thuầnMạnh về ngữ điệu hội thoại tự nhiên, hiểu ngữ cảnh câu trước đó để đọc có hồn hơn.Llama-OuteTTS-1.0Llama 1BWavTokenizer / DACHạn chếKhá ổn qua llama.cpp (GGUF)Thiết kế thân thiện với hệ sinh thái llama.cpp, dễ chạy local kiểu LLM thông thường.Llasa (HKUST)Llama 1B / 3BXCodec2 (50 tok/s, 1 codebook)Hạn chếTrung bình (bản 1B)Kiến trúc single-codebook rất gần với Spark-TTS, đơn giản hóa việc train mở rộng vocab cho LLM.

2. Nhóm cùng cỡ siêu nhẹ (~0.3B - 0.6B) & đáng chú ý cho tiếng ViệtModelBackbone & CỡAudio CodecTiếng ViệtChạy CPU / EdgeĐiểm nổi bậtNeuTTS Air (Neuphonic) & VieNeu-TTSQwen 0.5B (và bản 0.3B / v3 Turbo)NeuCodec (hỗ trợ ONNX)VieNeu-TTS rất tốt (đã train sẵn ~1000 giờ Việt)Chạy mượt trên CPU (có sẵn GGUF Q4 / ONNX, không cần PyTorch)Giống Spark-TTS ở lõi Qwen 0.5B; bản VieNeu-TTS của cộng đồng Việt hỗ trợ đọc trộn Anh-Việt và clone giọng chỉ với 3-5 giây audio.Qwen3-TTS (Alibaba)Qwen 0.6B / 1.7BSpeech Tokenizer riêngHỗ trợ 10 ngôn ngữ chính (Việt cần fine-tune thêm)Ưu tiên GPU / Apple SiliconClone giọng từ 3 giây mẫu và hỗ trợ mô tả giọng bằng prompt (voice design) rất tốt.CosyVoice 2 / 3 (Alibaba)Qwen 0.5BSingle-codebook + Flow Matching (25 tok/s)Mạnh Trung/Anh, Việt cần fine-tuneTối ưu cho GPU (Flow Matching khá nặng CPU)Chất lượng giọng cao, độ trễ streaming tốt trên GPU, nhiều phương ngữ.Chatterbox (Resemble AI)Llama 0.5B (có bản Nano nhỏ hơn)Diffusion / Codec riêngBản Multilingual hỗ trợ nhiều thứ tiếngBản Turbo/ONNX nhẹ hơn, nhưng vẫn hợp GPU hơn CPUClone giọng 5-10 giây khá ổn, dễ kiểm soát độ nhấn nhá.

# ---
Bảng so sánh dự kiến khi kéo về chạy thuần CPUModelKiến trúcCách fine-tune ColabĐịnh dạng chạy CPUDung lượng (~)Tốc độ CPU (RTF*)Tiếng Việt khi train ít dataPiper TTSVITSResume .ckptONNX~60 MB0.1 - 0.3 (rất nhanh)Tốt (có sẵn gốc vi_VN)MMS-TTS (vie)VITSfinetune-hf-vitsONNX / PyTorch~70 - 140 MB0.15 - 0.35 (rất nhanh)Tốt (có sẵn gốc vie)OuteTTS-500MLLM + CodecUnsloth LoRAGGUF Q4 + Codec~500 - 650 MB~0.6 - 1.5Yếu (cần nhiều data)Spark-TTS-0.5BLLM + BiCodecUnsloth LoRAPyTorch / GGUF~1.0 - 1.6 GB (hoặc ~800 MB Q4)~1.0 - 3.0Yếu (cần nhiều data)VieNeu-TTSLLM + CodecLoRA (peft)PyTorch (hoặc GGUF bản cũ)~440 MB (Q4) - 1.1 GB (BF16)