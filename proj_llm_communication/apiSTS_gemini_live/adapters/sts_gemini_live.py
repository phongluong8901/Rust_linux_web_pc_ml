import asyncio
import base64
import os
import re
from typing import Any, AsyncIterator

from google import genai
from google.genai import types

RATE_RE = re.compile(r"rate=(\d+)", re.IGNORECASE)

DEFAULT_SYSTEM_PROMPT = (
    "Bạn là trợ lý giọng nói tiếng Việt. "
    "Hãy trả lời ngắn gọn, tự nhiên 1 đến 3 câu như đang trò chuyện trực tiếp. "
    "Giữ nguyên các thuật ngữ kỹ thuật tiếng Anh khi người nói có dùng."
)


def _extract_sample_rate(mime_type: str | None, default_sr: int = 24000) -> int:
    if not mime_type:
        return default_sr
    m = RATE_RE.search(mime_type)
    return int(m.group(1)) if m else default_sr


class GeminiLiveSTSAdapter:
    def __init__(
        self,
        api_key: str,
        model: str | None = None,
        voice: str | None = None,
        api_version: str | None = None,
        system_prompt: str | None = None,
    ) -> None:
        self.api_key = api_key.strip()
        self.model = (
            model
            or os.environ.get(
                "GEMINI_LIVE_MODEL", "gemini-2.5-flash-native-audio-preview-12-2025"
            )
        ).strip()
        self.voice = (voice or os.environ.get("GEMINI_LIVE_VOICE", "Kore")).strip()
        self.api_version = (
            api_version
            if api_version is not None
            else os.environ.get("GEMINI_LIVE_API_VERSION", "v1beta").strip()
        )
        self.use_speech_config = (
            os.environ.get("GEMINI_LIVE_USE_SPEECH_CONFIG", "1") == "1"
        )
        self.enable_transcription = (
            os.environ.get("GEMINI_LIVE_TRANSCRIPTION", "1") == "1"
        )
        self.send_stream_end = (
            os.environ.get("GEMINI_LIVE_SEND_STREAM_END", "1") == "1"
        )
        self.system_prompt = system_prompt or DEFAULT_SYSTEM_PROMPT

        if self.api_version:
            self.client = genai.Client(
                api_key=self.api_key,
                http_options=types.HttpOptions(api_version=self.api_version),
            )
        else:
            self.client = genai.Client(api_key=self.api_key)

    def build_config(self) -> types.LiveConnectConfig:
        kwargs: dict[str, Any] = {
            "response_modalities": ["AUDIO"],
            "system_instruction": types.Content(
                parts=[types.Part(text=self.system_prompt)]
            ),
        }
        if self.use_speech_config and self.voice:
            kwargs["speech_config"] = types.SpeechConfig(
                voice_config=types.VoiceConfig(
                    prebuilt_voice_config=types.PrebuiltVoiceConfig(
                        voice_name=self.voice
                    )
                )
            )
        if self.enable_transcription and hasattr(types, "AudioTranscriptionConfig"):
            kwargs["input_audio_transcription"] = types.AudioTranscriptionConfig()
            kwargs["output_audio_transcription"] = types.AudioTranscriptionConfig()
        return types.LiveConnectConfig(**kwargs)

    def open_session(self):
        return self.client.aio.live.connect(
            model=self.model,
            config=self.build_config(),
        )

    def _list_live_models_sync(self) -> list[dict[str, Any]]:
        results: list[dict[str, Any]] = []
        seen: set[str] = set()
        for m in self.client.models.list():
            name = str(getattr(m, "name", "") or "")
            if not name or name in seen:
                continue
            actions = [str(a) for a in (getattr(m, "supported_actions", None) or [])]
            low = name.lower()
            is_live = (
                "bidiGenerateContent" in actions
                or "live" in low
                or "native-audio" in low
                or "dialog" in low
            )
            if is_live:
                seen.add(name)
                results.append(
                    {
                        "name": name.removeprefix("models/"),
                        "actions": actions,
                    }
                )
        return results

    async def list_live_models(self) -> list[dict[str, Any]]:
        return await asyncio.to_thread(self._list_live_models_sync)

    async def send_pcm_chunk(
        self,
        session: Any,
        pcm_bytes: bytes,
        sample_rate: int = 16000,
    ) -> None:
        if not pcm_bytes:
            return
        mime = f"audio/pcm;rate={sample_rate}"
        if hasattr(session, "send_realtime_input"):
            try:
                await session.send_realtime_input(
                    audio=types.Blob(data=pcm_bytes, mime_type=mime)
                )
                return
            except TypeError:
                pass
        await session.send(input={"data": pcm_bytes, "mime_type": mime})

    async def send_audio_stream_end(self, session: Any) -> None:
        if not self.send_stream_end:
            return
        if hasattr(session, "send_realtime_input"):
            try:
                await session.send_realtime_input(audio_stream_end=True)
            except TypeError:
                pass

    async def send_text_turn(self, session: Any, text: str) -> None:
        clean = text.strip()
        if not clean:
            return
        if hasattr(session, "send_client_content"):
            try:
                await session.send_client_content(
                    turns=types.Content(
                        role="user",
                        parts=[types.Part(text=clean)],
                    ),
                    turn_complete=True,
                )
                return
            except TypeError:
                pass
        await session.send(input=clean, end_of_turn=True)

    async def iter_events(self, session: Any) -> AsyncIterator[dict[str, Any]]:
        carry = b""
        current_sr = 24000
        empty_loops = 0

        while True:
            got_any = False
            async for response in session.receive():
                got_any = True
                empty_loops = 0
                sc = getattr(response, "server_content", None)
                if sc is None:
                    continue

                if getattr(sc, "interrupted", False):
                    carry = b""
                    yield {"type": "interrupted"}

                in_tr = getattr(sc, "input_transcription", None)
                in_text = getattr(in_tr, "text", None) if in_tr else None
                if in_text:
                    yield {"type": "input_transcript", "text": in_text}

                out_tr = getattr(sc, "output_transcription", None)
                out_text = getattr(out_tr, "text", None) if out_tr else None
                if out_text:
                    yield {"type": "output_transcript", "text": out_text}

                model_turn = getattr(sc, "model_turn", None)
                if model_turn:
                    for part in getattr(model_turn, "parts", None) or []:
                        inline = getattr(part, "inline_data", None)
                        if inline and inline.data:
                            raw = inline.data
                            if isinstance(raw, str):
                                raw = base64.b64decode(raw)
                            current_sr = _extract_sample_rate(
                                getattr(inline, "mime_type", None), current_sr
                            )
                            merged = carry + raw
                            even_len = (len(merged) // 2) * 2
                            carry = merged[even_len:]
                            if even_len > 0:
                                yield {
                                    "type": "audio",
                                    "pcm_bytes": merged[:even_len],
                                    "sample_rate": current_sr,
                                }
                        elif getattr(part, "text", None) and not getattr(
                            part, "thought", False
                        ):
                            yield {"type": "output_text", "text": part.text}

                if getattr(sc, "turn_complete", False):
                    carry = b""
                    yield {"type": "turn_complete"}

            if not got_any:
                empty_loops += 1
                if empty_loops >= 5:
                    break
                await asyncio.sleep(0.05)