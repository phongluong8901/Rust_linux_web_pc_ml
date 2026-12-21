import asyncio
import os
import queue
import re
import time
import numpy as np
import sounddevice as sd
from dotenv import load_dotenv
from google import genai

from adapters.llm_gemini import GeminiLLMAdapter
from adapters.stt_gemini import GeminiSTTAdapter
from adapters.tts_gemini import GeminiTTSAdapter
from metrics import TurnMetrics

SAMPLE_RATE_IN = 16000
SENTENCE_END = re.compile(r"([.?!;\n])")
SOFT_BREAK = re.compile(r"([,:])")


def pop_ready_chunk(
    buffer: str,
    split_commas: bool = False,
    min_soft_len: int = 28,
) -> tuple[str | None, str]:
    m = SENTENCE_END.search(buffer)
    if m:
        idx = m.end()
        return buffer[:idx].strip(), buffer[idx:].lstrip()
    if split_commas and len(buffer) >= min_soft_len:
        m2 = SOFT_BREAK.search(buffer)
        if m2 and m2.end() >= 12:
            idx = m2.end()
            return buffer[:idx].strip(), buffer[idx:].lstrip()
    return None, buffer


def record_until_enter() -> np.ndarray:
    frames: list[np.ndarray] = []

    def callback(indata, frame_count, time_info, status):
        frames.append(indata[:, 0].copy())

    input("Nhấn Enter để BẮT ĐẦU nói... ")
    with sd.InputStream(
        samplerate=SAMPLE_RATE_IN,
        channels=1,
        dtype="float32",
        blocksize=512,
        callback=callback,
    ):
        input("Đang thu... Nhấn Enter để DỪNG nói: ")

    if not frames:
        return np.zeros(0, dtype=np.float32)
    return np.concatenate(frames)


def player_worker_sync(audio_q: "queue.Queue[tuple[np.ndarray, int] | None]") -> None:
    stream = None
    current_sr = None
    try:
        while True:
            item = audio_q.get()
            if item is None:
                break
            pcm, sr = item
            if pcm.size == 0:
                continue
            if stream is None or sr != current_sr:
                if stream is not None:
                    stream.stop()
                    stream.close()
                stream = sd.OutputStream(samplerate=sr, channels=1, dtype="float32")
                stream.start()
                current_sr = sr
            stream.write(pcm.reshape(-1, 1))
    finally:
        if stream is not None:
            stream.stop()
            stream.close()


async def run_turn(
    stt: GeminiSTTAdapter,
    llm: GeminiLLMAdapter,
    tts: GeminiTTSAdapter,
    split_commas: bool,
) -> None:
    audio = await asyncio.to_thread(record_until_enter)
    if audio.size < SAMPLE_RATE_IN // 4:
        print("Âm thanh quá ngắn, thử lại.")
        return

    metrics = TurnMetrics(record_stop_ts=time.perf_counter())
    user_text = await stt.transcribe(audio, SAMPLE_RATE_IN)
    metrics.stt_done_ts = time.perf_counter()
    print(f"[USER] {user_text}")
    if not user_text:
        return

    tts_text_q: asyncio.Queue[str | None] = asyncio.Queue()
    audio_q: "queue.Queue[tuple[np.ndarray, int] | None]" = queue.Queue()

    async def llm_producer() -> str:
        buffer = ""
        full_reply = ""
        metrics.llm_start_ts = time.perf_counter()
        try:
            async for token in llm.stream_reply(user_text):
                if not metrics.llm_first_token_ts:
                    metrics.llm_first_token_ts = time.perf_counter()
                full_reply += token
                buffer += token
                while True:
                    chunk, buffer = pop_ready_chunk(buffer, split_commas=split_commas)
                    if not chunk:
                        break
                    if not metrics.first_chunk_sent_ts:
                        metrics.first_chunk_sent_ts = time.perf_counter()
                    metrics.chunks.append(chunk)
                    await tts_text_q.put(chunk)
            if buffer.strip():
                if not metrics.first_chunk_sent_ts:
                    metrics.first_chunk_sent_ts = time.perf_counter()
                metrics.chunks.append(buffer.strip())
                await tts_text_q.put(buffer.strip())
        finally:
            await tts_text_q.put(None)
        return full_reply

    async def tts_worker() -> None:
        try:
            while True:
                chunk = await tts_text_q.get()
                if chunk is None:
                    break
                metrics.tts_calls += 1
                async for pcm, sr in tts.stream_pcm(chunk):
                    if not metrics.tts_first_audio_ts:
                        metrics.tts_first_audio_ts = time.perf_counter()
                    audio_q.put((pcm, sr))
        finally:
            audio_q.put(None)

    player_task = asyncio.to_thread(player_worker_sync, audio_q)
    full_reply, _, _ = await asyncio.gather(llm_producer(), tts_worker(), player_task)
    print(f"[AI]   {full_reply}")
    metrics.report()


async def main() -> None:
    load_dotenv()
    api_key = os.environ["GEMINI_API_KEY"]
    split_commas = os.environ.get("TTS_SPLIT_COMMAS", "0") == "1"

    client = genai.Client(api_key=api_key)
    stt = GeminiSTTAdapter(client)
    llm = GeminiLLMAdapter(client)
    tts = GeminiTTSAdapter(client)

    while True:
        await run_turn(stt, llm, tts, split_commas=split_commas)
        cmd = await asyncio.to_thread(input, "\nEnter để nói tiếp, gõ 'q' để thoát: ")
        if cmd.strip().lower() == "q":
            break


if __name__ == "__main__":
    asyncio.run(main())