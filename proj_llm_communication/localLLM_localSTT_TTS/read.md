# ----
STT (đang hiện log)	faster-whisper (CPU, int8)	small (Systran/faster-whisper-small, ~480 MB)	Tự tải qua Hugging Face Hub ở lần chạy đầu vào C:\Users\<user>\.cache\huggingface\hub

TTS	piper-tts (ONNX CPU)	vi_VN-vais1000-medium.onnx (~60 MB) + file .onnx.json	Gốc từ Hugging Face (rhasspy/piper-voices), nhưng đã tải sẵn về models\piper\ nên lúc chạy chỉ đọc từ ổ cứng

LLM	Ollama (127.0.0.1:11434)	qwen2.5:1.5b
# ---

mkdir localLLM_localSTT_TTS\adapters, localLLM_localSTT_TTS\static, localLLM_localSTT_TTS\samples, localLLM_localSTT_TTS\models\piper
cd localLLM_localSTT_TTS
New-Item adapters\__init__.py -ItemType File | Out-Null

# Copy cac file dung chung tu Project 2 (giu nguyen UI & LLM adapter)
Copy-Item ..\localLLM_apiSTT_TTS\metrics.py .\metrics.py
Copy-Item ..\localLLM_apiSTT_TTS\adapters\llm_local.py .\adapters\llm_local.py
Copy-Item ..\localLLM_apiSTT_TTS\static\index.html .\static\index.html
Copy-Item ..\localLLM_apiSTT_TTS\samples\* .\samples\

python -m venv .venv
.\.venv\Scripts\Activate.ps1

# ---
pip install -r requirements.txt

Invoke-WebRequest -Uri "https://huggingface.co/rhasspy/piper-voices/resolve/main/vi/vi_VN/vais1000/medium/vi_VN-vais1000-medium.onnx" -OutFile "models\piper\vi_VN-vais1000-medium.onnx"
Invoke-WebRequest -Uri "https://huggingface.co/rhasspy/piper-voices/resolve/main/vi/vi_VN/vais1000/medium/vi_VN-vais1000-medium.onnx.json" -OutFile "models\piper\vi_VN-vais1000-medium.onnx.json"

# ---
python web_app.py
