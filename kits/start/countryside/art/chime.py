"""A small bell with a beating fifth and a short reflection. Python 3, NumPy and SoundFile."""
from pathlib import Path

import numpy as np
import soundfile as sf

rate = 44100
t = np.arange(4 * rate) / rate
wave = np.zeros_like(t)
for ratio, weight, decay in [
    (.5, .42, 1.1), (1, .95, .86), (1.201, .215, .55), (1.503, .31, .44),
    (2.002, .37, .23), (2.69, .12, .14), (4.11, .076, .071), (6.12, .041, .043),
]:
    phase = 2 * np.pi * t * 523.25 * ratio
    beating = np.sin(phase) + .48 * np.sin(phase + 2 * np.pi * 1.6 * t)
    wave += weight * beating * np.exp(-t / decay)
wave *= 1 - np.exp(-t * 430)
wave[2011:] += wave[:-2011] * .21
wave *= np.minimum(1, (4-t) * 3)
dest = Path(__file__).resolve().parents[1] / "game/assets/sounds/wayside-bell.ogg"
dest.parent.mkdir(exist_ok=True, parents=True)
sf.write(dest, wave * (.83 / max(abs(wave))), rate, subtype="VORBIS")
