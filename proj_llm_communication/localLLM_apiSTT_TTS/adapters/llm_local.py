import asyncio
import json
import os
from typing import AsyncIterator

import httpx

SYSTEM_PROMPT = (
    "Bạn là trợ lý giọng nói tiếng Việt. Trả lời ngắn gọn 1 đến 3 câu văn nói tự nhiên. "
    "Không dùng markdown, dấu sao, danh sách gạch đầu dòng hay emoji."
)


class _ThinkTagFilter:
    OPEN_TAG = "<think>"
    CLOSE_TAG = "</think>"

    def __init__(self) -> None:
        self.in_think = False
        self.buf = ""
        self.strip_leading = False

    @staticmethod
    def _partial_prefix_len(text: str, tag: str) -> int:
        max_len = min(len(text), len(tag) - 1)
        for k in range(max_len, 0, -1):
            if text.endswith(tag[:k]):
                return k
        return 0

    def _emit(self, chunk: str) -> str:
        if not chunk:
            return ""
        if self.strip_leading:
            chunk = chunk.lstrip()
            if not chunk:
                return ""
            self.strip_leading = False
        return chunk

    def feed(self, text: str) -> str:
        self.buf += text
        out: list[str] = []
        while self.buf:
            if not self.in_think:
                idx = self.buf.find(self.OPEN_TAG)
                if idx != -1:
                    out.append(self._emit(self.buf[:idx]))
                    self.buf = self.buf[idx + len(self.OPEN_TAG) :]
                    self.in_think = True
                    continue
                keep = self._partial_prefix_len(self.buf, self.OPEN_TAG)
                if keep:
                    out.append(self._emit(self.buf[:-keep]))
                    self.buf = self.buf[-keep:]
                    break
                out.append(self._emit(self.buf))
                self.buf = ""
                break

            idx = self.buf.find(self.CLOSE_TAG)
            if idx != -1:
                self.buf = self.buf[idx + len(self.CLOSE_TAG) :]
                self.in_think = False
                self.strip_leading = True
                continue
            keep = min(len(self.buf), len(self.CLOSE_TAG) - 1)
            self.buf = self.buf[-keep:] if keep else ""
            break
        return "".join(out)

    def flush(self) -> str:
        if self.in_think or not self.buf:
            self.buf = ""
            return ""
        rem = self._emit(self.buf)
        self.buf = ""
        return rem


def _normalize_urls(base_url: str) -> tuple[str, str]:
    clean = base_url.strip().rstrip("/")
    if clean.endswith("/chat/completions"):
        return clean, clean[: -len("/chat/completions")] + "/models"
    if clean.endswith("/v1"):
        return f"{clean}/chat/completions", f"{clean}/models"
    return f"{clean}/v1/chat/completions", f"{clean}/v1/models"


class LocalLLMAdapter:
    def __init__(
        self,
        base_url: str | None = None,
        model: str | None = None,
        api_key: str | None = None,
        temperature: float | None = None,
        max_tokens: int | None = None,
    ) -> None:
        raw_url = base_url or os.environ.get("LOCAL_LLM_BASE_URL", "http://127.0.0.1:11434/v1")
        self.chat_url, self.models_url = _normalize_urls(raw_url)
        self.model = (model or os.environ.get("LOCAL_LLM_MODEL", "local-model")).strip()
        self.api_key = (
            api_key if api_key is not None else os.environ.get("LOCAL_LLM_API_KEY", "")
        ).strip()
        self.temperature = (
            temperature
            if temperature is not None
            else float(os.environ.get("LOCAL_LLM_TEMPERATURE", "0.5"))
        )
        self.max_tokens = (
            max_tokens
            if max_tokens is not None
            else int(os.environ.get("LOCAL_LLM_MAX_TOKENS", "160"))
        )
        self._client: httpx.AsyncClient | None = None

    def _get_client(self) -> httpx.AsyncClient:
        if self._client is None or self._client.is_closed:
            timeout = httpx.Timeout(connect=5.0, read=60.0, write=10.0, pool=5.0)
            self._client = httpx.AsyncClient(timeout=timeout)
        return self._client

    def _headers(self) -> dict[str, str]:
        headers = {"Content-Type": "application/json"}
        if self.api_key:
            headers["Authorization"] = f"Bearer {self.api_key}"
        return headers

    async def ping(self) -> dict:
        client = self._get_client()
        try:
            resp = await client.get(self.models_url, headers=self._headers(), timeout=3.5)
            resp.raise_for_status()
            data = resp.json()
            models: list[str] = []
            for item in data.get("data", []):
                if isinstance(item, dict) and item.get("id"):
                    models.append(str(item["id"]))
            for item in data.get("models", []):
                if isinstance(item, dict):
                    name = item.get("name") or item.get("model")
                    if name and str(name) not in models:
                        models.append(str(name))
            return {
                "ok": True,
                "chat_url": self.chat_url,
                "configured_model": self.model,
                "models": models,
            }
        except Exception as exc:
            return {
                "ok": False,
                "chat_url": self.chat_url,
                "configured_model": self.model,
                "error": f"{type(exc).__name__}: {exc}",
            }

    async def stream_reply(
        self,
        user_text: str,
        cancel_event: asyncio.Event | None = None,
    ) -> AsyncIterator[str]:
        payload = {
            "model": self.model,
            "stream": True,
            "messages": [
                {"role": "system", "content": SYSTEM_PROMPT},
                {"role": "user", "content": user_text},
            ],
            "temperature": self.temperature,
            "max_tokens": self.max_tokens,
        }
        client = self._get_client()
        think_filter = _ThinkTagFilter()

        async with client.stream(
            "POST",
            self.chat_url,
            headers=self._headers(),
            json=payload,
        ) as resp:
            if resp.status_code != 200:
                body = (await resp.aread()).decode("utf-8", errors="replace")
                raise RuntimeError(f"Local LLM HTTP {resp.status_code}: {body[:300]}")

            async for line in resp.aiter_lines():
                if cancel_event is not None and cancel_event.is_set():
                    break
                if not line or not line.startswith("data:"):
                    continue
                raw = line[5:].strip()
                if raw == "[DONE]":
                    break
                data = json.loads(raw)
                if "error" in data and data["error"]:
                    raise RuntimeError(f"Local LLM error: {data['error']}")
                choices = data.get("choices") or []
                if not choices:
                    continue
                delta = choices[0].get("delta") or {}
                token = delta.get("content") or ""
                if not token:
                    continue
                visible = think_filter.feed(token)
                if visible:
                    yield visible

        if cancel_event is None or not cancel_event.is_set():
            tail = think_filter.flush()
            if tail:
                yield tail

    async def close(self) -> None:
        if self._client is not None and not self._client.is_closed:
            await self._client.aclose()