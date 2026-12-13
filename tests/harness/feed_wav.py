#!/usr/bin/env python3
"""가짜 마이크 — 16 kHz mono s16 wav 를 실시간 속도로 표준출력에 흘리고, 그 뒤로는 죽을 때까지
무음을 흘린다(진짜 마이크처럼 끊기지 않는다).

unim-voice --serve 시험용: UNIM_VOICE_CAPTURE_CMD="python3 feed_wav.py <wav>"
"""
import array
import struct
import sys
import time

CHUNK = 1600  # 0.1 s


def read_wav_s16(path: str) -> bytes:
    """16 kHz mono wav(s16 또는 float32) → s16le 바이트. wave 모듈은 float32 를 못 읽어 직접 푼다."""
    raw = open(path, "rb").read()
    if raw[:4] != b"RIFF" or raw[8:12] != b"WAVE":
        sys.exit("wav 가 아니다")
    fmt = data = None
    pos = 12
    while pos + 8 <= len(raw):
        cid, size = raw[pos:pos + 4], struct.unpack("<I", raw[pos + 4:pos + 8])[0]
        body = raw[pos + 8:pos + 8 + size]
        if cid == b"fmt ":
            fmt = struct.unpack("<HHIIHH", body[:16])
        elif cid == b"data":
            data = body
        pos += 8 + size + (size & 1)
    if fmt is None or data is None:
        sys.exit("fmt/data 청크 없음")
    tag, ch, rate, _, _, bits = fmt
    if (ch, rate) != (1, 16000):
        sys.exit("16 kHz mono 만 받는다")
    if tag == 1 and bits == 16:
        return data
    if tag == 3 and bits == 32:
        f = array.array("f", data)
        return array.array("h", (max(-32768, min(32767, int(x * 32767))) for x in f)).tobytes()
    sys.exit(f"지원하지 않는 형식(tag={tag}, bits={bits})")


def main() -> None:
    data = read_wav_s16(sys.argv[1])
    out = sys.stdout.buffer
    silence = b"\0\0" * CHUNK
    start = time.monotonic()
    sent = 0  # 표본 수
    pos = 0
    while True:
        if pos < len(data):
            buf = data[pos:pos + CHUNK * 2]
            pos += len(buf)
        else:
            buf = silence
        out.write(buf)
        out.flush()
        sent += len(buf) // 2
        lag = sent / 16000 - (time.monotonic() - start)
        if lag > 0:
            time.sleep(lag)


if __name__ == "__main__":
    try:
        main()
    except (BrokenPipeError, KeyboardInterrupt):
        pass
