import asyncio
import os
from pathlib import Path
from typing import AsyncIterator

import numpy as np
from piper.voice import PiperVoice


class PiperTTSAdapter:
    def __init__(
        self,
        model_path: str | None = None,
        config_path: str | None = None,
    ) -> None:
        base_dir = Path(__file__).resolve().parent.parent
        raw_model = model_path or os.environ.get(
            "PIPER_MODEL_PATH", "models/piper/vi_VN-vais1000-medium.onnx"
        )
        raw_cfg = config_path or os.environ.get(
            "PIPER_CONFIG_PATH", f"{raw_model}.json"
        )
        m_path = Path(raw_model)
        c_path = Path(raw_cfg)
        if not m_path.is_absolute():
            m_path = base_dir / m_path
        if not c_path.is_absolute():
            c_path = base_dir / c_path

        if not m_path.exists():
            raise FileNotFoundError(f"Khong tim thay model Piper: {m_path}")

        self.model = "piper-onnx"
        self.voice = m_path.stem
        print(f"[TTS] Dang nap Piper ({self.voice})...")
        self._piper = PiperVoice.load(str(m_path), config_path=str(c_path))
        self.sample_rate = int(self._piper.config.sample_rate)
        print(f"[TTS] Da nap xong (SR={self.sample_rate}Hz).")

    async def stream_pcm(self, text: str) -> AsyncIterator[tuple[np.ndarray, int]]:
        loop = asyncio.get_running_loop()
        q: asyncio.Queue[tuple[np.ndarray, int] | None] = asyncio.Queue()

        def _producer() -> None:
            try:
                if hasattr(self._piper, "synthesize_stream_raw"):
                    for raw_bytes in self._piper.synthesize_stream_raw(text):
                        if not raw_bytes:
                            continue
                        pcm = (
                            np.frombuffer(raw_bytes, dtype="<i2").astype(np.float32)
                            / 32768.0
                        )
                        loop.call_soon_threadsafe(q.put_nowait, (pcm, self.sample_rate))
                else:
                    for chunk in self._piper.synthesize(text):
                        if hasattr(chunk, "audio_float_array"):
                            pcm = np.asarray(chunk.audio_float_array, dtype=np.float32)
                        else:
                            pcm = (
                                np.frombuffer(chunk.audio_int16_bytes, dtype="<i2").astype(
                                    np.float32
                                )
                                / 32768.0
                            )
                        sr = int(getattr(chunk, "sample_rate", self.sample_rate))
                        if pcm.size:
                            loop.call_soon_threadsafe(q.put_nowait, (pcm, sr))
            finally:
                loop.call_soon_threadsafe(q.put_nowait, None)

        task = asyncio.create_task(asyncio.to_thread(_producer))
        while True:
            item = await q.get()
            if item is None:
                break
            yield item
        await task