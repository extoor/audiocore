#!/usr/bin/env python3
"""Two VGM test pieces for utils/audiocore-results.sh, 20 s each: YM3812 (OPL2, with the
rhythm mode's drums) and YMF262 (OPL3: both register banks, four-operator-free stereo
channels). Instruments, a melody, a bass, chords, deep vibrato and tremolo halfway.

    utils/audiocore-vgm.py <out dir>        # writes opl2.vgm, opl3.vgm
"""
import struct
import sys

RATE = 44100
OPS = [0, 1, 2, 8, 9, 10, 16, 17, 18]          # the modulator of each channel
MELODY = [72, 76, 79, 84, 83, 79, 76, 74]
BASS = [36, 41, 43, 36]


def piece(chip, clock_at, clock, name, out):
    data = bytearray()
    cmd = {0: 0x5A} if chip == "opl2" else {0: 0x5E, 1: 0x5F}

    def w(bank, reg, value):
        data.extend(bytes([cmd[bank], reg, value]))

    def wait(n):
        while n > 0:
            k = min(n, 65535)
            data.extend(b"\x61" + struct.pack("<H", k))
            n -= k

    banks = (0, 1) if chip == "opl3" else (0,)
    if chip == "opl3":
        w(1, 0x05, 1)                           # OPL3 mode
    w(0, 0x01, 0x20)                            # waveform select on

    def instrument(bank, ch, mult, tl, ar, sr, wave, fb):
        m = OPS[ch]
        for op, (mu, level) in ((m, (mult, tl)), (m + 3, (1, 0))):
            w(bank, 0x20 + op, 0x20 | mu | (0x80 if op == m else 0) | (0x40 if ch % 2 else 0))
            w(bank, 0x40 + op, level)
            w(bank, 0x60 + op, (ar << 4) | 4)
            w(bank, 0x80 + op, (sr << 4) | 6)
            w(bank, 0xE0 + op, wave)
        pan = 0x30 if chip == "opl2" else (0x10 if bank == 0 else 0x20)
        w(bank, 0xC0 + ch, pan | (fb << 1))

    kinds = [(1, 18, 15, 5, 0, 5), (1, 10, 13, 6, 1, 3), (2, 24, 12, 4, 2, 6), (1, 16, 14, 7, 0, 2)]
    for b in banks:
        for ch in range(6):
            instrument(b, ch, *kinds[ch % 4])

    def key(bank, ch, note, on):
        freq = 440 * 2 ** ((note - 69) / 12)
        block = 0
        f = freq * 2 ** 20 / (clock / 72)
        while f > 1023 and block < 7:
            f /= 2
            block += 1
        f = round(f)
        w(bank, 0xA0 + ch, f & 255)
        w(bank, 0xB0 + ch, (0x20 if on else 0) | (block << 2) | (f >> 8))

    def chord(i):
        return [60, 64, 67] if i % 16 < 8 else [57, 60, 65]

    rhythm = chip == "opl2"
    if rhythm:
        w(0, 0xBD, 0x20)
    step = RATE // 4
    for i in range(80):
        effects = 0xC0 if i >= 40 else 0
        for b in banks:
            key(b, 0, MELODY[i % 8] - 12 * b, True)
            if i % 2 == 0:
                key(b, 1, BASS[(i // 2) % 4] + 12 * b, True)
            if i % 8 == 0:
                for ch, k in zip((2, 3, 4), chord(i)):
                    key(b, ch, k, True)
        drums = (0x10 if i % 4 == 0 else 0) | (0x08 if i % 4 == 2 else 0) | 0x01
        w(0, 0xBD, effects | (0x20 | drums if rhythm else 0))
        wait(step - 200)
        for b in banks:
            key(b, 0, MELODY[i % 8] - 12 * b, False)
            if i % 2 == 1:
                key(b, 1, BASS[(i // 2) % 4] + 12 * b, False)
            if i % 8 == 7:
                for ch, k in zip((2, 3, 4), chord(i)):
                    key(b, ch, k, False)
        w(0, 0xBD, effects | (0x20 if rhythm else 0))
        wait(200)
    wait(RATE)
    data += b"\x66"

    total, i = 0, 0
    while i < len(data) and data[i] != 0x66:
        if data[i] == 0x61:
            total += struct.unpack_from("<H", data, i + 1)[0]
        i += 3
    head = bytearray(0x100)
    head[0:4] = b"Vgm "
    struct.pack_into("<I", head, 0x08, 0x171)
    struct.pack_into("<I", head, 0x18, total)
    struct.pack_into("<I", head, 0x34, 0x100 - 0x34)
    struct.pack_into("<I", head, clock_at, clock)
    body = head + data
    struct.pack_into("<I", body, 0x04, len(body) - 4)
    with open(f"{out}/{name}", "wb") as f:
        f.write(body)


if __name__ == "__main__":
    piece("opl2", 0x50, 3579545, "opl2.vgm", sys.argv[1])
    piece("opl3", 0x5C, 14318180, "opl3.vgm", sys.argv[1])
