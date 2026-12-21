import asyncio
import json
import os
import re
import time
from contextlib import asynccontextmanager
from pathlib import Path

import numpy as np
from dotenv import load_dotenv
from fastapi import FastAPI, WebSocket, WebSocketDisconnect
from fastapi.responses import FileResponse
from google import genai

from adapters.llm_gemini import GeminiLLMAdapter
from adapters.llm_local import LocalLLMAdapter
from adapters.stt_gemini import GeminiSTTAdapter
from adapters.tts_gemini import GeminiTTSAdapter
from metrics import TurnMetrics

BASE_DIR = Path(__file__).resolve().parent
load_dotenv(BASE_DIR / ".env")

API_KEY = os.environ.get("GEMINI_API_KEY", "").strip()
if not API_KEY or API_KEY == "your_gemini_api_key":
    raise RuntimeError(
        "Chua cau hinh GEMINI_API_KEY hop le trong file .env "
        "(can dung cho STT va TTS API)."
    )

DEFAULT_SPLIT_COMMAS = os.environ.get("TTS_SPLIT_COMMAS", "0") == "1"
APP_PORT = int(os.environ.get("APP_PORT", "8001"))

client = genai.Client(api_key=API_KEY)
stt_adapter = GeminiSTTAdapter(client)
tts_adapter = GeminiTTSAdapter(client)
local_llm_adapter = LocalLLMAdapter()
gemini_llm_adapter = GeminiLLMAdapter(client)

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


def _diff_ms(start_ts: float, end_ts: float) -> int | None:
    if not start_ts or not end_ts or end_ts < start_ts:
        return None
    return round((end_ts - start_ts) * 1000)


@asynccontextmanager
async def lifespan(_app: FastAPI):
    yield
    await local_llm_adapter.close()


app = FastAPI(title="Voice Edge Lab - Local LLM + Gemini STT/TTS", lifespan=lifespan)


@app.get("/")
async def index() -> FileResponse:
    return FileResponse(BASE_DIR / "static" / "index.html")


@app.get("/api/config")
async def get_config() -> dict:
    return {
        "stt_model": stt_adapter.model,
        "tts_model": tts_adapter.model,
        "tts_voice": tts_adapter.voice,
        "local_llm_url": local_llm_adapter.chat_url,
        "local_llm_model": local_llm_adapter.model,
        "gemini_llm_model": gemini_llm_adapter.model,
        "default_llm_provider": "local",
        "default_split_commas": DEFAULT_SPLIT_COMMAS,
    }


@app.get("/api/llm_ping")
async def llm_ping() -> dict:
    return await local_llm_adapter.ping()


@app.websocket("/ws")
async def websocket_endpoint(ws: WebSocket) -> None:
    await ws.accept()
    send_lock = asyncio.Lock()
    active_task: asyncio.Task | None = None
    active_cancel: asyncio.Event | None = None
    turn_counter = 0
    pending_config = {"llm_provider": "local", "split_commas": DEFAULT_SPLIT_COMMAS}

    async def safe_send_json(payload: dict) -> bool:
        try:
            async with send_lock:
                await ws.send_json(payload)
            return True
        except Exception:
            return False

    async def safe_send_bytes(data: bytes) -> bool:
        try:
            async with send_lock:
                await ws.send_bytes(data)
            return True
        except Exception:
            return False

    async def cancel_active_turn() -> None:
        nonlocal active_task, active_cancel
        if active_cancel is not None:
            active_cancel.set()
        if active_task is not None and not active_task.done():
            active_task.cancel()
            try:
                await active_task
            except (asyncio.CancelledError, Exception):
                pass
        active_task = None
        active_cancel = None

    async def handle_turn(
        turn_id: int,
        wav_bytes: bytes,
        llm_provider: str,
        split_commas: bool,
        cancel_event: asyncio.Event,
    ) -> None:
        metrics = TurnMetrics(record_stop_ts=time.perf_counter())
        tts_text_q: asyncio.Queue[str | None] = asyncio.Queue()
        full_reply = ""
        llm_end_ts = 0.0
        current_sr: int | None = None

        active_llm = local_llm_adapter if llm_provider == "local" else gemini_llm_adapter
        llm_label = active_llm.model

        await safe_send_json({
            "type": "turn_started",
            "turn_id": turn_id,
            "llm_provider": llm_provider,
            "llm_model": llm_label,
            "split_commas": split_commas,
        })

        try:
            await safe_send_json({"type": "status", "turn_id": turn_id, "stage": "stt"})
            user_text = await stt_adapter.transcribe_wav_bytes(wav_bytes)
            if cancel_event.is_set():
                return
            metrics.stt_done_ts = time.perf_counter()
            await safe_send_json({
                "type": "user_transcript",
                "turn_id": turn_id,
                "text": user_text,
            })
            if not user_text:
                await safe_send_json({
                    "type": "turn_done",
                    "turn_id": turn_id,
                    "empty": True,
                })
                return

            await safe_send_json({"type": "status", "turn_id": turn_id, "stage": "llm"})

            async def llm_producer() -> None:
                nonlocal full_reply, llm_end_ts
                buffer = ""
                metrics.llm_start_ts = time.perf_counter()
                try:
                    async for token in active_llm.stream_reply(
                        user_text, cancel_event=cancel_event
                    ):
                        if cancel_event.is_set():
                            break
                        if not metrics.llm_first_token_ts:
                            metrics.llm_first_token_ts = time.perf_counter()
                        full_reply += token
                        buffer += token
                        await safe_send_json({
                            "type": "llm_delta",
                            "turn_id": turn_id,
                            "text": token,
                        })
                        while True:
                            chunk, buffer = pop_ready_chunk(
                                buffer, split_commas=split_commas
                            )
                            if not chunk:
                                break
                            if not metrics.first_chunk_sent_ts:
                                metrics.first_chunk_sent_ts = time.perf_counter()
                            metrics.chunks.append(chunk)
                            await tts_text_q.put(chunk)
                    if buffer.strip() and not cancel_event.is_set():
                        if not metrics.first_chunk_sent_ts:
                            metrics.first_chunk_sent_ts = time.perf_counter()
                        metrics.chunks.append(buffer.strip())
                        await tts_text_q.put(buffer.strip())
                    llm_end_ts = time.perf_counter()
                except Exception:
                    cancel_event.set()
                    raise
                finally:
                    await tts_text_q.put(None)

            async def tts_worker() -> None:
                nonlocal current_sr
                try:
                    while True:
                        chunk = await tts_text_q.get()
                        if chunk is None or cancel_event.is_set():
                            break
                        metrics.tts_calls += 1
                        await safe_send_json({
                            "type": "status",
                            "turn_id": turn_id,
                            "stage": "tts",
                            "chunk_index": metrics.tts_calls,
                        })
                        async for pcm, sr in tts_adapter.stream_pcm(chunk):
                            if cancel_event.is_set():
                                return
                            if pcm.size == 0:
                                continue
                            if not metrics.tts_first_audio_ts:
                                metrics.tts_first_audio_ts = time.perf_counter()
                            if sr != current_sr:
                                current_sr = sr
                                await safe_send_json({
                                    "type": "audio_format",
                                    "turn_id": turn_id,
                                    "sample_rate": sr,
                                })
                            pcm_i16 = (
                                np.clip(pcm * 32767.0, -32768, 32767)
                                .astype("<i2")
                                .tobytes()
                            )
                            ok = await safe_send_bytes(pcm_i16)
                            if not ok:
                                cancel_event.set()
                                return
                except Exception:
                    cancel_event.set()
                    raise

            await asyncio.gather(llm_producer(), tts_worker())

            if cancel_event.is_set():
                return

            gen_s = (
                (llm_end_ts - metrics.llm_first_token_ts)
                if (llm_end_ts and metrics.llm_first_token_ts)
                else 0.0
            )
            llm_cps = round(len(full_reply) / gen_s, 1) if gen_s > 0.05 else None

            payload_metrics = {
                "type": "metrics",
                "turn_id": turn_id,
                "llm_provider": llm_provider,
                "llm_model": llm_label,
                "split_commas": split_commas,
                "stt_ms": _diff_ms(metrics.record_stop_ts, metrics.stt_done_ts),
                "llm_ttft_ms": _diff_ms(metrics.llm_start_ts, metrics.llm_first_token_ts),
                "llm_cps": llm_cps,
                "chunk1_buf_ms": _diff_ms(
                    metrics.llm_first_token_ts, metrics.first_chunk_sent_ts
                ),
                "tts_ttfb_ms": _diff_ms(
                    metrics.first_chunk_sent_ts, metrics.tts_first_audio_ts
                ),
                "total_e2e_ms": _diff_ms(metrics.record_stop_ts, metrics.tts_first_audio_ts),
                "tts_calls": metrics.tts_calls,
            }
            metrics.report()
            await safe_send_json(payload_metrics)
            await safe_send_json({"type": "turn_done", "turn_id": turn_id})

        except asyncio.CancelledError:
            return
        except Exception as exc:
            await safe_send_json({
                "type": "error",
                "turn_id": turn_id,
                "message": f"{type(exc).__name__}: {exc}",
            })
            await safe_send_json({"type": "turn_done", "turn_id": turn_id, "error": True})

    try:
        while True:
            msg = await ws.receive()
            if msg["type"] == "websocket.disconnect":
                break

            if msg.get("text"):
                data = json.loads(msg["text"])
                mtype = data.get("type")
                if mtype == "start_turn":
                    provider = data.get("llm_provider", "local")
                    if provider not in ("local", "gemini"):
                        provider = "local"
                    pending_config = {
                        "llm_provider": provider,
                        "split_commas": bool(
                            data.get("split_commas", DEFAULT_SPLIT_COMMAS)
                        ),
                    }
                elif mtype == "cancel":
                    await cancel_active_turn()
                    await safe_send_json({"type": "status", "stage": "idle"})

            elif msg.get("bytes"):
                wav_bytes = msg["bytes"]
                await cancel_active_turn()
                turn_counter += 1
                active_cancel = asyncio.Event()
                active_task = asyncio.create_task(
                    handle_turn(
                        turn_id=turn_counter,
                        wav_bytes=wav_bytes,
                        llm_provider=pending_config["llm_provider"],
                        split_commas=pending_config["split_commas"],
                        cancel_event=active_cancel,
                    )
                )
    except WebSocketDisconnect:
        pass
    finally:
        await cancel_active_turn()


if __name__ == "__main__":
    import uvicorn

    uvicorn.run("web_app:app", host="127.0.0.1", port=APP_PORT, reload=False)