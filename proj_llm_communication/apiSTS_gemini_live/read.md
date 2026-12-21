# ---
mkdir apiSTS_gemini_live\adapters, apiSTS_gemini_live\static, apiSTS_gemini_live\samples
cd apiSTS_gemini_live
New-Item adapters\__init__.py -ItemType File | Out-Null

# Copy file am thanh mau tu Project 1 (hoac Project 3)
Copy-Item ..\apiLLM_STT_TTS\samples\* .\samples\

python -m venv .venv
.\.venv\Scripts\Activate.ps1

# ---
pip install -r requirements.txt

# ---
python web_app.py