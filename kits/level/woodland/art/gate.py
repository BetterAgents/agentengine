"""Stone blocks dressed to a curve with chips on the arrises. A walker fits
through the centre from either side. The floor stays with the terrain."""

import sys
from math import cos, pi, sin
from pathlib import Path

import numpy as np

root = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(root.parent / "coast/art"))
from forms import Mesh, X, Y, Z, grid, unit
from joints import contact, fractured
from land import ease
from trees import MODELS, foliage


class Arch:
    def __init__(self):
        self.rng = np.random.default_rng(473)
        self.blocks = Mesh()
        self.brass = Mesh()
        self.vines = Mesh()
        self.tips = []
        self.rise = 2.10
        self.span = 1.72
        self.body = 0.765

    def block(
        self, at, dims, curve=False, weather=1.0, tilt=0.0, stone=0.0, worn=0.029
    ):
        """Round off the corners of one stone. Lay the faces out in local
        metres so the same cuts can be used along the radius of the arch."""
        u = self.rng.uniform
        half = np.array(dims) * 0.5
        bevel = min(worn * u(0.81, 1.48), min(half) * 0.79)
        inner = half - bevel
        axes = []
        for h in inner:
            count = int(np.clip(h * 10.0 + 1.0, 2, 7))
            axes.append(np.r_[-h - bevel, np.linspace(-h, h, count), h + bevel])
        phase = u(0, 6.28, 4)
        shade = u(0.88, 1.07)
        shift = u(-0.0039, 0.0039, 3)
        ox, oy, oz = at
        for axis in range(3):
            i = (axis + 1) % 3
            j = (axis + 2) % 3
            s, t = np.meshgrid(axes[i], axes[j])
            face = grid(s.shape[1], s.shape[0])
            for sign in (-1, 1):
                raw = np.zeros((s.size, 3))
                raw[:, i], raw[:, j] = s.ravel(), t.ravel()
                raw[:, axis] = sign * half[axis]
                support = np.clip(raw, -inner, inner)
                edge = unit(raw - support)
                x, y, z = raw.T
                face_loss = 0.71 + 0.09 * np.sin(5.0 * x + 7.1 * y + 9.2 * z + phase[0])
                chips = np.sin(38.0 * x + 21.8 * y - 33.0 * z + phase[2]) * 0.063
                chips += 0.36 * ease(
                    0.67, 0.912, np.cos(x * 9.0 - y * 14.0 - z * 23.0 + phase[3])
                )
                # Occasional missing wedges. The calculation is shared on both sides of an edge.
                distance = np.abs(raw) / half
                corner = np.sort(distance, axis=1)[:, 1]
                divide = face_loss - chips * weather * corner**2
                p = support + edge * bevel * divide[:, None] + shift
                p[:, 1] += p[:, 0] * tilt
                p[:, 2] += p[:, 0] * 0.017
                occlusion = (
                    (1.0 - 0.29 * ease(0.77, 1.0, corner))
                    * (1.0 - 0.23 * chips)
                    * shade
                )
                hue = np.column_stack(
                    [
                        u(0.0, 0.04, size=len(p)) + stone,
                        occlusion,
                        0.5 + 0.45 * raw[:, 1] / half[1],
                    ]
                )
                if curve:
                    a = ox + p[:, 0] / oy
                    radius = oy + p[:, 1]
                    p[:, 0] = radius * np.sin(a)
                    p[:, 1] = self.rise + radius * np.cos(a)
                    p[:, 2] += oz
                else:
                    p += at
                self.blocks.put(p, face if sign > 0 else face[:, ::-1], color=hue)

    def frame(self):
        u = self.rng.uniform
        inner = self.span
        beam = self.body
        for sign in (-1, 1):
            x = sign * (inner + beam * 0.5)
            base = -0.36
            for size, h, worn in [
                (1.18, 0.56, 0.056),
                (1.04, 0.116, 0.029),
                (0.965, 0.215, 0.025),
                (0.89, 0.474, 0.038),
                (0.89, 0.436, 0.047),
                (0.92, 0.364, 0.031),
                (1.0, 0.067, 0.019),
                (1.13, 0.123, 0.026),
                (1.22, 0.119, 0.041),
            ]:
                self.block(
                    [x, base + h / 2, 0.0],
                    [size, h + 0.019, 1.043 * size],
                    tilt=0.004 * sign,
                    worn=worn,
                )
                base += h
            # Deep pilaster on each jamb under the impost.
            for side in (-1, 1):
                for start, end in ((0.41, 1.01), (1.01, 1.67)):
                    self.block(
                        [x, (start + end) / 2, side * 0.467],
                        [0.48, end - start, 0.104],
                        worn=0.021,
                    )
                self.block([x, 1.726, side * 0.48], [0.68, 0.116, 0.143], worn=0.022)
                self.block([x, 0.397, side * 0.47], [0.68, 0.148, 0.157], worn=0.022)
            for i in range(2 if sign < 0 else 4):
                xx = x + sign * (1.0 + 0.032 * i)
                h = u(0.35, 0.473)
                self.block(
                    [xx, -0.09 + 0.386 * i, u(-0.17, 0.143)],
                    [u(1.05, 1.27), h, 1.03],
                    tilt=0.036 * sign,
                )
            for i in range(8):
                x0 = x + sign * u(0.18, 1.94)
                self.block(
                    [x0, u(-0.25, 0.18), u(0.49, 1.65)],
                    [u(0.43, 1.17), u(0.36, 0.67), u(0.35, 0.8)],
                    tilt=u(-0.31, 0.21),
                    worn=0.093,
                )
        # Radiating beds. The central stone bridges a slot in the moulding.
        for index in range(-8, 9):
            a = pi * index / 17
            key = index == 0
            for inner_r, outer_r, depth in [
                (inner, inner + 0.147, 1.11),
                (inner + 0.147, inner + beam - 0.09, 0.95),
                (inner + beam - 0.09, inner + beam + 0.084, 1.07),
                (inner + beam + 0.085, inner + beam + 0.169, 1.14),
            ]:
                if key:
                    continue
                r = 0.5 * (inner_r + outer_r)
                thickness = outer_r - inner_r
                z = u(-0.029, 0.029)
                self.block(
                    [a, r, z],
                    [pi * r / 17 + 0.016, thickness + 0.014, depth + u(-0.008, 0.014)],
                    True,
                    tilt=u(-0.017, 0.017),
                    worn=0.031 if thickness > 0.17 else 0.019,
                )
            if key:
                self.block(
                    [0.0, inner + 0.465, 0],
                    [0.42, 1.058, 1.22],
                    True,
                    worn=0.028,
                    stone=0.55,
                )
        self.medallion()
        self.mortar()

    def mortar(self):
        # Keep the darkness in the joints even with the setting sun behind them.
        # Recess the bedding from the finished face by about 6 cm.
        depth = 0.387
        inside = self.span + 0.083
        outside = self.span + self.body - 0.025
        for sign in (-1.0, 1.0):
            self.block(
                [sign * 0.5 * (inside + outside), 0.858, 0.0],
                [outside - inside, 2.47, 2.0 * depth],
                worn=0.01,
            )
        for side in (-1.0, 1.0):
            a = np.linspace(-pi / 2, pi / 2, 73)
            r = np.linspace(inside, outside, 3)
            a, r = np.meshgrid(a, r)
            p = np.dstack(
                [
                    np.sin(a) * r,
                    self.rise + np.cos(a) * r,
                    np.full(a.shape, side * depth),
                ]
            )
            f = grid(a.shape[1], a.shape[0])
            shade = np.broadcast_to(np.array([0.1, 0.37, 0.33]), (a.size, 3))
            self.blocks.put(p, f if side > 0 else f[:, ::-1], color=shade)
        for radius in (inside, outside):
            a, z = np.meshgrid(np.linspace(-pi / 2, pi / 2, 73), [-depth, depth])
            p = np.dstack([np.sin(a) * radius, self.rise + np.cos(a) * radius, z])
            f = grid(a.shape[1], a.shape[0])
            self.blocks.put(
                p,
                f if radius == inside else f[:, ::-1],
                color=np.broadcast_to([0.08, 0.33, 0.46], (a.size, 3)),
            )

    def medallion(self):
        # Keep the spindle at the local origin. The prefab sets the height.
        def point(angle, r, z):
            return [r * sin(angle), r * cos(angle), z]

        for side in (-1, 1):
            for r, w in ((0.37, 0.024), (0.312, 0.015), (0.145, 0.028), (0.109, 0.021)):
                arc = np.linspace(0.0, 2 * pi, 48)
                self.brass.tube(
                    [point(a, r, side * (0.621 - 0.15 * r)) for a in arc],
                    w,
                    steps=8,
                    color=[0.76, 0.82, 0.69],
                )
            for i in range(16):
                a = i * 2 * pi / 16
                self.brass.beam(
                    point(a, 0.15, side * 0.613),
                    point(a, 0.318, side * 0.588),
                    0.018 if i % 2 else 0.036,
                    height=0.044,
                    up=Z,
                    color=[0.94, 0.96, 0.92],
                    cut=0.005,
                )

            for j in (-1, 1):
                self.brass.beam(
                    point(0.7 * j, 0.16, side * 0.643),
                    point(0, 0.415, side * 0.637),
                    0.036,
                    height=0.048,
                    up=Z,
                    color=[0.98, 0.89, 0.61],
                    cut=0.007,
                )
            self.brass.beam(
                point(pi, 0.15, side * 0.643),
                point(0, 0.4, side * 0.637),
                0.064,
                height=0.051,
                up=Z,
                color=[0.98, 0.87, 0.54],
                cut=0.008,
            )

    def creepers(self):
        # Foreshortened side branches and small tangles keep the leaf bases attached.
        u = self.rng.uniform
        for side in (-1, 1):
            for i in range(77):
                angle = u(-1.58, 1.48)
                if -0.23 < angle < 0.31:
                    continue
                if u(0.0, 1.0) < 0.29 + 0.21 * sin(angle * 7.0):
                    continue
                r = self.span + self.body + 0.155
                at = np.array(
                    [r * sin(angle), self.rise + r * cos(angle), 0.546 * side]
                )
                length = u(0.33, 1.41) * (1.26 - 0.67 * sin(5 * angle))
                seed = u(-pi, pi)
                k = np.linspace(0.0, 1.0, 13)
                drift = (
                    0.258 * u(-1.0, 1.0) * k
                    + 0.056 * np.sin(9 * k + seed)
                    - 0.054 * sin(seed)
                )
                fall = 0.161 * np.sin(pi * k) ** 0.72 + 0.062 * np.sin(20 * k + seed)
                p = (
                    at
                    + drift[:, None] * X
                    - k[:, None] * length * Y
                    + fall[:, None] * Z * side
                )
                self.vines.tube(
                    p, np.linspace(0.021, 0.003, len(p)), 6, color=[0.72, 0.68, 0.55]
                )
                for j in range(11):
                    base = p[j]
                    d = u(-1.0, 1.0) * X + u(-0.96, 0.41) * Y + side * u(0.01, 0.76) * Z
                    self.tips.append(
                        (
                            base,
                            unit(d),
                            u(0.19, 0.46) * (1.09 - 0.41 * k[j]),
                            u(0.51, 1.08),
                        )
                    )
                for j in range(3):
                    d = (
                        (0.52 + u(-0.39, 0.32)) * Y
                        + u(-1.0, 1.0) * X
                        + side * u(-0.34, 0.36) * Z
                    )
                    self.tips.append((at, unit(d), u(0.25, 0.49), u(0.66, 1.09)))

    def weather(self, p, normal, tint):
        x, y, z = p.T
        run = (
            0.41 * np.sin(4 * x - 0.312 * y + np.sin(x * 1.21))
            + 0.17 * np.sin(13.91 * x + 3 * z + 0.238 * y)
            + 0.34 * np.sin(14.0 * x + 1.5 * z + 1.23 * y)
        )
        stain = 1.0 - ease(0.01, 0.81, y + 0.17 * run)
        lichen = ease(
            0.21,
            0.98,
            0.43 * run
            + normal[:, 1]
            + 0.108 * np.sin(z * 2.41 + y * 2.1)
            + 0.69 * stain,
        )
        water = ease(
            0.13,
            0.93,
            0.81 * run + 0.41 * stain + 0.14 * np.cos(3.7 * x + 0.79 * y - 1.4 * z),
        )
        carving = np.clip(tint[:, 0], 0.0, 1.0)
        inside = ease(1.51, 2.1, np.abs(x) + np.maximum(0.0, y - self.rise))
        open_face = np.maximum(normal[:, 1], 0.57 + 0.43 * ease(0.14, 0.46, np.abs(z)))
        shade = (
            tint[:, 1]
            * (0.9 + 0.1 * tint[:, 2])
            * (0.91 + 0.09 * inside)
            * (0.94 - 0.26 * stain)
            * open_face
        )
        return np.column_stack([lichen, water, carving, shade])

    def save(self):
        self.frame()
        self.creepers()
        fractured(self.blocks, self.weather).save(str(MODELS / "gate"))
        contact(self.blocks, 1500, 0.059).save(str(MODELS / "gate-solid"))
        self.vines.save(str(MODELS / "vine"))
        self.brass.save(str(MODELS / "bronze"))
        foliage(self.tips, self.rng).save(str(MODELS / "ivy"))


if __name__ == "__main__":
    Arch().save()
