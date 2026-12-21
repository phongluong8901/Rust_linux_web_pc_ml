from dataclasses import dataclass, field


@dataclass
class TurnMetrics:
    record_stop_ts: float = 0.0
    stt_done_ts: float = 0.0
    llm_start_ts: float = 0.0
    llm_first_token_ts: float = 0.0
    first_chunk_sent_ts: float = 0.0
    tts_first_audio_ts: float = 0.0
    tts_calls: int = 0
    chunks: list[str] = field(default_factory=list)

    def report(self) -> None:
        def ms(a: float, b: float) -> str:
            return f"{(b - a) * 1000:.0f} ms" if a and b else "n/a"

        print(
            f"[METRICS] STT={ms(self.record_stop_ts, self.stt_done_ts)} | "
            f"LLM_TTFT={ms(self.llm_start_ts, self.llm_first_token_ts)} | "
            f"Chunk1_buf={ms(self.llm_first_token_ts, self.first_chunk_sent_ts)} | "
            f"TTS_TTFB={ms(self.first_chunk_sent_ts, self.tts_first_audio_ts)} | "
            f"Total_E2E={ms(self.record_stop_ts, self.tts_first_audio_ts)} | "
            f"TTS_calls={self.tts_calls}"
        )