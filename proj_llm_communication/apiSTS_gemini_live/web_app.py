import asyncio
import io
import json
import os
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any

import numpy as np
import soundfile as sf
from dotenv import load_dotenv
from fastapi import FastAPI, WebSocket, WebSocketDisconnect
from fastapi.responses import FileResponse

from adapters.sts_gemini_live import GeminiLiveSTSAdapter

BASE_DIR = Path(__file__).resolve().parent
load_dotenv(BASE_DIR / ".env")

API_KEY = os.environ.get("GEMINI_API_KEY", "").strip()
if not API_KEY or API_KEY == "dien_key_cua_ban":
    raise RuntimeError(
        "Chua cau hinh GEMINI_API_KEY hop le trong file .env truoc khi chay web_app.py."
    )

APP_PORT = int(os.environ.get("APP_PORT", "8003"))
TARGET_IN_SR = 16000
CHUNK_SAMPLES = 1600  # 100 ms o 16 kHz
CHUNK_BYTES = CHUNK_SAMPLES * 2  # PCM16 mono = 3200 bytes

adapter = GeminiLiveSTSAdapter(api_key=API_KEY)
app = FastAPI(title="Voice Edge Lab - Project 4 (Gemini Live STS)")


def _resample_linear(pcm: np.ndarray, src_sr: int, dst_sr: int) -> np.ndarray:
    if src_sr == dst_sr or pcm.size == 0:
        return pcm.astype(np.float32)
    dst_len = max(1, int(round(pcm.size * dst_sr / src_sr)))
    src_idx = np.linspace(0.0, pcm.size - 1, num=pcm.size, dtype=np.float64)
    dst_idx = np.linspace(0.0, pcm.size - 1, num=dst_len, dtype=np.float64)
    return np.interp(dst_idx, src_idx, pcm.astype(np.float64)).astype(np.float32)


def _wav_bytes_to_pcm16k(wav_bytes: bytes) -> tuple[bytes, int]:
    pcm, sr = sf.read(io.BytesIO(wav_bytes), dtype="float32")
    if pcm.ndim > 1:
        pcm = np.mean(pcm, axis=1)
    pcm_16k = _resample_linear(pcm, int(sr), TARGET_IN_SR)
    pcm_i16 = np.clip(pcm_16k * 32767.0, -32768, 32767).astype("<i2").tobytes()
    audio_dur_ms = round((pcm_16k.size / TARGET_IN_SR) * 1000)
    return pcm_i16, audio_dur_ms


def _diff_ms(start_ts: float, end_ts: float) -> int | None:
    if not start_ts or not end_ts:
        return None
    return round((end_ts - start_ts) * 1000)


@dataclass
class TurnState:
    turn_id: int
    source: str
    start_ts: float
    audio_dur_ms: int = 0
    audio_end_ts: float = 0.0
    send_ms: int | None = None
    first_audio_ts: float = 0.0
    out_bytes: int = 0
    out_sr: int = 24000
    drop_audio: bool = False
    saw_out_transcript: bool = False


@app.get("/")
async def index() -> FileResponse:
    return FileResponse(BASE_DIR / "static" / "index.html")


@app.get("/api/config")
async def get_config() -> dict:
    return {
        "model": adapter.model,
        "voice": adapter.voice,
        "api_version": adapter.api_version or "default",
        "use_speech_config": adapter.use_speech_config,
        "transcription": adapter.enable_transcription,
        "send_stream_end": adapter.send_stream_end,
    }


@app.get("/api/live_models")
async def get_live_models() -> dict:
    try:
        models = await adapter.list_live_models()
        return {
            "ok": True,
            "api_version": adapter.api_version or "default",
            "configured_model": adapter.model,
            "models": models,
        }
    except Exception as exc:
        return {
            "ok": False,
            "api_version": adapter.api_version or "default",
            "configured_model": adapter.model,
            "error": f"{type(exc).__name__}: {exc}",
        }


@app.websocket("/ws")
async def websocket_endpoint(ws: WebSocket) -> None:
    await ws.accept()
    send_lock = asyncio.Lock()

    session_ref: dict[str, Any] = {"session": None}
    session_task: asyncio.Task | None = None
    session_stop: asyncio.Event | None = None
    upload_task: asyncio.Task | None = None
    next_upload_realtime = False

    turn_counter = 0
    current_turn: TurnState | None = None
    last_sent_sr: int | None = None
    mic_bytes_sent = 0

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

    async def begin_turn(source: str, audio_dur_ms: int = 0) -> TurnState:
        nonlocal turn_counter, current_turn
        turn_counter += 1
        ts = time.perf_counter()
        t = TurnState(
            turn_id=turn_counter,
            source=source,
            start_ts=ts,
            audio_dur_ms=audio_dur_ms,
        )
        current_turn = t
        await safe_send_json({
            "type": "turn_started",
            "turn_id": t.turn_id,
            "source": source,
        })
        return t

    async def finalize_turn(interrupted: bool = False) -> None:
        nonlocal current_turn
        if current_turn is None:
            return
        t = current_turn
        end_ts = time.perf_counter()
        out_audio_ms = (
            round((t.out_bytes / (t.out_sr * 2)) * 1000) if t.out_bytes > 0 else 0
        )
        ref_end = t.audio_end_ts or t.start_ts
        ttfa_ms = _diff_ms(ref_end, t.first_audio_ts) if t.first_audio_ts else None
        total_turn_ms = _diff_ms(t.start_ts, end_ts)

        print(
            f"[LIVE #{t.turn_id} {t.source}] "
            f"in={t.audio_dur_ms}ms | send={t.send_ms}ms | "
            f"TTFA={ttfa_ms}ms | out={out_audio_ms}ms | total={total_turn_ms}ms"
            f"{' [INTERRUPTED]' if interrupted else ''}"
        )
        await safe_send_json({
            "type": "metrics",
            "turn_id": t.turn_id,
            "source": t.source,
            "audio_dur_ms": t.audio_dur_ms,
            "send_ms": t.send_ms,
            "ttfa_ms": ttfa_ms,
            "total_turn_ms": total_turn_ms,
            "out_audio_ms": out_audio_ms,
            "interrupted": interrupted,
        })
        await safe_send_json({
            "type": "turn_done",
            "turn_id": t.turn_id,
            "interrupted": interrupted,
        })
        current_turn = None

    async def _run_session(ready: asyncio.Event, stop_ev: asyncio.Event, err_box: dict):
        nonlocal last_sent_sr
        recv_task: asyncio.Task | None = None
        stop_wait_task: asyncio.Task | None = None
        try:
            async with adapter.open_session() as session:
                session_ref["session"] = session
                last_sent_sr = None
                ready.set()
                await safe_send_json({
                    "type": "session_state",
                    "connected": True,
                    "model": adapter.model,
                    "api_version": adapter.api_version or "default",
                })

                async def _receive_loop() -> None:
                    nonlocal last_sent_sr
                    async for ev in adapter.iter_events(session):
                        etype = ev["type"]

                        if etype == "interrupted":
                            if current_turn is not None:
                                await safe_send_json({
                                    "type": "interrupted",
                                    "turn_id": current_turn.turn_id,
                                })
                                await finalize_turn(interrupted=True)
                            else:
                                await safe_send_json({"type": "interrupted"})
                            continue

                        if etype == "input_transcript":
                            t = current_turn or await begin_turn("mic")
                            await safe_send_json({
                                "type": "input_transcript",
                                "turn_id": t.turn_id,
                                "text": ev["text"],
                            })
                            continue

                        if etype == "output_transcript":
                            t = current_turn or await begin_turn("mic")
                            t.saw_out_transcript = True
                            await safe_send_json({
                                "type": "output_transcript",
                                "turn_id": t.turn_id,
                                "text": ev["text"],
                            })
                            continue

                        if etype == "output_text":
                            t = current_turn or await begin_turn("mic")
                            if not t.saw_out_transcript:
                                await safe_send_json({
                                    "type": "output_transcript",
                                    "turn_id": t.turn_id,
                                    "text": ev["text"],
                                })
                            continue

                        if etype == "audio":
                            t = current_turn or await begin_turn("mic")
                            if t.drop_audio:
                                continue
                            sr = ev["sample_rate"]
                            pcm_bytes = ev["pcm_bytes"]
                            if not t.first_audio_ts:
                                t.first_audio_ts = time.perf_counter()
                                await safe_send_json({
                                    "type": "status",
                                    "stage": "playing",
                                    "turn_id": t.turn_id,
                                })
                            t.out_sr = sr
                            t.out_bytes += len(pcm_bytes)
                            if sr != last_sent_sr:
                                last_sent_sr = sr
                                await safe_send_json({
                                    "type": "audio_format",
                                    "sample_rate": sr,
                                })
                            ok = await safe_send_bytes(pcm_bytes)
                            if not ok:
                                stop_ev.set()
                                return
                            continue

                        if etype == "turn_complete":
                            if current_turn is not None:
                                await finalize_turn(interrupted=False)
                            await safe_send_json({"type": "status", "stage": "listening"})

                recv_task = asyncio.create_task(_receive_loop())
                stop_wait_task = asyncio.create_task(stop_ev.wait())
                done, pending = await asyncio.wait(
                    {recv_task, stop_wait_task},
                    return_when=asyncio.FIRST_COMPLETED,
                )
                for p in pending:
                    p.cancel()
                    try:
                        await p
                    except (asyncio.CancelledError, Exception):
                        pass
                if recv_task in done and not recv_task.cancelled():
                    exc = recv_task.exception()
                    if exc is not None:
                        raise exc

        except asyncio.CancelledError:
            pass
        except Exception as exc:
            err_box["error"] = f"{type(exc).__name__}: {exc}"
            if not ready.is_set():
                ready.set()
            await safe_send_json({
                "type": "error",
                "message": f"Loi phien Gemini Live: {err_box['error']}",
            })
        finally:
            session_ref["session"] = None
            await safe_send_json({
                "type": "session_state",
                "connected": False,
                "model": adapter.model,
                "api_version": adapter.api_version or "default",
            })

    async def stop_session() -> None:
        nonlocal session_task, session_stop, upload_task, current_turn
        if upload_task is not None and not upload_task.done():
            upload_task.cancel()
            try:
                await upload_task
            except (asyncio.CancelledError, Exception):
                pass
        upload_task = None

        if session_stop is not None:
            session_stop.set()
        if session_task is not None and not session_task.done():
            try:
                await asyncio.wait_for(session_task, timeout=3.0)
            except asyncio.TimeoutError:
                session_task.cancel()
                try:
                    await session_task
                except (asyncio.CancelledError, Exception):
                    pass
        session_task = None
        session_stop = None
        session_ref["session"] = None
        current_turn = None

    async def ensure_session() -> Any | None:
        nonlocal session_task, session_stop
        if session_ref["session"] is not None:
            return session_ref["session"]
        await stop_session()
        ready = asyncio.Event()
        stop_ev = asyncio.Event()
        err_box: dict[str, str] = {}
        session_stop = stop_ev
        session_task = asyncio.create_task(_run_session(ready, stop_ev, err_box))
        try:
            await asyncio.wait_for(ready.wait(), timeout=15.0)
        except asyncio.TimeoutError:
            await stop_session()
            await safe_send_json({
                "type": "error",
                "message": "Het thoi gian cho ket noi Gemini Live (15s).",
            })
            return None
        if err_box.get("error"):
            return None
        return session_ref["session"]

    async def stream_wav_to_session(wav_bytes: bytes, realtime_pace: bool) -> None:
        session = await ensure_session()
        if session is None:
            return
        try:
            pcm_i16, audio_dur_ms = await asyncio.to_thread(
                _wav_bytes_to_pcm16k, wav_bytes
            )
        except Exception as exc:
            await safe_send_json({
                "type": "error",
                "message": f"Khong giai ma duoc file am thanh: {exc}",
            })
            return

        if len(pcm_i16) < 8000:
            await safe_send_json({
                "type": "error",
                "message": "File am thanh qua ngan (duoi 0.25 giay).",
            })
            return

        t = await begin_turn("file", audio_dur_ms=audio_dur_ms)
        await safe_send_json({
            "type": "status",
            "stage": "streaming_in",
            "turn_id": t.turn_id,
        })

        sleep_s = 0.1 if realtime_pace else 0.015
        send_start = time.perf_counter()
        try:
            for i in range(0, len(pcm_i16), CHUNK_BYTES):
                chunk = pcm_i16[i : i + CHUNK_BYTES]
                await adapter.send_pcm_chunk(session, chunk, TARGET_IN_SR)
                await asyncio.sleep(sleep_s)

            t.audio_end_ts = time.perf_counter()
            t.send_ms = round((t.audio_end_ts - send_start) * 1000)

            # Gui them 700ms im lang + audio_stream_end de server VAD chot luot noi on dinh
            silence_chunk = b"\x00" * CHUNK_BYTES
            for _ in range(7):
                await adapter.send_pcm_chunk(session, silence_chunk, TARGET_IN_SR)
                await asyncio.sleep(0.02)
            await adapter.send_audio_stream_end(session)
            await safe_send_json({
                "type": "status",
                "stage": "waiting_ai",
                "turn_id": t.turn_id,
            })
        except asyncio.CancelledError:
            pass
        except Exception as exc:
            await safe_send_json({
                "type": "error",
                "message": f"Loi gui audio len Gemini Live: {type(exc).__name__}: {exc}",
            })

    try:
        while True:
            msg = await ws.receive()
            if msg["type"] == "websocket.disconnect":
                break

            if msg.get("text"):
                data = json.loads(msg["text"])
                mtype = data.get("type")

                if mtype == "connect":
                    await ensure_session()

                elif mtype == "disconnect":
                    await stop_session()
                    await safe_send_json({"type": "status", "stage": "idle"})

                elif mtype == "upload_meta":
                    next_upload_realtime = bool(data.get("realtime_pace", False))

                elif mtype == "start_mic":
                    session = await ensure_session()
                    if session is not None:
                        mic_bytes_sent = 0
                        await begin_turn("mic", audio_dur_ms=0)
                        await safe_send_json({"type": "status", "stage": "recording"})

                elif mtype == "stop_mic":
                    session = session_ref["session"]
                    if session is not None and current_turn is not None:
                        current_turn.audio_end_ts = time.perf_counter()
                        current_turn.audio_dur_ms = round(
                            (mic_bytes_sent / (TARGET_IN_SR * 2)) * 1000
                        )
                        current_turn.send_ms = _diff_ms(
                            current_turn.start_ts, current_turn.audio_end_ts
                        )
                        silence_chunk = b"\x00" * CHUNK_BYTES
                        for _ in range(7):
                            await adapter.send_pcm_chunk(
                                session, silence_chunk, TARGET_IN_SR
                            )
                            await asyncio.sleep(0.015)
                        await adapter.send_audio_stream_end(session)
                        await safe_send_json({
                            "type": "status",
                            "stage": "waiting_ai",
                            "turn_id": current_turn.turn_id,
                        })

                elif mtype == "send_text":
                    text = str(data.get("text", "")).strip()
                    if not text:
                        continue
                    session = await ensure_session()
                    if session is not None:
                        t = await begin_turn("text", audio_dur_ms=0)
                        t.audio_end_ts = time.perf_counter()
                        t.send_ms = 0
                        await safe_send_json({
                            "type": "input_transcript",
                            "turn_id": t.turn_id,
                            "text": text,
                        })
                        await safe_send_json({
                            "type": "status",
                            "stage": "waiting_ai",
                            "turn_id": t.turn_id,
                        })
                        await adapter.send_text_turn(session, text)

                elif mtype == "interrupt":
                    if current_turn is not None:
                        current_turn.drop_audio = True
                    await safe_send_json({"type": "status", "stage": "listening"})

            elif msg.get("bytes"):
                raw = msg["bytes"]
                if len(raw) < 2:
                    continue
                tag = raw[0]
                payload = raw[1:]

                if tag == 0x01:
                    session = session_ref["session"]
                    if session is not None:
                        mic_bytes_sent += len(payload)
                        await adapter.send_pcm_chunk(session, payload, TARGET_IN_SR)

                elif tag == 0x02:
                    if upload_task is not None and not upload_task.done():
                        upload_task.cancel()
                        try:
                            await upload_task
                        except (asyncio.CancelledError, Exception):
                            pass
                    upload_task = asyncio.create_task(
                        stream_wav_to_session(payload, next_upload_realtime)
                    )

    except WebSocketDisconnect:
        pass
    finally:
        await stop_session()


if __name__ == "__main__":
    import uvicorn

    uvicorn.run("web_app:app", host="127.0.0.1", port=APP_PORT, reload=False)