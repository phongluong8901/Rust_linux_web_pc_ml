proj_llm_communication/
  apiLLM_STT_TTS/                 # Project 1 (giu nguyen lam moc)
  localLLM_apiSTT_TTS/            # Project 2 (tao moi sach se)
    .venv/
    .env                          # Cau hinh Gemini key + URL Local LLM + port 8001
    requirements.txt              # Co them httpx
    metrics.py                    # Do latency tung chang (STT, LLM TTFT, TTS TTFB, E2E)
    adapters/
      __init__.py                 # File rong
      stt_gemini.py               # Goi Gemini STT (Audio WAV -> Text)
      llm_local.py                # Goi Local LLM (Text -> SSE Stream token)
      tts_gemini.py               # Goi Gemini TTS (Cau text -> PCM 24kHz stream)
    static/
      index.html                  # Giao dien Web (nut ping Local LLM, upload WAV/MP3, bang đo)
    samples/
      user_q1.mp3                 # File am thanh mau (copy tu Proj 1 sang)
    web_app.py                    # FastAPI + WebSocket orchestrator (port 8001)

# ---
cd D:\A_Self_Proj\learn_os\proj_llm_communication
mkdir localLLM_apiSTT_TTS\adapters, localLLM_apiSTT_TTS\static, localLLM_apiSTT_TTS\samples
cd localLLM_apiSTT_TTS
New-Item adapters\__init__.py -ItemType File | Out-Null

# ---

python -m venv .venv
.\.venv\Scripts\Activate.ps1

pip install -r requirements.txt

# ---
Copy-Item ..\apiLLM_STT_TTS\metrics.py .\metrics.py
Copy-Item ..\apiLLM_STT_TTS\adapters\stt_gemini.py .\adapters\stt_gemini.py
Copy-Item ..\apiLLM_STT_TTS\adapters\tts_gemini.py .\adapters\tts_gemini.py
Copy-Item ..\apiLLM_STT_TTS\adapters\llm_gemini.py .\adapters\llm_gemini.py
Copy-Item ..\apiLLM_STT_TTS\samples\* .\samples\

# ---
python web_app.py