import asyncio
import io
import os
from typing import AsyncIterator
import numpy as np
import soundfile as sf
from google import genai
from google.genai import types

SYSTEM_PROMPT = (
    "Bạn là trợ lý giọng nói tiếng Việt. Trả lời ngắn gọn 1 đến 3 câu văn nói tự nhiên. "
    "Không dùng markdown, dấu sao, danh sách gạch đầu dòng hay emoji."
)


class GeminiLLMAdapter:
    def __init__(self, client: genai.Client, model: str | None = None):
        self.client = client
        self.model = model or os.environ.get("GEMINI_LLM_MODEL", "gemini-3.5-flash-lite")

    async def _stream_contents(
        self,
        contents,
        cancel_event: asyncio.Event | None = None,
    ) -> AsyncIterator[str]:
        loop = asyncio.get_running_loop()
        q: asyncio.Queue[str | None] = asyncio.Queue()

        def _producer() -> None:
            try:
                stream = self.client.models.generate_content_stream(
                    model=self.model,
                    contents=contents,
                    config=types.GenerateContentConfig(
                        system_instruction=SYSTEM_PROMPT,
                        temperature=0.6,
                        max_output_tokens=200,
                    ),
                )
                for chunk in stream:
                    if cancel_event is not None and cancel_event.is_set():
                        break
                    text = getattr(chunk, "text", None)
                    if text:
                        loop.call_soon_threadsafe(q.put_nowait, text)
            finally:
                loop.call_soon_threadsafe(q.put_nowait, None)

        task = asyncio.create_task(asyncio.to_thread(_producer))
        try:
            while True:
                token = await q.get()
                if token is None:
                    break
                if cancel_event is not None and cancel_event.is_set():
                    break
                yield token
        finally:
            await task

    async def stream_reply(
        self,
        user_text: str,
        cancel_event: asyncio.Event | None = None,
    ) -> AsyncIterator[str]:
        async for token in self._stream_contents(user_text, cancel_event=cancel_event):
            yield token

    async def stream_reply_from_wav_bytes(
        self,
        wav_bytes: bytes,
        cancel_event: asyncio.Event | None = None,
    ) -> AsyncIterator[str]:
        contents = [
            types.Part.from_bytes(data=wav_bytes, mime_type="audio/wav"),
            "Hãy nghe kỹ lời nói trong đoạn âm thanh và trả lời trực tiếp người nói.",
        ]
        async for token in self._stream_contents(contents, cancel_event=cancel_event):
            yield token

    async def stream_reply_from_audio(
        self,
        pcm_f32: np.ndarray,
        sample_rate: int = 16000,
        cancel_event: asyncio.Event | None = None,
    ) -> AsyncIterator[str]:
        buf = io.BytesIO()
        sf.write(buf, pcm_f32, sample_rate, format="WAV", subtype="PCM_16")
        async for token in self.stream_reply_from_wav_bytes(
            buf.getvalue(), cancel_event=cancel_event
        ):
            yield token