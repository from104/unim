#!/usr/bin/env python3
"""libhangul 이 낸 결과를 `crates/core/unim-hangul/tests/libhangul.tsv` 로 저장한다.

시험은 이 파일만 읽으므로 libhangul 은 자료를 다시 만들 때만 필요하다(`libhangul.so.1`).
줄: 자판<TAB>글쇠열<TAB>글쇠마다 화면에 보이는 글(확정 + 조합)을 `|` 로 이은 것. `<` 는 Backspace.
"""
import ctypes as C
import pathlib
import random

L = C.CDLL("libhangul.so.1")
L.hangul_ic_new.restype = C.c_void_p
L.hangul_ic_new.argtypes = [C.c_char_p]
L.hangul_ic_process.argtypes = [C.c_void_p, C.c_int]
L.hangul_ic_process.restype = C.c_bool
L.hangul_ic_backspace.argtypes = [C.c_void_p]
L.hangul_ic_backspace.restype = C.c_bool
L.hangul_ic_reset.argtypes = [C.c_void_p]
for n in ("preedit", "commit"):
    f = getattr(L, f"hangul_ic_get_{n}_string")
    f.restype = C.POINTER(C.c_uint32)
    f.argtypes = [C.c_void_p]


def text(p):
    out = ""
    while p[len(out)]:
        out += chr(p[len(out)])
    return out


def run(ic, keys):
    L.hangul_ic_reset(ic)
    done, steps = "", []
    for k in keys:
        if k == "<":
            if not L.hangul_ic_backspace(ic):
                done = done[:-1]
        else:
            used = L.hangul_ic_process(ic, ord(k))
            done += text(L.hangul_ic_get_commit_string(ic))
            if not used:
                done += k
        steps.append(done + text(L.hangul_ic_get_preedit_string(ic)))
    return steps


CHO, JUNG, JONG = "rRseEfaqQtTdwWczxvg", "koiOjpuPhynbml", "rRsefaqtTdwczxvg"


def two_bul(r):
    keys = ""
    for _ in range(r.randint(1, 4)):
        keys += r.choice(CHO) + r.choice(JUNG)
        keys += r.choice(JUNG) if r.random() < 0.3 else ""
        keys += r.choice(JONG) if r.random() < 0.5 else ""
        keys += r.choice(JONG) if r.random() < 0.2 else ""
        keys += "<" * r.randint(1, 3) if r.random() < 0.2 else ""
        keys += r.choice(" 1.,") if r.random() < 0.1 else ""
    return keys


def three_bul(cho, jung, jong):
    def gen(r):
        keys = ""
        for _ in range(r.randint(1, 4)):
            keys += r.choice(cho) + r.choice(jung)
            keys += r.choice(jong) if r.random() < 0.6 else ""
            keys += "<" * r.randint(1, 3) if r.random() < 0.2 else ""
            keys += " " if r.random() < 0.1 else ""
        return keys

    return gen


CHO3 = "kjhuliynmo0'p;"
LAYOUTS = [
    ("ko_2bulstd", b"2", two_bul),
    ("ko_3bul390", b"39", three_bul(CHO3, "fdrtgvbce4567", "qawszx123QAWSZX!ERFCV")),
    ("ko_3bul391", b"3f", three_bul(CHO3, "fdrtgvbce4567", "qawszx123QAWSZX!@#$%ERDFCV")),
]

lines = []
for ours, theirs, gen in LAYOUTS:
    ic = L.hangul_ic_new(theirs)
    r = random.Random(ours)
    # 글쇠 하나하나와, 섞어 친 글쇠열.
    cases = [chr(c) for c in range(33, 127) if chr(c) != "<"]
    cases += sorted({gen(r) for _ in range(1000)})
    lines += ["\t".join((ours, k, "|".join(run(ic, k)))) for k in cases if "|" not in k]
out = pathlib.Path(__file__).parents[1] / "crates/core/unim-hangul/tests/libhangul.tsv"
out.write_text("\n".join(lines) + "\n")
print(len(lines), "줄", out.stat().st_size, "바이트")
