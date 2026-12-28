"""Strike a bronze disc in a glade. Python 3, NumPy and FFmpeg with libvorbis."""

import os
import subprocess
from pathlib import Path

import numpy as np

rate = 44100
t = np.arange(rate * 6) / rate
dry = np.zeros_like(t)
u = np.random.default_rng(243).uniform
for start, base, gain in [
    (0.011, 277.18, 0.72),
    (0.362, 415.305, 0.51),
    (1.03, 554.36, 0.18),
]:
    s = np.maximum(0, t - start)
    strike = (1 - np.exp(-s * 310)) * gain
    # Each mode has two close frequencies. The slightly different decay times
    # keep the wobble strongest in the low note after the mallet comes off.
    for ratio, amplitude, decay in [
        (0.504, 0.38, 1.3),
        (1, 1.0, 1.7),
        (1.186, 0.27, 1.21),
        (1.991, 0.18, 0.87),
        (2.75, 0.11, 0.32),
        (3.16, 0.16, 0.22),
        (4.04, 0.087, 0.16),
        (6.6, 0.039, 0.041),
    ]:
        h = np.sin(2 * np.pi * (base * ratio) * s)
        h += 0.58 * np.sin(
            2 * np.pi * (base * ratio + u(0.77, 2.85)) * s + u(0.2, 0.87)
        )
        dry += strike * amplitude * np.exp(-s / decay) * h
    dry += (
        strike
        * np.convolve(u(-1, 1, len(s)), np.hanning(14), "same")
        * 0.082
        * np.exp(-s / 0.009)
    )
response = u(-1, 1, len(t)) * np.exp(-2.71 * t) * 0.0043
response[:843] = 0
for wait, level in [
    (0, 1.0),
    (0.056, 0.14),
    (0.137, 0.11),
    (0.28, 0.08),
    (0.453, 0.057),
    (0.623, 0.03),
]:
    response[int(wait * rate)] = level
n = 2 * len(t)
wave = np.fft.irfft(np.fft.rfft(dry, n) * np.fft.rfft(response, n))[: len(t)]
wave *= np.minimum(1.0, (6 - t) * 2)
dest = Path(__file__).resolve().parents[1] / "game/assets/sounds/bronze.ogg"
dest.parent.mkdir(exist_ok=True, parents=True)
subprocess.run(
    [
        os.environ.get("FFMPEG", "ffmpeg"),
        "-v",
        "error",
        "-f",
        "f32le",
        "-ar",
        str(rate),
        "-ac",
        "1",
        "-i",
        "pipe:0",
        "-c:a",
        "libvorbis",
        "-q:a",
        "5",
        "-y",
        str(dest),
    ],
    input=(wave * (0.78 / max(abs(wave)))).astype("<f4").tobytes(),
    check=True,
)
