import asyncio
import io
import os
import numpy as np
import soundfile as sf
from faster_whisper import WhisperModel


class WhisperSTTAdapter:
    def __init__(
        self,
        model_size: str | None = None,
        language: str | None = None,
        compute_type: str | None = None,
    ) -> None:
        self.model = (model_size or os.environ.get("WHISPER_MODEL", "small")).strip()
        self.language = (language or os.environ.get("WHISPER_LANGUAGE", "vi")).strip()
        self.compute_type = (
            compute_type or os.environ.get("WHISPER_COMPUTE_TYPE", "int8")
        ).strip()
        print(f"[STT] Dang nap faster-whisper ({self.model}, {self.compute_type})...")
        self._whisper = WhisperModel(
            self.model,
            device="cpu",
            compute_type=self.compute_type,
        )
        print("[STT] Da nap xong.")

    def _transcribe_wav_sync(self, wav_bytes: bytes) -> str:
        pcm, _sr = sf.read(io.BytesIO(wav_bytes), dtype="float32")
        if pcm.ndim > 1:
            pcm = pcm[:, 0]
        segments, _info = self._whisper.transcribe(
            pcm,
            language=self.language or None,
            beam_size=1,
            vad_filter=True,
        )
        text = " ".join(seg.text.strip() for seg in segments if seg.text.strip())
        return text.strip()

    async def transcribe_wav_bytes(self, wav_bytes: bytes) -> str:
        return await asyncio.to_thread(self._transcribe_wav_sync, wav_bytes)