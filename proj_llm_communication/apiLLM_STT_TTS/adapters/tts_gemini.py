import asyncio
import base64
import io
import os
import re
from typing import AsyncIterator

import numpy as np
import soundfile as sf
from google import genai
from google.genai import types

RATE_RE = re.compile(r"rate=(\d+)", re.IGNORECASE)


def _extract_sample_rate(mime_type: str | None, default_sr: int = 24000) -> int:
    if not mime_type:
        return default_sr
    m = RATE_RE.search(mime_type)
    return int(m.group(1)) if m else default_sr


class GeminiTTSAdapter:
    def __init__(
        self,
        client: genai.Client,
        model: str | None = None,
        voice: str | None = None,
        default_sample_rate: int = 24000,
        api_version: str | None = None,
    ):
        self.model = model or os.environ.get("GEMINI_TTS_MODEL", "gemini-3.1-flash-tts-preview")
        self.voice = voice or os.environ.get("GEMINI_TTS_VOICE", "Kore")
        self.default_sample_rate = default_sample_rate
        self.api_version = (
            api_version
            if api_version is not None
            else os.environ.get("GEMINI_TTS_API_VERSION", "v1beta").strip()
        )
        self.use_speech_config = os.environ.get("GEMINI_TTS_USE_SPEECH_CONFIG", "1") == "1"

        api_key = os.environ.get("GEMINI_API_KEY", "").strip()
        if self.api_version and api_key:
            self.client = genai.Client(
                api_key=api_key,
                http_options=types.HttpOptions(api_version=self.api_version),
            )
        else:
            self.client = client

    def _build_config(self, with_speech_config: bool) -> types.GenerateContentConfig:
        kwargs: dict = {"response_modalities": ["AUDIO"]}
        if with_speech_config and self.voice:
            kwargs["speech_config"] = types.SpeechConfig(
                voice_config=types.VoiceConfig(
                    prebuilt_voice_config=types.PrebuiltVoiceConfig(
                        voice_name=self.voice
                    )
                )
            )
        return types.GenerateContentConfig(**kwargs)

    def _iter_audio_parts(self, text: str):
        attempts = [True, False] if (self.use_speech_config and self.voice) else [False]
        last_exc = None
        for with_sc in attempts:
            config = self._build_config(with_speech_config=with_sc)
            yielded = False
            try:
                for chunk in self.client.models.generate_content_stream(
                    model=self.model,
                    contents=text,
                    config=config,
                ):
                    yielded = True
                    yield chunk
                return
            except Exception as exc:
                last_exc = exc
                msg = str(exc).lower()
                if not yielded and with_sc and "speechconfig" in msg:
                    print("[TTS] Server khong nhan speechConfig -> thu lai voi giong mac dinh...")
                    continue
                if not yielded and "stream" in msg and ("not supported" in msg or "invalid" in msg):
                    yield self.client.models.generate_content(
                        model=self.model,
                        contents=text,
                        config=config,
                    )
                    return
                raise
        if last_exc:
            raise last_exc

    async def stream_pcm(self, text: str) -> AsyncIterator[tuple[np.ndarray, int]]:
        loop = asyncio.get_running_loop()
        q: asyncio.Queue[tuple[np.ndarray, int] | None] = asyncio.Queue()

        def _producer() -> None:
            carry = b""
            current_sr = self.default_sample_rate
            checked_header = False
            try:
                for chunk in self._iter_audio_parts(text):
                    candidates = getattr(chunk, "candidates", None) or []
                    for cand in candidates:
                        content = getattr(cand, "content", None)
                        parts = getattr(content, "parts", None) or []
                        for part in parts:
                            inline = getattr(part, "inline_data", None)
                            if not inline or not inline.data:
                                continue
                            raw = inline.data
                            if isinstance(raw, str):
                                raw = base64.b64decode(raw)

                            if not checked_header and raw.startswith(b"RIFF"):
                                pcm, sr = sf.read(io.BytesIO(raw), dtype="float32")
                                if pcm.ndim > 1:
                                    pcm = pcm[:, 0]
                                loop.call_soon_threadsafe(q.put_nowait, (pcm.copy(), int(sr)))
                                continue

                            checked_header = True
                            current_sr = _extract_sample_rate(inline.mime_type, current_sr)

                            merged = carry + raw
                            even_len = (len(merged) // 2) * 2
                            carry = merged[even_len:]
                            if even_len == 0:
                                continue

                            pcm = (
                                np.frombuffer(merged[:even_len], dtype="<i2")
                                .astype(np.float32)
                                / 32768.0
                            )
                            loop.call_soon_threadsafe(q.put_nowait, (pcm, current_sr))
            finally:
                loop.call_soon_threadsafe(q.put_nowait, None)

        task = asyncio.create_task(asyncio.to_thread(_producer))
        while True:
            item = await q.get()
            if item is None:
                break
            yield item
        await task