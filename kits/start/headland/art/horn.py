"""Synthesize the signal and its echoes. Python 3 with NumPy and FFmpeg with libvorbis."""
import os
from pathlib import Path
import subprocess
import numpy as np

rate = 44100
rng = np.random.default_rng(740)
t = np.arange(rate * 6) / rate
air = rng.normal(size=len(t))
puff = np.convolve(air, np.hanning(65) / 7, "same")
pressure = np.interp(t, t[::1102], rng.normal(size=len(t[::1102])))


def reed(start, stop, pitch, level):
    u = np.maximum(t - start, 0.)
    # The pressure of the air also bends the pitch at the start of a note.
    sustain = np.exp(-np.maximum(t - stop, 0.) / .157)
    air_in = (1. - np.exp(-u / .042)) * sustain
    hz = pitch * (.962 + .038 * air_in + .00085 * pressure)
    phase = np.cumsum(hz) * (2 * np.pi / rate)
    tone = np.sin(phase) * .82
    for i, strength in enumerate((.69, .29, .21, .119, .055, .064, .02), 2):
        tone += np.sin(i * phase + i * 1.77) * strength * air_in ** (i * .22)
    return level * (tone + .021 * puff) * (1. + .018 * pressure) * air_in


dry = reed(.08, 2.14, 118., 1.) + reed(.125, 2.16, 158.2, .41)
# Irregular early returns from the cliff and a broad wash behind them.
wave = dry.copy()
for sec, gain in ((.113, .19), (.224, .124), (.45, .115), (.78, .08), (1.82, .024)):
    offset = round(sec * rate)
    wave[offset:] += dry[:-offset] * gain
scatter = air[:rate * 3] * np.exp(-2.1 * t[:rate * 3])
wet = np.fft.irfft(np.fft.rfft(dry, 2 * len(t)) * np.fft.rfft(scatter, 2 * len(t)))
wave += wet[:len(t)] * .00124
wave *= np.minimum(1., (6. - t) * 5)
dest = Path(__file__).resolve().parents[1] / "game/assets/sounds/headland-horn.ogg"
dest.parent.mkdir(exist_ok=True, parents=True)
subprocess.run([
    os.environ.get("FFMPEG", "ffmpeg"), "-v", "error", "-f", "f32le", "-ar", str(rate),
    "-ac", "1", "-i", "pipe:0", "-c:a", "libvorbis", "-q:a", "4", "-y", str(dest),
], input=(wave * (.86 / max(abs(wave)))).astype("<f4").tobytes(), check=True)
