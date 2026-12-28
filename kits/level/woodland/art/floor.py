"""Ledges and loose debris. Mottling is per vertex and the mats of moss grow on top.
Use the dependencies of level/coast and meshoptimizer for the solids."""

import sys
from math import cos, pi, sin
from pathlib import Path

import numpy as np

root = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(root.parent / "coast/art"))
from forms import Mesh, Y, grid
from joints import contact, fractured
from land import ease, slab

models = root / "assets/models/woodland"
prefabs = root / "assets/prefabs/woodland"
for folder in (models, prefabs):
    folder.mkdir(exist_ok=True, parents=True)


def weather(p, normal, tint):
    x, y, z = p.T
    rain = (
        0.21 * np.sin(4 * x - 3 * z + 2 * y)
        + 0.14 * np.sin(13 * x + 4 * z - 6 * y)
        + 0.12 * np.cos(12 * z - 7 * y)
    )
    moss = (
        0.89
        * ease(0.06, 0.92, normal[:, 1] + rain - 0.04)
        * (0.88 + 0.13 * np.cos(6 * x - 3.61 * z + y))
    )
    loam = 1.0 - ease(0.015, 0.185, y - 0.079 * np.sin(6.5 * x + 1.9 * z))
    patches = ease(
        -0.14,
        0.91,
        0.39 * np.sin(3 * z - 1.4 * y) + 0.44 * np.cos(4 * x + 3 * y) + rain,
    )
    shade = np.clip(tint[:, 1] * 1.08, 0.19, 1.0) * (0.82 + 0.18 * ease(-0.11, 0.21, y))
    return np.column_stack([moss * (1.0 - 0.63 * loam), loam, patches, shade])


def ledge(name, tall, seed):
    rng = np.random.default_rng(seed)
    u = rng.uniform
    m = Mesh()
    height = 0.88
    angle = u(-0.16, 0.16)
    if tall:
        # An uneven cap where a vertical seam meets the next bed.
        height = u(1.87, 2.51)
        for i in range(3):
            x, z = u(-0.37, 0.37), u(-0.31, 0.45)
            slab(
                m,
                [x, 0.38 * height, z],
                [u(0.66, 1.07), height * u(0.47, 0.66), u(0.46, 0.81)],
                rng,
                489,
                u(-0.3, 0.35),
                angle,
            )
        slab(m, [0.0, height - 0.19, 0.0], [1.035, 0.44, 0.865], rng, 397, angle, angle)
    else:
        slab(
            m,
            [0.0, 0.06, 0.0],
            [1.06, u(0.64, 0.96), 0.87],
            rng,
            531,
            u(-0.4, 0.37),
            angle,
        )
    for i in range(7):
        x, z = cos(i * 2.4), sin(i * 2.4)
        h = u(0.32, 0.61)
        slab(
            m,
            [x * 0.72, 0.01, z * 0.64],
            [u(0.31, 0.72), h, u(0.32, 0.64)],
            rng,
            157,
            u(-0.57, 0.57),
            angle,
        )
    contact(m, 340 if tall else 185, 0.081).save(str(models / (name + "-solid")))
    for i in range(25):
        a = u(-pi, pi)
        x, z = cos(a), sin(a)
        r = u(1.01, 1.46)
        w = u(0.065, 0.26)
        slab(
            m,
            [x * r, -0.078, z * r * 0.84],
            [w, w * u(0.8, 1.75), w * u(0.66, 1.16)],
            rng,
            29,
            a,
            angle,
        )
    fractured(m, weather, crease=0.77).save(str(models / name))
    (prefabs / (name + ".toml")).write_text(f"""spawned = true
mesh.model.file = "models/woodland/{name}.glb"
surface = "stone"
collider.shape.model.name = "models/woodland/{name}-solid.glb"
terrain_look.bank = {{ level = -8, vertex_paint = true }}
terrain_look.ground = {{ like = "natural-stone", size = 1.08, color = "#978d7e", roughness = 0.78, normal_strength = 1.3 }}
terrain_look.path = {{ like = "natural-moss", size = 0.58, color = "#797d39", normal_strength = 0.49 }}
terrain_look.shore = {{ like = "natural-stone", size = 0.57, color = "#393d28", normal_strength = 1.39 }}
terrain_look.cliff = {{ like = "natural-stone", size = 1.27, color = "#726e67", normal_strength = 1.2 }}
terrain_look.steep = [72,89]
terrain_look.peaks_from = 50
""")


def debris(name, seed):
    rng = np.random.default_rng(seed)
    u = rng.uniform
    m = Mesh()
    for i in range(12):
        x, z = u(-0.2, 0.21, 2)
        w = 0.068 if i == 0 else u(0.008, 0.039)
        depth = w * u(0.29, 0.71)
        slab(
            m,
            [x, -depth * 0.16, z],
            [w, depth, w * u(0.43, 0.89)],
            rng,
            22 if i == 0 else 10,
            u(-pi, pi),
            0.23,
            shade=u(0.67, 0.96),
        )
    m.save(str(models / name))


def leaves(name, seed):
    rng = np.random.default_rng(seed)
    u = rng.uniform
    m = Mesh()
    for i in range(13):
        angle = u(-pi, pi)
        size = u(0.058, 0.165)
        at = np.array([u(-0.19, 0.19), 0.002, u(-0.24, 0.2)])
        along = np.array([cos(angle), 0, sin(angle)])
        side = np.cross(along, Y)
        v, t = np.meshgrid(np.array([-0.5, 0.0, 0.5]), np.linspace(0.0, 1.0, 4))
        across = 0.7 * v * (0.72 + 0.28 * np.sin(t * pi))
        length = t - 0.34
        rise = (
            0.023
            + 0.046 * np.sin(3.0 * t)
            + 0.39 * v**2
            + 0.23 * length**2
            + u(-0.3, 0.21) * v * length
        )
        bend = at + size * (
            across[:, :, None] * side
            + length[:, :, None] * along
            + rise[:, :, None] * Y
        )
        tone = np.array([u(0.84, 1.0), u(0.68, 1.03), u(0.37, 0.86)])
        light = (1.12 - 0.16 * t + 0.05 * v - 0.08 * (v == 0)) * u(0.89, 1.15)
        m.put(
            bend,
            grid(3, 4),
            np.dstack([0.5 + across, 1.0 - t]),
            color=(tone * light[:, :, None]).reshape(-1, 3),
        )
    m.save(str(models / name))


if __name__ == "__main__":
    ledge("ledge", True, 2820)
    ledge("outcrop", False, 810)
    ledge("boulder", False, 2102)
    for i in range(3):
        debris(f"grit-{i}", 821 + i)
        leaves(f"litter-{i}", 174 + i)
