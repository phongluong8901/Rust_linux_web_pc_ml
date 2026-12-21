import asyncio
import io
import os
import numpy as np
import soundfile as sf
from google import genai
from google.genai import types

STT_PROMPT = (
    "Chép lại chính xác nguyên văn lời nói trong đoạn âm thanh (tiếng Việt, "
    "giữ nguyên từ tiếng Anh nếu người nói có xen lẫn). "
    "Chỉ trả về nội dung đã nghe được, không giải thích, không trả lời câu hỏi. "
    "Nếu chỉ có im lặng hoặc tiếng ồn thì trả về chuỗi rỗng."
)


class GeminiSTTAdapter:
    def __init__(self, client: genai.Client, model: str | None = None):
        self.client = client
        self.model = model or os.environ.get("GEMINI_STT_MODEL", "gemini-3.5-flash-lite")

    def _transcribe_wav_sync(self, wav_bytes: bytes) -> str:
        resp = self.client.models.generate_content(
            model=self.model,
            contents=[
                STT_PROMPT,
                types.Part.from_bytes(data=wav_bytes, mime_type="audio/wav"),
            ],
            config=types.GenerateContentConfig(
                temperature=0.0,
                max_output_tokens=200,
            ),
        )
        return (getattr(resp, "text", None) or "").strip()

    async def transcribe_wav_bytes(self, wav_bytes: bytes) -> str:
        return await asyncio.to_thread(self._transcribe_wav_sync, wav_bytes)

    async def transcribe(self, pcm_f32: np.ndarray, sample_rate: int = 16000) -> str:
        buf = io.BytesIO()
        sf.write(buf, pcm_f32, sample_rate, format="WAV", subtype="PCM_16")
        return await self.transcribe_wav_bytes(buf.getvalue())