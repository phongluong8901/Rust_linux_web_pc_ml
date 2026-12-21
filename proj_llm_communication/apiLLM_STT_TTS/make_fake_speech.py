import argparse
import asyncio
import os
from pathlib import Path

import numpy as np
import soundfile as sf
from dotenv import load_dotenv
from google import genai

from adapters.tts_gemini import GeminiTTSAdapter

BASE_DIR = Path(__file__).resolve().parent
load_dotenv(BASE_DIR / ".env")

DEFAULT_TEXT = (
    "Chào bạn, giải thích ngắn gọn giúp mình VAD và endpointing "
    "trong Edge AI voice pipeline khác nhau chỗ nào?"
)
TARGET_SR = 16000


def resample_linear(pcm: np.ndarray, src_sr: int, dst_sr: int) -> np.ndarray:
    if src_sr == dst_sr or pcm.size == 0:
        return pcm.astype(np.float32)
    dst_len = max(1, int(round(pcm.size * dst_sr / src_sr)))
    src_idx = np.linspace(0.0, pcm.size - 1, num=pcm.size, dtype=np.float64)
    dst_idx = np.linspace(0.0, pcm.size - 1, num=dst_len, dtype=np.float64)
    return np.interp(dst_idx, src_idx, pcm.astype(np.float64)).astype(np.float32)


async def synthesize_to_wav(text: str, voice: str, out_path: Path) -> None:
    api_key = os.environ.get("GEMINI_API_KEY", "").strip()
    if not api_key or api_key == "your_gemini_api_key":
        raise RuntimeError("Chua cau hinh GEMINI_API_KEY hop le trong file .env.")

    client = genai.Client(api_key=api_key)
    tts = GeminiTTSAdapter(client, voice=voice)

    chunks: list[np.ndarray] = []
    src_sr = 24000
    async for pcm, sr in tts.stream_pcm(text):
        if pcm.size == 0:
            continue
        if not chunks:
            src_sr = sr
        elif sr != src_sr:
            pcm = resample_linear(pcm, sr, src_sr)
        chunks.append(pcm)

    if not chunks:
        raise RuntimeError(
            "Gemini TTS khong tra ve am thanh. "
            "Kiem tra lai GEMINI_TTS_MODEL, GEMINI_TTS_VOICE hoac quota trong Google AI Studio."
        )

    merged = np.concatenate(chunks)
    pcm_16k = np.clip(resample_linear(merged, src_sr, TARGET_SR), -1.0, 1.0)

    out_path.parent.mkdir(parents=True, exist_ok=True)
    sf.write(out_path, pcm_16k, TARGET_SR, format="WAV", subtype="PCM_16")

    duration_s = pcm_16k.size / TARGET_SR
    rms = float(np.sqrt(np.mean(pcm_16k ** 2)))
    peak = float(np.max(np.abs(pcm_16k)))
    print(f"[OK] Da tao: {out_path}")
    print(f"     Voice={voice} | Model={tts.model} | SR={TARGET_SR}Hz | Mono PCM_16")
    print(f"     Duration={duration_s:.2f}s | Peak={peak:.3f} | RMS={rms:.4f}")
    if rms < 0.005:
        print("[CANH BAO] Am luong rat nho hoac gan nhu im lang.")


def main() -> None:
    parser = argparse.ArgumentParser(description="Tao file WAV 16kHz gia lap giong nguoi noi.")
    parser.add_argument("--text", type=str, default=DEFAULT_TEXT, help="Noi dung can doc.")
    parser.add_argument("--voice", type=str, default="Puck", help="Ten giong Gemini TTS (vd: Puck, Aoede, Kore).")
    parser.add_argument("--out", type=str, default="samples/user_q1.wav", help="Duong dan file WAV dau ra.")
    args = parser.parse_args()

    out_path = Path(args.out)
    if not out_path.is_absolute():
        out_path = BASE_DIR / out_path

    asyncio.run(synthesize_to_wav(args.text, args.voice, out_path))


if __name__ == "__main__":
    main()