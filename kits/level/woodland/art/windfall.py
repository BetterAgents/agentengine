"""A snapped branch, its growth rings, shelf fungi and a clutch of honey caps.
Run beside trees.py. The pale end is at the origin, with the log along +X."""

import sys
from math import cos, sin, tau
from pathlib import Path

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "coast/art"))
from forms import Mesh, X, Y, Z, grid, unit
from joints import contact
from trees import MODELS, PREFABS, root, trunk


def grain():
    # Align the colour and shallow relief of the latewood rings with a split in the cut.
    texture = root / "assets/textures/woodland"
    texture.mkdir(exist_ok=True, parents=True)
    rng = np.random.default_rng(48442)
    x, y = np.meshgrid(np.linspace(-1, 1, 512), np.linspace(1, -1, 512))
    x = x + 0.043
    y = y - 0.106
    a = np.arctan2(x, y)
    r = np.hypot(x, y)
    noise = rng.normal(size=r.shape)
    broad = gaussian_filter(noise, 11) * 32
    wave = np.sin(a * 3.0 + 0.48) + np.sin(a * 11.0 - 1.06) * 0.16
    radial = r * (1.0 + 0.025 * wave + 0.027 * np.sin(a * 7.0 + 1.11)) + 0.012 * broad
    winter = np.sin(tau * (17.9 * radial + 0.3 * np.sin(36.0 * radial))) ** 2
    grain = winter**4 * 0.47 + winter * 0.6
    rays = gaussian_filter(rng.normal(0.0, 1.0, 1024), 1.0, mode="wrap")
    streak = rays[np.mod((a * 1024 / tau).astype(int), 1024)]
    crack = np.zeros_like(a)
    for v in rng.uniform(-np.pi, np.pi, 13):
        angle = v + 0.067 * np.sin(r * 6) + 0.014 * np.sin(r * 25 + v) + 0.011 * broad
        d = np.abs(np.sin((a - angle) * 0.5) * 2.0 * r)
        depth = np.clip((r - rng.uniform(0.31, 0.85)) * 15.0, 0.0, 1.0)
        crack += np.exp(-np.square(d / (0.0016 + depth * 0.0053))) * depth
    crack = np.clip(crack * 1.14, 0.0, 1.0)
    tone = 0.84 + 0.074 * broad + 0.082 * noise - 0.16 * grain + 0.08 * streak
    wood = np.clip((radial - 0.545) * 8.0, 0.0, 1.0)
    light = (
        (1.0 - crack * 0.86)
        * tone
        * (1.0 - 0.42 * np.clip((radial - 0.75) * 6.0, 0.0, 1.0))
    )
    pale = np.array([0.89, 0.72, 0.494])
    amber = np.array([0.746, 0.562, 0.38])
    color = (amber + (pale - amber) * wood[..., None]) * light[..., None]
    Image.fromarray(np.clip(255 * color, 0, 255).astype("uint8")).save(
        texture / "rings.webp", quality=94
    )
    v, u = np.gradient(gaussian_filter(tone - crack * 0.68, 0.48))
    slopes = unit(np.dstack([-u * 3.25, v * 3.25, np.ones_like(u)]))
    Image.fromarray(((slopes + 1.0) * 127.5).astype("uint8")).save(
        texture / "ring-grooves.jpg", quality=93
    )


def bole(mesh, ends, rng):
    length = 3.82
    sides = 64
    t, a = np.meshgrid(
        np.linspace(0.0, 1.0, 36), np.linspace(0.0, tau, sides + 1), indexing="ij"
    )
    jagged = rng.uniform(-0.016, 0.016, size=sides)
    jagged += np.sin(a[0, :-1] * 5.0) * 0.017
    jagged[11:19] += rng.uniform(-0.158, 0.017, 8)
    jagged[34:39] += rng.uniform(-0.059, 0.022, 5)
    jagged = np.r_[jagged, jagged[0]]
    x = t * length + jagged[None, :] * (1.0 - t) ** 6 + 0.11 * np.sin(a * 6.0) * t**4
    rise = 0.191 + 0.031 * np.sin(t * 4.6) - 0.102 * t
    radius = (0.29 - 0.148 * t + 0.018 * np.sin(t * 15.0)) * (
        1.0 + 0.041 * np.sin(a * 11 + t * 2) + 0.057 * np.cos(4 * a + t * 4.5)
    )
    y = rise + np.cos(a) * radius
    z = np.sin(a) * radius + 0.13 * np.sin(5.7 * t)
    p = np.dstack([x, y, z])
    uv = np.dstack([a / tau, -x / 1.82])
    hue = (0.89 + 0.083 * np.sin(13.0 * a)) * (
        0.53 + 0.47 * np.clip(y / 0.35, 0.0, 1.0)
    )
    tone = hue[..., None] * np.array([0.91, 0.92, 0.76])
    axis = unit(np.cross(np.gradient(p, axis=1), np.gradient(p, axis=0)))
    axis[:, 0] = axis[:, -1] = unit(axis[:, 0] + axis[:, -1])
    mesh.put(
        p, grid(sides + 1, len(p)), uv, color=tone.reshape(-1, 3), n=axis.reshape(-1, 3)
    )
    for end in [0, -1]:
        sign = 1 if end == 0 else -1
        rim = p[end]
        centre = np.array(
            [
                length * t[end, 0] + 0.014 * sign,
                rise[end, 0],
                0.13 * sin(5.7 * t[end, 0]),
            ]
        )
        q = np.array(
            [
                0.002,
                0.09,
                0.18,
                0.27,
                0.4,
                0.57,
                0.72,
                0.83,
                0.88,
                0.935,
                0.957,
                0.986,
                1.0,
            ]
        )[:, None]
        points = centre + (rim - centre) * q[..., None]
        points[..., 0] = centre[0] + (rim[:, 0] - centre[0]) * q**7
        points[..., 0] += 0.0043 * np.sin(31.0 * q) * q * (1.0 - q) + 0.008 * np.cos(
            a[0] + 0.74
        ) * q * (1.0 - q)
        face = grid(sides + 1, len(q))
        uv = 0.5 + (points - centre)[:, :, [2, 1]] * [1.49, -1.49]
        light = np.interp(
            q, [0, 0.64, 0.925, 0.94, 0.99, 1.0], [0.91, 0.88, 0.82, 0.29, 0.36, 0.23]
        )
        tone = light[..., None] * (1.0 - np.maximum(0.0, 0.29 - y[end][None, :, None]))
        ends.put(
            points,
            face if end == 0 else face[:, ::-1],
            uv,
            color=np.repeat(tone, 3, axis=2).reshape(-1, 3),
        )
    for x, y, z, axis, r in [
        (0.843, 0.28, 0.15, [0.18, 0.45, 0.23], 0.098),
        (1.78, 0.24, 0.15, [0.34, 0.36, -0.46], 0.069),
        (2.04, 0.22, -0.05, [-0.16, 0.49, 0.08], 0.092),
        (2.36, 0.18, -0.11, [0.24, 0.14, 0.35], 0.06),
        (2.70, 0.13, -0.15, [0.48, 0.11, -0.58], 0.12),
    ]:
        at = np.array([x, y, z])
        v = at + np.linspace(0.0, 1.0, 6)[:, None] * np.array(axis)
        v[1:-1] += rng.normal(0.0, 0.018, (4, 3))
        trunk(
            mesh,
            v,
            r * np.array([1.33, 1.15, 0.94, 0.73, 0.68, 0.59]),
            rng,
            11,
            np.array([0.8, 0.73, 0.59]),
        )
        # Stop the snapped twigs with splintered heartwood.
        edge = mesh.parts[-1][0][-12:]
        centre = np.mean(edge[:-1], axis=0)
        ring = np.linspace(0, tau, 12)
        uv = np.column_stack([np.sin(ring), np.cos(ring)]) * 0.35 + 0.5
        v = np.vstack((centre, edge))
        f = [[0, i + 1, i + 2] for i in range(11)]
        if np.cross(v[1] - v[0], v[2] - v[0]) @ np.array(axis) < 0:
            f = np.asarray(f)[:, ::-1]
        ends.put(v, f, np.vstack(([0.5, 0.5], uv)), color=np.array([0.61, 0.53, 0.41]))


def caps(base, mesh, rng, count):
    """A clutch of mushrooms sprouting from one buried root."""
    u = rng.uniform
    angle = np.linspace(0, tau, 21)
    outside = np.column_stack([np.cos(angle), angle * 0.0, -np.sin(angle)])

    def grow(i):
        turn = i * 2.39996 + u(-0.21, 0.21)
        d = 0.038 * np.sqrt(i)
        lean = X * cos(turn) + Z * sin(turn)
        origin = base + lean * d
        f = u(0.71, 1.09) * (1.0 - 0.039 * i)
        wide = u(0.71, 1.12)
        h = u(0.689, 1.34)
        shade = u(0.72, 1.0)
        phase = u(0.0, tau)
        shift = lean * u(0.006, 0.032)

        def band(radius, rise, tone):
            distortion = 0.049 * np.sin(4.0 * angle + 0.67 * phase) + 0.04 * np.sin(
                7.0 * angle + phase
            )
            bend = outside * ((1.0 + distortion) * wide * radius)[:, None]
            bend[:, 1] = radius * (
                0.061 * np.sin(2.0 * angle + phase) + 0.13 * np.cos(angle - phase)
            )
            pos = origin + f * (
                bend + Y * (rise * h) + shift * min(1.0, max(0.0, rise / 0.115)) ** 1.7
            )
            value = 0.92 + 0.08 * np.cos(9.0 * angle + phase)
            return pos, (value * shade)[:, None] * np.array(tone)

        stem = [
            (0.019, -0.061, [0.19, 0.084, 0.031]),
            (0.014, 0.02, [0.46, 0.29, 0.123]),
            (0.008, 0.072, [0.67, 0.51, 0.29]),
            (0.008, 0.108, [0.71, 0.54, 0.35]),
            (0.011, 0.122, [0.28, 0.138, 0.056]),
        ]
        cap = [
            (0.001, 0.123, [0.18, 0.082, 0.021]),
            (0.012, 0.128, [0.35, 0.17, 0.083]),
            (0.029, 0.122, [0.73, 0.52, 0.32]),
            (0.043, 0.114, [0.85, 0.73, 0.57]),
            (0.047, 0.115, [0.92, 0.62, 0.21]),
            (0.046, 0.121, [0.83, 0.42, 0.065]),
            (0.036, 0.132, [0.73, 0.271, 0.033]),
            (0.019, 0.141, [0.52, 0.167, 0.029]),
            (0.008, 0.142, [0.38, 0.121, 0.028]),
            (0.0001, 0.141, [0.389, 0.147, 0.042]),
        ]
        for outline in (stem, cap):
            v, tint = zip(*(band(*row) for row in outline))
            mesh.put(np.vstack(v), grid(len(angle), len(v)), color=np.vstack(tint))

    for i in range(count):
        grow(i)


def shelves(mesh, rng):
    """Several rows of hard brackets. The outside edge is the newest band."""
    for i in range(24):
        x = rng.uniform(0.026, 0.53) if i < 12 else rng.uniform(1.48, 1.89)
        t = x / 3.82
        z = 0.13 * sin(t * 5.7)
        y = 0.191 + 0.031 * sin(t * 4.6) - 0.102 * t
        angle = rng.uniform(0.44, 1.54)
        radius = (0.29 - 0.148 * t + 0.018 * sin(t * 15.0)) * 0.89
        base = np.array([x, y + radius * cos(angle), z + radius * sin(angle)])
        size = rng.uniform(0.092, 0.168)
        theta = np.linspace(-1.59, 1.59, 18)
        r = np.array(
            [0.01, 0.38, 0.72, 0.97, 1.0, 0.95, 0.83, 0.71, 0.6, 0.38, 0.1, 0.0]
        )[:, None]
        heights = np.array(
            [
                -0.2,
                -0.11,
                0.016,
                0.063,
                0.092,
                0.137,
                0.122,
                0.146,
                0.166,
                0.161,
                0.155,
                0.131,
            ]
        )[:, None]
        phase = rng.uniform(-0.29, 0.34)
        outward = r * (
            0.88 + 0.062 * np.sin(theta * 8.0) + 0.041 * np.cos(theta * 4.0 - phase)
        )
        place = np.dstack(
            [
                r * np.sin(theta + phase),
                heights
                + 0.057 * r * np.sin(theta * 2.0 - phase)
                + 0.018 * r * np.cos(theta * 7.0),
                outward * np.cos(theta + phase),
            ]
        )
        tone = np.array(
            [
                [0.31, 0.13, 0.064],
                [0.5, 0.3, 0.17],
                [0.59, 0.4, 0.25],
                [0.87, 0.62, 0.44],
                [0.93, 0.78, 0.54],
                [0.79, 0.58, 0.31],
                [0.34, 0.12, 0.035],
                [0.26, 0.076, 0.023],
                [0.64, 0.34, 0.12],
                [0.33, 0.067, 0.015],
                [0.26, 0.088, 0.039],
                [0.18, 0.021, 0.012],
            ]
        )
        light = 0.73 + 0.13 * np.sin(4.0 * theta + phase)
        colors = tone[:, None, :] * light[None, :, None]
        mesh.put(
            base + size * place, grid(len(theta), len(r)), color=colors.reshape(-1, 3)
        )


def build():
    rng = np.random.default_rng(4126)
    tree, ends, brackets = Mesh(), Mesh(), Mesh()
    bole(tree, ends, rng)
    shelves(brackets, rng)
    caps(np.array([0.74, 0.349, 0.28]), brackets, rng, 8)
    tree.save(str(MODELS / "windfall"))
    ends.save(str(MODELS / "rings"))
    brackets.save(str(MODELS / "brackets"))
    solid = Mesh()
    for surface in (tree, ends):
        v = np.vstack([part[0] for part in surface.parts])
        indices = np.concatenate([part[1] for part in surface.parts])
        solid.put(v, indices)
    contact(solid, 520, 0.022).save(str(MODELS / "windfall-solid"))
    clutch = Mesh()
    caps(np.zeros(3), clutch, rng, 9)
    caps(np.array([-0.14, 0.0, -0.29]), clutch, rng, 4)
    clutch.save(str(MODELS / "honey"))
    (
        PREFABS / "windfall.toml"
    ).write_text("""# The broad broken end is at the origin, the shallower end 3.82 m along +X.
spawned = true
surface = "wood"
mesh.model.file = "models/woodland/windfall.glb"
collider.shape.model.name = "models/woodland/windfall-solid.glb"
material = { like = "woodland/trunk", color = "#b8a898", wet = 0.13, over = { like = "natural-moss", by = "up", amount = 0.327, color = "#949946", roughness = 0.93 } }

[parts.ends]
mesh.model.file = "models/woodland/rings.glb"
material = { texture = "textures/woodland/rings.webp", normal = "textures/woodland/ring-grooves.jpg", normal_strength = 0.91, roughness = 0.91 }

[parts.brackets]
mesh.model.file = "models/woodland/brackets.glb"
material = { roughness = 0.71 }

# Move the bare patch with the log so stems never grow out of its broken end.
[parts.footprint]
at = [1.57, 0, 0]
clearing = { size = [3.96, 0.67], soft = 0.13 }
""")
    grain()


if __name__ == "__main__":
    build()
