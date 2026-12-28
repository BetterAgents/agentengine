"""Grow four leafy sprays as a cutout texture. No downloaded inputs.

Python 3 with numpy, scipy and Pillow. Run before trees.py. The stem is in the
middle of the lower edge of each quadrant, with a little room for distant mips.
"""

from math import cos, pi, sin
from pathlib import Path

import numpy as np
from PIL import Image
from scipy.ndimage import distance_transform_edt, gaussian_filter

OUT = Path(__file__).resolve().parents[1] / "assets/textures/woodland"
OUT.mkdir(parents=True, exist_ok=True)
CELL = 768


def unit(v):
    return np.clip(v, 0.0, 1.0)


def sprite(seed):
    rng = np.random.default_rng(seed)
    u = rng.uniform
    # Each leaf has a primary vein and alternating side veins. Map onto leaf
    # coordinates in a local rectangle, with the petiole at y = 0.
    pigment = np.zeros((CELL, CELL, 4))
    bump = np.zeros((CELL, CELL, 3))
    elevation = np.zeros((CELL, CELL))

    def stamp(base, direction, length, wide, light, wood=False):
        along = np.array([sin(direction), -cos(direction)])
        side = np.array([cos(direction), sin(direction)])
        end = base + length * along
        left, top = np.maximum(
            np.floor((np.minimum(base, end) - 1.5 * wide) * CELL).astype(int), 0
        )
        right, bottom = np.minimum(
            np.ceil((np.maximum(base, end) + 1.5 * wide) * CELL).astype(int), CELL
        )
        if right <= left or bottom <= top:
            return
        at = (slice(top, bottom), slice(left, right))
        y, x = np.ogrid[top:bottom, left:right]
        px = (x + 0.5) / CELL - base[0]
        py = (y + 0.5) / CELL - base[1]
        v = (px * along[0] + py * along[1]) / length
        w = (px * side[0] + py * side[1]) / wide
        if wood:
            cover = (v >= -0.02) & (v <= 1.02) & (abs(w) < 1.0 - 0.43 * v)
            color = (0.67 + 0.32 * np.cos(w * 1.5) + v * 0.2)[..., None] * np.array(
                [93, 79, 45]
            )
            slope = np.dstack(
                [0.45 * w * side[0], -0.45 * w * side[1], np.ones_like(w)]
            )
            elevation[at][cover] = 0.13
        else:
            mid = w + 0.13 * np.sin(5.4 * v) * sin(direction * 11.4)
            m = abs(mid)
            teeth = (
                1.0 + 0.065 * np.sin(183 * v + 2.1 * mid) + 0.026 * np.cos(79 * v + mid)
            )
            ribs = 11.3 * v - 1.23 * m - 0.9 * m * m + 0.14 * np.sign(mid)
            q = unit((v - 0.06) / 0.923)
            edge = np.sin(pi * q) ** 0.82 * (1.21 - 0.43 * q) * teeth
            petiole = 0.029 + 0.016 * (1.0 - q)
            cover = ((m < edge) | (m < petiole)) & (v >= 0) & (v < 0.986)
            spine = np.exp(-np.square(mid / 0.056)) * (1.0 - 0.57 * q)
            rib = np.exp(-np.square(17.0 * (ribs - np.rint(ribs)))) * (1.0 - 0.56 * m)
            dapple = 0.061 * np.sin(28 * v + 26 * mid) + 0.043 * rng.normal(
                size=m.shape
            )
            shade = unit(
                0.5 + 0.25 * q + 0.12 * mid + 0.046 * np.cos(2 * pi * ribs) + dapple
            )
            color = (
                (np.array([42.0, 52.0, 26.0]) + shade[..., None] * [130.0, 130.0, 69.0])
                * light
                * u(0.79, 1.14)
            )
            color += np.maximum(spine, 0.69 * rib)[..., None] * [32, 27, 6]
            turn = u(-0.46, 0.46) + 0.275 * np.sign(mid) + 0.042 * np.sin(6.28 * ribs)
            rise = u(-0.35, 0.31) + 0.24 * v + 0.07 * np.cos(6.28 * ribs)
            slope = np.dstack(
                [
                    turn * side[0] + rise * along[0],
                    -turn * side[1] - rise * along[1],
                    np.ones_like(w),
                ]
            )
            elevation[at][cover] = 0.34 + 0.22 * light + 0.32 * q[cover]
        patch = pigment[at]
        patch[cover, :3] = color[cover]
        patch[cover, 3] = 255.0
        bump[at][cover] = slope[cover]

    def branch(base, direction, length, thick):
        along = np.array([sin(direction), -cos(direction)])
        stamp(base, direction, length, thick, 0.77, True)
        return base + along * length

    base = np.array([0.50, 0.983])
    drift = u(-0.12, 0.12)
    pts = [base]
    for j in range(6):
        a = drift + 0.15 * sin(j * 1.46)
        pts.append(branch(pts[-1], a, u(0.108, 0.128), 0.0089 - j * 0.00086))
    small = []
    for j in range(1, 7):
        for sign in [-1.0, 1.0]:
            if j > 2 and rng.random() < 0.145:
                continue
            angle = sign * u(0.70, 1.32) + drift
            reach = u(0.235, 0.319) * (1.16 - 0.109 * j)
            n = 4 if j < 5 else 3
            tip = pts[j]
            for k in range(n):
                tip = branch(tip, angle, reach / n, 0.0051 - 0.00061 * k)
                angle += u(-0.31, 0.22)
                size = u(0.114, 0.173) * (0.91 + 0.05 * k)
                small.append(
                    (
                        tip,
                        angle + (-1) ** k * u(0.55, 1.11),
                        size,
                        0.58 + 0.39 * (k / n),
                    )
                )
            small.append((tip, angle, u(0.104, 0.189), 1.02))
    small.append((pts[-1], u(-0.17, 0.17), 0.171, 1.09))
    for p, d, L, h in small:
        end = p + L * np.array([sin(d), -cos(d)])
        if np.any(end < 0.033) or np.any(end > 0.969):
            L *= 0.76
        stamp(p, d, L, L * u(0.211, 0.321), h)
    # Bark in the shade under another leaflet darkens at the edge of its neighbour.
    cover = pigment[..., 3] > 0.0
    neighbour = gaussian_filter(elevation, 5.2)
    pigment[:, :, :3] *= (1.0 - 0.45 * unit((neighbour - elevation) * 3.0))[:, :, None]
    pigment[:13, :, 3] = 0
    pigment[-10:, :, 3] = 0
    pigment[:, :13, 3] = 0
    pigment[:, -13:, 3] = 0
    bump /= np.maximum(1e-12, np.linalg.norm(bump, axis=2, keepdims=True))
    index = distance_transform_edt(~cover, return_distances=False, return_indices=True)
    pigment[:, :, :3] = pigment[index[0], index[1], :3]
    bump = bump[index[0], index[1]]
    return pigment, (bump + 1.0) * 127.5


if __name__ == "__main__":
    cells = [sprite(14003 + i) for i in range(4)]
    for j, name in enumerate(["sprays.webp", "nerves.jpg"]):
        a = np.vstack(
            [np.hstack([cell[j] for cell in cells[i : i + 2]]) for i in (0, 2)]
        )
        tex = Image.fromarray(np.clip(np.rint(a), 0, 255).astype(np.uint8))
        if j == 0:
            tex.save(OUT / name, quality=94, method=5, exact=True)
        else:
            tex.save(OUT / name, quality=89, subsampling=0)
