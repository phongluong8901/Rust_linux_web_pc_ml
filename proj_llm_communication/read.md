1. Nhóm STT Local (thay cho faster-whisper small)
faster-whisper (các cỡ khác)	
tiny: ~75 MB


base: ~145 MB


small: ~480 MB


medium: ~1.5 GB


large-v3-turbo: ~1.6 GB

tiny yếu; base vừa; small trở lên tốt	Không (batch từng đoạn)	Cùng lib đang dùng, chỉ đổi biến WHISPER_MODEL trong .env. Lên medium hay large-v3-turbo chuẩn hơn nhưng CPU chạy khá nặng.

PhoWhisper (VinAI)	
tiny: ~75–150 MB


base: ~145–290 MB


small: ~480–970 MB


medium: ~1.5–3 GB

Rất tốt (fine-tune riêng tiếng Việt & giọng vùng miền)	Không	Phải dùng bản đã convert sang CTranslate2 (faster-whisper) hoặc GGML (whisper.cpp) để chạy nhanh trên CPU thay vì PyTorch gốc.

(GGML nén sẵn)	
tiny Q5: ~30–40 MB


base Q5: ~57–65 MB


small Q5: ~180–195 MB

Giống Whisper gốc	Không (có demo sliding window)	Rất nhẹ ổ cứng và RAM nhờ nén sẵn lượng tử hóa; hợp nhúng C++/Rust hoặc chạy ARM64 trên Orange Pi.

Sherpa-ONNX + Zipformer-30M (tiếng Việt)	~30–70 MB (gồm encoder, decoder, joiner, tokens)	Tốt cho hội thoại phổ thông	Có (streaming thật)	Ứng viên sáng giá nhất để thay thế cho nhánh streaming thực tế và đưa xuống Orange Pi 6; rất tiết kiệm CPU.

mall (FunASR / Sherpa-ONNX)	~230 MB (ONNX INT8)	Hạn chế hơn bản chuyên Việt (mạnh chính Trung/Anh/Nhật/Hàn)	Không (rất nhanh theo đoạn)	Chạy cực nhanh, có nhận diện cảm xúc/tiếng động, hợp bo mạch Linux từ 1GB RAM trở lên nếu bạn dùng chính tiếng Anh/Trung.

Vosk (Kaldi-based)	~30–50 MB (gói vi nhỏ)	Cơ bản (kém pha Anh-Việt)	Có	Cực nhẹ cho CPU yếu, nhưng chất lượng dấu câu và thuật ngữ tiếng Anh xen kẽ thường thua Zipformer và Whisper.

Moonshine	
tiny: ~30–50 MB


base: ~60–120 MB

Hạn chế (chủ yếu tối ưu tiếng Anh)	Gần real-time cho câu ngắn	Tốc độ CPU rất nhanh với câu lệnh ngắn tiếng Anh, chưa hợp làm assistant tiếng Việt.

2. Nhóm TTS Local (thay cho piper-tts)
Piper TTS (các cỡ khác)	
low: ~15–25 MB


medium: ~55–65 MB (bản đang dùng)


high: ~100–120 MB

Tốt (nhiều nhất ở bản medium)	Rất nhanh (RTF thấp)	Vẫn là điểm cân bằng tốt nhất giữa dung lượng, tốc độ và độ ổn định tiếng Việt trên CPU.

Sherpa-ONNX (VITS / Matcha)	~30–75 MB (tùy model)	Có (dùng được giọng VITS kiểu Piper xuất sang)	Rất nhanh	Lợi thế lớn nhất là dùng chung 1 runtime sherpa-onnx cho cả STT lẫn TTS, cực gọn khi đóng gói lên Orange Pi 6.

MMS-TTS (Meta, facebook/mms-tts-vie)	~140–150 MB (PyTorch); ~70–140 MB (nếu xuất ONNX)	Có hỗ trợ gốc vie	Nhanh	Cài nhanh qua transformers hoặc xuất ONNX; tuy nhiên ngữ điệu đọc tiếng Việt thường hơi đều/máy hơn vais1000.

Kokoro-82M (ONNX / PyTorch)	
PyTorch: ~320–350 MB


ONNX fp16/int8: ~85–170 MB (kèm file giọng)

Không phải ngôn ngữ gốc (mạnh Anh, Nhật, Trung, Pháp...)	Rất nhanh	Chất lượng giọng tiếng Anh rất tự nhiên so với dung lượng nhỏ; chỉ nên chọn nếu làm demo tiếng Anh hoặc tìm bản community fine-tune riêng.

MeloTTS	~150–200 MB	Hạn chế ở bản gốc	Nhanh	Khá nhẹ cho CPU, nhưng thế mạnh là Anh/Trung/Nhật/Hàn/châu Âu hơn tiếng Việt.

F5-TTS (checkpoint fine-tune Việt)	~1.2–1.5 GB (chưa tính vocoder ~50–100 MB)	Rất tự nhiên, clone giọng được	Chậm trên CPU (thường RTF > 1)	Hợp tạo file audio offline hoặc chạy trên GPU; khó dùng trực tiếp cho voice chat real-time trên CPU thuần.

3. 
Có đủ cả API STS lẫn Local STS (hiểu theo nghĩa Speech-to-Speech hội thoại end-to-end: nhận thẳng sóng âm vào và nhả thẳng sóng âm ra trong một mô hình/luồng duy nhất, bỏ qua bước dịch trung gian sang text như Cascade STT -> LLM -> TTS của 3 project vừa làm).

Về thực tế triển khai cuối năm 2026: API STS đã rất mượt cho tiếng Việt và độ trễ thấp, còn Local STS đa phần vẫn nặng (thường cần GPU để chạy kịp real-time) và tiếng Việt chưa tự nhiên bằng bản Cascade ghép model Việt riêng.

Gemini Live API (Google)	WebSocket 2 chiều (PCM ~16 kHz vào, ~24 kHz ra)	Tốt, trộn Anh-Việt ổn	Dùng chung google-genai SDK và API key bạn đang có; hỗ trợ ngắt lời (barge-in) gốc, tool calling, tùy chọn lấy kèm transcript	Các bản native-audio preview hay đổi tên model ID và giới hạn free tier

OpenAI Realtime API	WebSocket / WebRTC	Tốt (ngữ điệu tùy giọng)	Phản hồi rất nhanh, có sẵn server VAD/barge-in, chất lượng hội thoại tự nhiên	Trả phí theo token audio khá đắt so với ghép STT + LLM text + TTS rời

Alibaba Qwen-Omni Realtime (DashScope)	WebSocket streaming	Khá (mạnh chính Trung/Anh)	Giá thường mềm hơn OpenAI, đa phương thức tốt	Phụ thuộc region và hỗ trợ tiếng Việt có thể không đồng đều bằng Gemini

4. Nhóm Local STS (mã nguồn mở, tải về tự chạy)
Với cấu hình PC Intel Core i3-10105 (16GB RAM, không GPU rời) và Orange Pi 6 (8GB RAM), cần nhìn thẳng vào dung lượng file, VRAM/RAM và hỗ trợ tiếng Việt. (Các mức dung lượng dưới đây là ước tính gần đúng tùy định dạng lượng tử hóa FP16/BF16 hay INT4/Q4 và các file codec/vocoder đi kèm.)

Mini-Omni / Mini-Omni2 (nền Qwen2-0.5B)	~1–3 GB (kèm Whisper encoder + SNAC codec)	Tiếng Anh	Gần khả thi nhất để vọc (nhưng vẫn chậm trên CPU yếu)	Nhẹ nhất trong nhóm S2S mã nguồn mở, hợp đọc code hiểu kiến trúc S2S thực tế; chất lượng mức demo nghiên cứu

Moshi (Kyutai, ~7B)	
~14–15 GB (BF16)


~4–6 GB (nén 4-bit)

Tiếng Anh (và Pháp ở một số bản)	Không kịp real-time trên i3 CPU / OPi 6 (hợp GPU hoặc Apple Silicon)	Full-duplex thật (vừa nghe vừa nói cùng lúc, tự ngắt lời rất tự nhiên), có bản runtime Rust/Candle

Qwen2.5-Omni-3B (hoặc bản 7B / dòng Qwen3-Omni)	Bản 3B: ~6–8+ GB (FP16/BF16, kèm Talker/vocoder)	Trung, Anh (hiểu tiếng Việt khá, xuất giọng Việt tùy phiên bản)	Quá nặng cho CPU i3 / OPi 6 8GB; hợp chạy trên Colab T4/L4	Kiến trúc Thinker-Talker nổi tiếng (đa phương thức ảnh/video/audio vào -> text + audio ra), khó nén gọn vào Ollama/llama.cpp mặc định vì có nhánh audio talker riêng

GLM-4-Voice (~9B)	
~18 GB (BF16)


~6–8+ GB (INT4 + tokenizer)

Trung, Anh	Cần GPU	Độ trễ khá tốt trên GPU, nén speech token tần số thấp; yếu tiếng Việt

Freeze-Omni / LLaMA-Omni2	Base LLM + ~vài trăm MB adapter âm thanh	Anh, Trung	Phụ thuộc backbone (bản 0.5B–1.5B nhẹ hơn bản 7B–8B)	Gắn adapter nghe/nói đóng băng (freeze) lên LLM có sẵn — rất hay để nghiên cứu nếu muốn tự huấn luyện thêm tiếng Việt

Kimi-Audio / Step-AudioLớn (~7B+ trở lên)Trung, AnhCần GPU mạnhChất lượng audio tốt ở mức research, không hợp edge 8GB