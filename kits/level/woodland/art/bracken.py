"""Bracken. A frond of toothed leaflets, folded along the rib of each leaflet
and tied to a curved stem. All the blades of a plant grow from the same point."""

import sys
from math import cos, pi, sin
from pathlib import Path

import numpy as np
from PIL import Image
from scipy.ndimage import distance_transform_edt

root = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(root.parent / "coast/art"))
from forms import Mesh, Y, grid, unit


def pinnae():
    rng = np.random.default_rng(135)
    u = rng.uniform
    h, w = 1536, 512
    z, x = np.mgrid[0:h, 0:w]
    s = 1.0 - z / h
    center = w * (0.508 + 0.023 * np.sin(s * 9.0))
    p = (x - center) / w
    blade = np.zeros((h, w, 4))
    normal = np.zeros((h, w, 3))
    # A pale uninterrupted rachis.
    stem = (abs(p) < (0.004 + 0.011 * (1.0 - s))) & (s < 0.988)
    blade[stem] = [166, 169, 92, 255]
    normal[:, :, 0] = p * 53.0
    normal[:, :, 2] = 1.0
    for side in (-1, 1):
        for i in range(32):
            f = (i + u(0.15, 0.82)) / 32.0
            at = 0.19 + f * 0.785
            length = (
                (1.0 - f**2.1) ** 0.71
                * (0.19 + 0.268 * (1.0 - np.exp(-f * 14.0)))
                * u(0.94, 1.07)
            )
            length += 0.013
            thickness = 0.043 * (0.59 + 0.48 * (1.0 - f) ** 0.45)
            ang = 0.21 + 0.57 * f * f + u(-0.063, 0.079)
            a, b = cos(ang), sin(ang)
            rows = slice(
                max(0, int(h * (1 - at) - w * (length + 0.116))),
                min(h, int(h * (1.0 - at) + 0.07 * w)),
            )
            xv = p[rows] * side
            yv = (s[rows] - at) * h / w
            t = (xv * a + yv * b) / length
            bend = 0.069 * np.sin(5.0 * t) + 0.19 * t * t
            v = (-xv * b + yv * a + length * 0.36 * bend) / thickness
            end = np.clip(t, 0.0, 1.0)
            edge = np.sin(pi * (end**0.67)) ** 0.72 * (1.0 - 0.37 * t)
            n = 8.15 * t - 0.146 * np.abs(v)
            cut = 0.81 + 0.22 * np.sin(6.28 * n + 1.3) + 0.046 * np.sin(97.0 * t)
            inside = (
                (t >= 0.0) & (t <= 1.0) & (np.abs(v) < edge * cut + 0.08 * (1.0 - t))
            )
            vein = np.exp(-((v / 0.078) ** 2))
            ribs = np.exp(-(((n - np.floor(n) - 0.25) / 0.11) ** 2))
            shade = (
                0.69
                + 0.26 * end
                + 0.27 * vein
                + 0.1 * ribs
                + 0.17 * v
                + 0.13 * np.cos(13.0 * t)
            )
            shade += rng.normal(0.0, 0.053, size=v.shape)
            colour = shade[..., None] * np.array([100.0, 142.0, 45.0]) * u(0.81, 1.1)
            colour += (vein + 0.27 * ribs)[..., None] * [29, 22, 17]
            blade[rows, :, :3][inside] = colour[inside]
            blade[rows, :, 3][inside] = 255.0
            fold = 0.64 * np.tanh(7.0 * v) + 0.11 * np.sin(50.0 * t + v)
            turn = 0.27 * np.cos(7.0 * t + at) + u(-0.3, 0.29)
            slope = np.dstack(
                [side * (a * turn - b * fold), -(b * turn + a * fold), np.ones_like(t)]
            )
            normal[rows][inside] = unit(slope)[inside]
    blank = blade[:, :, 3] < 128.0
    fill = distance_transform_edt(blank, return_distances=False, return_indices=True)
    blade[:, :, :3] = blade[fill[0], fill[1], :3]
    normal = unit(normal[fill[0], fill[1]])
    folder = root / "assets/textures/woodland"
    folder.mkdir(parents=True, exist_ok=True)
    for data, name in [(blade, "pinnae.webp"), ((normal + 1.0) * 127.5, "fold.jpg")]:
        im = Image.fromarray(np.uint8(np.clip(data, 0.0, 255.0)))
        im.save(folder / name, quality=91, subsampling=0)


def fern(name, seed):
    rng = np.random.default_rng(seed)
    u = rng.uniform
    m = Mesh()
    for i in range(17):
        a = i * 2.4
        young = (i / 17.0) ** 1.36
        forward = np.array([cos(a), 0.0, sin(a)])
        side = np.cross(forward, Y)
        h = u(0.56, 0.92) * (1.0 - 0.45 * young)
        pitch = u(0.76, 1.29) + 0.3 * young
        bend = u(1.04, 1.53) * (1.0 - 0.75 * young)
        t = np.linspace(0.0, 1.0, 9)
        x = (np.sin(pitch) - np.sin(pitch - t * bend)) / bend * h
        y = (np.cos(pitch - t * bend) - np.cos(pitch)) / bend * h
        stem = (0.025 + x[:, None]) * forward + (y - 0.044)[:, None] * Y
        direction = unit(np.gradient(stem, axis=0))
        axis = np.cross(side, direction)
        twist = u(-0.8, 0.8) * t * t + u(-0.46, 0.46)
        across = side * np.cos(twist[:, None]) + axis * np.sin(twist[:, None])
        normal = np.cross(across, direction)
        v = np.array([-0.5, 0.0, 0.5])
        corners = stem[:, None] + h * 0.329 * (
            v[None, :, None] * across[:, None]
            + 0.25 * v[None, :, None] ** 2 * normal[:, None]
        )
        uv = np.dstack(np.meshgrid(v + 0.5, 1.0 - t))
        n = unit(
            normal[:, None] * 0.91
            + Y * 0.31
            - v[None, :, None] * across[:, None] * 0.93
        )
        tint = (0.44 + 0.56 * t[:, None]) * (
            np.array([0.72 + 0.27 * young, 0.83 + 0.21 * young, 0.73 + 0.18 * young])
            * u(0.71, 1.16)
        )
        m.put(
            corners, grid(3, len(t)), uv, np.repeat(tint, 3, axis=0), n.reshape(-1, 3)
        )
    m.save(str(root / "assets/models/woodland" / name))


if __name__ == "__main__":
    pinnae()
    fern("fan", 802)
    fern("tuft", 4192)
