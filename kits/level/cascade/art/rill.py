"""Make the two drops of the spring. Python 3, numpy, scipy, meshoptimizer and Pillow.

Run from this folder or the root of the engine. Only the authoring scripts
share helpers with level/coast. The models and textures are original.
"""

import sys
from math import cos, pi, sin, sqrt
from pathlib import Path

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter

base = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(base.parent / "coast/art"))
from forms import Mesh, grid, unit
from joints import contact, fractured
from land import ease, slab

models = base / "assets/models/rill"
texture = base / "assets/textures/rill"
for folder in (models, texture):
    folder.mkdir(exist_ok=True, parents=True)


def paint(p, soft, colors):
    # The open faces and joints collect moss at different rates. Rain soaks the
    # rubbly part of each ledge. Pack these masks and baked shelter like a terrain bank.
    x, y, z = p.T
    level = np.where(z < -1.38, 2.61, np.where(z < 0.88, 1.16, 0.0))
    flutter = 0.23 * np.sin(x * 7.93 + y * 2.79 + np.sin(z * 5.81)) + 0.13 * np.sin(
        x * 13 - y * 21 + z * 7.43
    )
    wet = 1.0 - ease(0.041, 0.31, y - level + 0.057 * np.cos(x * 7.72 + z * 3.8))
    moss = ease(
        0.09, 0.69, soft[:, 1] + flutter + 0.23 * np.sin(7.67 * x + 2.94 * z + 1.71 * y)
    ) * (1.0 - wet)
    air = np.clip(colors[:, 1] * 1.18 - 0.085, 0.105, 1.0)
    return np.column_stack([moss, wet, np.zeros(len(p)), air])


def save(m, name):
    (fractured(m, paint, 0.42) if name == "walls" else m).save(str(models / name))
    goals = {"bed": (2400, 0.028), "walls": (5100, 0.094), "shelf": (4000, 0.047)}
    if name not in goals:
        return
    # Use the actual triangles of the course, with stricter error underfoot.
    goal, limit = goals[name]
    contact(m, goal, limit).save(str(models / ("contact-" + name)))


def streaks():
    """A tile a second long. Soft longer streaks carry short threads and air pockets."""
    rng = np.random.default_rng(6791)
    size = (512, 256)

    def field(height, width):
        data = gaussian_filter(rng.normal(size=size), [height, width], mode="wrap")
        return data / data.std()

    long = field(35, 4.5)
    thread = field(14, 1.25)
    coarse = field(8, 0.5)
    fine = field(1.6, 0.48)
    air = np.maximum(0.0, 0.72 * long + 0.62 * thread + 0.43 * coarse + 0.21 * fine)
    foam = 0.50 + 0.51 * air / (0.9 + air) + 0.045 * fine
    color = np.array([0.8, 0.86, 0.87]) * (0.81 + 0.17 * foam[:, :, None])
    bubbles = 0.034 + 0.42 * thread + 0.33 * long + 0.23 * coarse + 0.37 * fine
    color = np.dstack([color, bubbles])
    dy, dx = np.gradient(0.39 * thread + 0.43 * long + 0.17 * coarse + 0.31 * fine)
    normal = 0.5 + 0.5 * unit(np.dstack([dx * 0.74, -dy, np.full(size, 0.65)]))
    for name, data in [("aerated", color), ("channels", normal)]:
        image = Image.fromarray(np.uint8(255 * np.clip(data, 0.0, 1.0)))
        image.save(texture / (name + ".webp"), lossless=True, method=6)


def drops():
    # A step is lip z, top y, destination y, x across the lip. Water
    # leaves at about 1.46 m/s. Most strikes are 0.7 m downstream.
    rng = np.random.default_rng(7241)
    for label, lip, high, low, x in [
        ("upper", -1.38, 2.61, 1.16, 0.37),
        ("lower", 0.88, 1.16, 0.0, -0.31),
    ]:
        spill, spray = Mesh(), Mesh()
        for i in range(82):
            main = i < 11
            across = (i - 5) * 0.136 if main else rng.uniform(-0.98, 0.97)
            width = rng.uniform(0.084, 0.145) if main else rng.uniform(0.004, 0.037)
            across += 0.145 * np.tanh(
                9 * (across - (0.14 if label == "lower" else -0.22))
            )
            speed = rng.uniform(1.3, 1.56) if main else rng.uniform(1.02, 1.89)
            down = rng.uniform(0.07, 0.23)
            end = (sqrt(down * down + 19.62 * (high - low + 0.004)) - down) / 9.81
            rows = 27 if main else 21
            cols = 7 if main else 3
            u, t = np.meshgrid(
                np.linspace(-0.5, 0.5, cols), np.linspace(-0.084, end, rows)
            )
            if not main:
                # Narrow free ends to a point. A cut off strip has a hard,
                # stationary edge even while every droplet is moving.
                s = (t + 0.084) / (end + 0.084)
                taper = 1.0 - 0.77 * ease(0.76, 1.0, s)
                if i % 4 == 0:
                    taper *= 0.052 + 0.948 * ease(0.0, 0.21, s) * ease(1.0, 0.75, s)
                u = u * taper
            birth = x + across + u * width
            phase = 7.51 * birth + 2.4 * i
            time = np.maximum(t, 0.0)
            spread = rng.uniform(-0.24, 0.24)
            # Break the leading edge of the smaller strands into uneven ribbons.
            if not main and i % 4 == 0:
                length = 1.0 - 0.61 * rng.random()
                start = 0.37 * end * rng.random()
                t = start + (t + 0.084) / (end + 0.084) * length * (end - start)
                time = t
            px = birth + time * (
                0.16 * across
                + u * width * 0.68
                + spread
                + 0.025 * np.sin(19.3 * time + phase)
                + 0.009 * np.cos(60.3 * time + phase)
            )
            py = high - time * (4.905 * time + down) + 0.009 * np.cos(24 * px)
            pz = (
                lip
                + speed * np.minimum(t, end)
                + 0.041 * np.sin(25 * birth)
                + 0.015 * np.cos(57 * birth + 31 * t)
            )
            pz += 0.018 * np.sin(40 * time + phase) * time
            p = np.stack([px, py, pz], axis=2)
            uv = np.stack(
                [0.5 + u * width * 2.47 + rng.uniform(-1.0, 1.0), t + rng.random()],
                axis=2,
            )
            a = 0.82 + 0.17 * ease(0.04, 0.32, t) + 0.05 * np.cos(36 * birth)
            rgb = a[..., None] * [0.94, 0.98, 1.0]
            rgb[:, :, 0] = ease(0.0, 0.28, t) * 0.84 + 0.06
            # The rows go down and towards the viewer. Give the film a reverse
            # side, so the same fall can be seen through the gap from behind.
            for reverse in (False, True):
                faces = grid(cols, rows)
                if not reverse:
                    faces = faces[:, ::-1]
                (spill if main else spray).put(p, faces, uv, rgb.reshape(-1, 3))
        save(spill, label)
        save(spray, label + "-threads")


def bed(x, z):
    # Slightly concave basins, with a narrow notch at each lip.
    side = np.abs(x - 0.18 * np.sin(z * 1.65))
    fair = 1.0 - ease(1.12, 1.95, side)
    front = -0.57 + 0.04 * np.sin(3 * z - x * 4) + 0.076 * np.sin(5.61 * x + 2 * z)
    middle = 1.16 - 0.37 + 0.037 * np.cos(5 * x + z)
    high = 2.61 - 0.32 + 0.044 * np.sin(4.3 * x - z)
    y = front + (middle - front) * ease(0.87, 0.53, z)
    y += (high - middle) * ease(-1.38, -1.74, z)
    # Two lips rise to the waterline, then turn into vertical ledges.
    for center, lip, level in [(0.37, -1.38, 2.61), (-0.31, 0.88, 1.16)]:
        crest = ease(lip - 0.66, lip - 0.08, z) * ease(lip + 0.09, lip - 0.015, z)
        y += (level - 0.041 - 0.033 * np.sin(8 * x + z) - y) * crest
    y += 0.13 * np.sin(x * 7.5 + z * 3.4) * (1.0 - fair)
    y += (1.08 + 0.29 * np.sin(1.83 * z - 0.27 * x)) * (1.0 - fair)
    # A curved gravel beach. Hide the end of the water below a slight
    # rise, then bury the end of the mesh in the surrounding terrain.
    y += (
        ease(3.57 + 0.29 * np.sin(3.4 * x + 0.46), 5.51, z) * 0.82
        - ease(5.41, 6.0, z) * 0.39
    )
    y += ease(-3.4, -4.85, z) * 0.83
    return y


def stone():
    rng = np.random.default_rng(27012)
    x = np.linspace(-3.8, 3.8, 86)
    z = np.linspace(-5.1, 6.0, 176)
    left, deep = np.meshgrid(x, z)
    left += rng.uniform(-0.026, 0.026, left.shape)
    deep += rng.uniform(-0.014, 0.014, left.shape)
    rock = Mesh()
    rock.put(np.dstack([left, bed(left, deep), deep]), grid(len(x), len(z))[:, ::-1])

    # The lip geometry overlaps the banks to hide the join at each step.
    from outcrop import Quarry

    flanks, dark, grit = Quarry(), Mesh(), Mesh()
    u = rng.uniform

    def block(mesh, x, y, z, r, h, d, n=164, t=0.09):
        if mesh is flanks:
            flanks.cut([x, y, z], [r, h, d], u(-0.34, 0.34), -0.132 + u(-t, t) * 0.44)
        else:
            slab(
                mesh,
                [x, y, z],
                [r, h, d],
                rng,
                n,
                u(-0.36, 0.32),
                u(-t, t),
                u(0.79, 1.05),
                u(0.08, 0.33),
            )

    for sign in (-1, 1):
        for row in (0, 1):
            for z in np.arange(-4.8, 5.0, 0.74 + row * 0.28):
                x = sign * u(1.71, 2.18) + sign * row * 1.04
                top = bed(x, z) + row * 0.31
                block(
                    flanks,
                    x,
                    top - 0.3,
                    z,
                    u(0.48, 0.91),
                    u(0.43, 1.1),
                    u(0.55, 1.16),
                    302,
                    0.23,
                )
        for i in range(62):
            z = u(-3.7, 4.8)
            x = sign * u(1.21, 1.87)
            r = u(0.09, 0.37)
            block(
                dark, x, bed(x, z) - r * 0.38, z, r * 1.32, r * 0.72, r * 1.46, 86, 0.27
            )
    for center, lip, level in [(0.37, -1.38, 2.61), (-0.31, 0.88, 1.16)]:
        for sign in (-1, 1):
            for j in range(3):
                x = center + sign * (1.21 + j * 0.27)
                block(
                    flanks,
                    x,
                    level + 0.09 * j,
                    lip - u(0.08, 0.35),
                    0.46,
                    0.44 + 0.19 * j,
                    0.51,
                    348,
                )
        for x in np.arange(-1.5, 1.62, 0.39):
            block(dark, x, level - u(0.278, 0.32), lip - 0.33, 0.34, 0.19, 0.29, 178)
        for y in np.arange(level - 0.35, level - 1.59, -0.33):
            for x in np.arange(-1.62, 1.88, 0.51):
                block(
                    dark,
                    x + u(-0.25, 0.21),
                    y + u(-0.06, 0.06),
                    lip + u(-0.25, -0.11),
                    u(0.39, 0.87),
                    u(0.17, 0.32),
                    u(0.26, 0.42),
                    186,
                    0.26,
                )
    # A notch at the source and the two banks recede in uneven beds.
    # Match the pitch of the fracture lines rather than balancing a pile of spheres.
    scarp = np.random.default_rng(62161)

    def ledge(x, y, z, w, h, d, tilt):
        spin = scarp.uniform(-0.3, 0.3)
        flanks.cut([x, y, z], [w, h, d], spin, tilt)

    for row, (level, width, shift, height) in enumerate(
        [
            (2.36, 1.86, 0.0, 1.22),
            (3.51, 1.55, -0.36, 0.58),
            (4.33, 1.21, 0.72, 0.67),
            (5.18, 1.5, -0.22, 0.58),
            (5.87, 1.33, 0.61, 0.44),
        ]
    ):
        for i in range(-2, 3):
            x = i * 1.92 + shift
            if row >= 2 and abs(x - 0.4) < 1.88:
                continue
            if row >= 3 and x > 1.9:
                continue
            z = -4.72 + scarp.uniform(-0.31, 0.17) - row * 0.099
            y = level - 0.15 * x + 0.137 * z + scarp.uniform(-0.115, 0.115)
            ledge(x, y, z, width, height, 1.03, -0.13)
    for sign in (-1, 1):
        for i in range(3):
            z = -3.58 + i * 1.39
            x = sign * scarp.uniform(2.78, 3.36)
            ledge(x, 1.88, z, 1.14, 1.52, 1.19, -sign * 0.09)
            ledge(x + 0.35 * sign, 3.26 - i * 0.29, z, 1.14, 0.71, 1.24, -0.16)
            for j in range(2):
                ledge(
                    x + sign * (0.51 + 0.23 * j),
                    3.92 - i * 0.51 + 0.52 * j,
                    z + 0.28,
                    1.13,
                    0.36,
                    1.39,
                    -0.16,
                )
        for z in [0.13, 1.86, 3.22, 4.36]:
            base = 0.93 - 0.097 * z
            ledge(3.01 * sign, base, z, 1.19, 0.78, 1.21, -0.13)
            ledge(3.23 * sign, base + 0.84, z, 1.12, 0.49, 1.51, -0.13)
    # The broken rim opens up to the sky at the source.
    for x in [-1.96, 2.17]:
        ledge(x, 2.6, -5.53, 1.32, 1.53, 1.12, -0.109)
    ledge(0.31, 1.96, -5.12, 1.63, 0.81, 1.01, -0.11)
    # Table-like outcrops extend into the water, especially in the outer bends.
    for sign in (-1, 1):
        for i in range(11):
            z = u(-3.4, 5.4)
            x = sign * u(1.69, 2.62)
            y = bed(x, z) - u(0.28, 0.54)
            for j in range(rng.integers(2, 6)):
                r = u(0.54, 1.11)
                h = u(0.17, 0.44)
                block(flanks, x, y, z, r, h, r * 1.08, 213, 0.16)
                y += h * 1.08
                x += sign * u(0.047, 0.29)
                z += u(-0.35, 0.34)
    # Edges are buried in the lip, so the top of the ledge can be seen
    # between ribbons from either direction.
    for lip, level in [(-1.38, 2.61), (0.88, 1.16)]:
        for i in range(26):
            x = u(-1.3, 1.29)
            block(
                dark,
                x,
                level - u(0.089, 0.133),
                lip + u(-0.14, -0.04),
                u(0.13, 0.31),
                u(0.065, 0.137),
                u(0.14, 0.22),
                62,
                0.14,
            )
    for x in np.arange(-2.5, 2.7, 0.58):
        # Leave the middle open to a walker. Keep the low toe stones at
        # both corners to break up the change of texture.
        z = u(5.49, 5.86)
        h = u(0.33, 0.86)
        if abs(x) < 1.15:
            block(flanks, x, -0.036, z, 0.31, h * 0.22, 0.32, 143, 0.25)
        else:
            block(flanks, x, 0.17, z, 0.59, h, 0.44, 143, 0.27)
    for i in range(970):
        z = u(-3.65, 5.3)
        x = u(-1.65, 1.65)
        r = 0.023 + 0.176 * rng.random() ** 4
        if min(abs(z + 1.38), abs(z - 0.88)) < 0.18:
            r *= 0.46
        block(
            grit,
            x,
            bed(x, z) + 0.008,
            z,
            r,
            0.61 * r,
            1.2 * r,
            14 if r < 0.08 else 36,
            0.4,
        )
    # Tuck the pool under a seam of rock. Keep a notch in the skyline.
    ledge(-0.52, 3.32, -5.32, 1.55, 0.76, 0.86, -0.12)
    ledge(0.42, 3.49, -5.91, 1.39, 0.94, 0.85, -0.1)
    ledge(1.13, 4.08, -5.95, 0.84, 0.58, 0.8, -0.13)
    ledge(-0.76, 3.83, -6.34, 1.29, 0.52, 0.69, -0.3)
    flanks = flanks.mesh()
    weather(rock, flanks, dark, grit)
    save(rock, "bed")
    save(flanks, "walls")
    save(dark, "shelf")
    save(grit, "shingle")
    fronds(flanks, dark)


def weather(*meshes):
    """Use a soft sky horizon. Deep cracks remain dark from the reverse side."""
    from scipy.ndimage import maximum_filter

    all_parts = [part for mesh in meshes for part in mesh.parts]
    vertices = np.vstack([part[0] for part in all_parts])
    open_sky = np.zeros(len(vertices))
    x, y, z = vertices.T
    for step in range(23):
        phi = 2.399963 * step
        lift = 0.1 + 0.89 * (step + 0.5) / 23.0
        up = sqrt(1.0 - lift * lift)
        across = x * cos(phi) - z * sin(phi)
        side = x * sin(phi) + z * cos(phi)
        rise = y * up - side * lift
        depth = y * lift + side * up
        a = np.floor((across - across.min()) * 21).astype(int)
        b = np.floor((rise - rise.min()) * 21).astype(int)
        atlas = np.full((a.max() + 1, b.max() + 1), -100.0)
        np.maximum.at(atlas, (a, b), depth)
        horizon = maximum_filter(atlas, size=4)[a, b]
        open_sky += ease(0.54, 0.11, horizon - depth) / 23.0
    water = np.where(z < -1.38, 2.61, np.where(z < 0.88, 1.16, 0.0))
    wet = 1.0 - ease(0.04, 0.35, y - water + 0.031 * np.sin(x * 11.0 - z * 8.1))
    amount = (0.52 + 0.61 * open_sky) * (1.0 - 0.11 * wet)
    offset = 0
    for mesh in meshes:
        for i, (p, f, uv, color, n) in enumerate(mesh.parts):
            shade = amount[offset : offset + len(p), None]
            rgb = (
                np.broadcast_to(color if color is not None else 1.0, (len(p), 3))
                * shade
            )
            mesh.parts[i] = (p, f, uv, rgb, n)
            offset += len(p)


def bristles(a, b, c, normal, water):
    """Dark fans of rushes root at exposed points on either side of the spill."""
    rng = np.random.default_rng(4925)
    u = rng.uniform
    at = (a + b + c) / 3
    x, y, z = at.T
    side = unit(normal)
    dry = y - water
    clumps = np.sin(3.8 * x + 2.97 * z) + 0.71 * np.cos(8.2 * x - 5.4 * z + 1.7 * y)
    weight = np.maximum(0.0, side[:, 1] - 0.04) * np.linalg.norm(normal, axis=1)
    weight *= (
        (np.abs(x) > 0.85)
        * (np.abs(x) < 2.79)
        * (dry > 0.024)
        * (dry < 2.53)
        * (z > -3.8)
        * (z < 5.1)
    )
    weight *= 0.013 + ease(-0.06, 1.02, clumps) ** 1.6
    ids = rng.choice(len(weight), 1291, p=weight / weight.sum())
    place = u(0.04, 1.0, (len(ids), 3))
    bary = place / place.sum(1, keepdims=True)
    roots = (
        np.einsum("ij,ijk->ik", bary, np.stack([a[ids], b[ids], c[ids]], axis=1))
        - 0.018 * side[ids]
    )
    sizes = (0.082 + 0.172 * rng.random(len(ids)) ** 1.37) * u(0.89, 1.22, len(ids))
    heights = np.repeat(sizes, 7) * u(0.74, 1.31, len(ids) * 7)
    angle = np.repeat(u(0.0, 2 * pi, len(ids)), 7) + np.arange(len(heights)) * 2.4
    along = np.column_stack([np.cos(angle), np.zeros_like(angle), np.sin(angle)])
    Y = np.array([0.0, 1.0, 0.0])
    across = np.cross(along, Y)
    up = unit(0.81 * Y + 0.51 * np.repeat(side[ids], 7, axis=0))
    spread = u(0.13, 1.11, len(heights))
    tilt = along * spread[:, None]
    root = np.repeat(roots, 7, axis=0) + along * (0.013 * spread[:, None])
    mid = root + heights[:, None] * (0.52 * up + 0.32 * tilt)
    end = root + heights[:, None] * (up * (1.0 - 0.44 * spread[:, None]) + tilt)
    width = (0.0012 + heights[:, None] * u(0.009, 0.021, (len(end), 1))) * across
    v = np.stack(
        [root - width, root + width, mid - 0.72 * width, mid + 0.72 * width, end],
        axis=1,
    )
    faces = (
        np.array([[0, 1, 2], [2, 1, 3], [2, 3, 4]])[None]
        + 5 * np.arange(len(end))[:, None, None]
    )
    hue = u(0.52, 0.96, (len(end), 1, 1))
    shade = (
        np.array(
            [
                [0, 0.138, 0.041],
                [0, 0.138, 0.041],
                [0.39, 0.52, 0.23],
                [0.39, 0.52, 0.23],
                [0.85, 0.91, 0.48],
            ]
        )
        * hue
    )
    shade[:, :, 0] = np.array([0, 0, 0.33, 0.33, 0.69]) * hue[:, :, 0]
    look = unit(0.75 * up - 0.29 * along + 0.24 * across)
    mesh = Mesh()
    mesh.put(v, faces, color=shade.reshape(-1, 3), n=np.repeat(look, 5, axis=0))
    save(mesh, "rush")


def fronds(*rocks):
    """Fold low-growing leaflets around the damp ledges. Every stem starts on a face."""
    rng = np.random.default_rng(619)
    u = rng.uniform
    Y = np.array([0.0, 1.0, 0.0])
    plain = Mesh()
    stems = Mesh()

    def arch(root, toward, reach, turn, high, droop):
        return lambda s: (
            root
            + toward * reach * (s * (0.4 + 0.6 * s))
            + turn * s * s
            + Y * high * s * (1.0 - s * droop)
        )

    triangles = []
    for rock in rocks:
        p = np.vstack([part[0] for part in rock.parts])
        f = np.concatenate([part[1] for part in rock.parts])
        triangles.extend(p[f])
    a, b, c = np.array(triangles).transpose(1, 0, 2)
    normal = np.cross(b - a, c - a)
    area = np.linalg.norm(normal, axis=1)
    at = (a + b + c) / 3
    x, y, z = at.T
    water = np.where(z < -1.38, 2.61, np.where(z < 0.88, 1.16, 0.0))
    bristles(a, b, c, normal, water)
    bill = 0.47 + 0.23 * np.sin(3 * x - 5 * z) + 0.29 * np.cos(x * 9 + z * 3)
    density = (area**0.93) * np.maximum(0.0, unit(normal)[:, 1] - 0.06) * bill
    density *= (
        ((np.abs(x) > 0.97) | (z < -4.18))
        * (np.abs(x) < 3.1)
        * (z < 5.21)
        * (z > -5.9)
        * (y > water + 0.036)
    )
    density = np.maximum(density, 0.0)
    order = rng.choice(len(density), 1000, replace=True, p=density / density.sum())
    # Skip points buried by the overhang of a larger rock.
    exposed = np.vstack([a, b, c])
    from scipy.spatial import cKDTree

    index_xz = cKDTree(exposed[:, [0, 2]])
    roots = []
    for index in order:
        root = at[index] - Y * 0.016
        above = index_xz.query_ball_point(root[[0, 2]], 0.094)
        if above and exposed[above, 1].max() > root[1] + 0.17:
            continue
        if any(np.linalg.norm(root - r) < 0.182 for r in roots):
            continue
        amount = u(0.72, 1.58)
        if abs(root[0]) < 1.39:
            amount *= 0.71
        roots.append(root)
        # Narrow new fronds still point up. The older stalks arch out over the bank.
        for j in range(rng.integers(4, 8)):
            angle = 2.4 * j + root[2] * 4.52
            toward = np.array([cos(angle), 0.0, sin(angle)])
            side = np.array([-toward[2], 0.0, toward[0]])
            turn = side * u(-0.128, 0.128)
            reach = u(0.19, 0.46) * amount
            high = u(0.37, 0.64) * amount
            droop = u(0.31, 0.78) if j % 4 else u(0.76, 1.3)
            line = arch(root, toward, reach, turn, high, droop)
            # A tapered stem and six pairs of leaflets, each catching light on both sides.
            steps = [0.0, 0.31, 0.6, 0.8, 1.0]
            stem_color = [0.32, 0.36, 0.13]
            stems.tube(
                [line(s) for s in steps],
                np.linspace(0.0035, 0.00085, len(steps)),
                3,
                stem_color,
            )
            for k in range(12):
                s = 0.21 + 0.062 * k
                start = line(s)
                axis = unit(line(s + 0.06) - start)
                wing = (1.0 if k % 2 else -1.0) * side
                size = (0.03 + 0.107 * sin(pi * s) ** 0.79) * amount
                end = (
                    start
                    + unit(wing * u(0.62, 1.2) + axis * 0.73 + Y * u(-0.37, 0.21))
                    * size
                )
                center = 0.47 * start + 0.53 * end + Y * size * 0.11
                span = unit(np.cross(end - start, unit(wing * 0.26 + Y))) * 0.256 * size
                color = np.array([0.94, 0.96, 0.75]) * (0.39 + 0.62 * s) * u(0.68, 1.26)
                n = unit(Y + wing * u(-0.55, 0.55) - 0.25 * toward)
                plain.put(
                    [
                        start - span,
                        start + span,
                        center - span,
                        center + span,
                        end - span,
                        end + span,
                    ],
                    [[0, 1, 2], [2, 1, 3], [2, 3, 4], [4, 3, 5]],
                    [[0, 1], [1, 1], [0, 0.5], [1, 0.5], [0, 0], [1, 0]],
                    color,
                    n,
                )
        if len(roots) == 164:
            break
    # Hang groups of young vines from damp overhangs. Their stems and
    # leaves share the same bend and shade, including on the back of the rock.
    wall = unit(normal)
    face = -np.sign(x) * wall[:, 0] + wall[:, 2] * 0.27
    possible = np.where(
        (face > 0.4)
        * (y > water + 0.35)
        * (np.abs(x) > 0.91)
        * (np.abs(x) < 2.1)
        * (z < 4.76)
        * (z > -4.2)
    )[0]
    anchors = []
    for i in rng.permutation(possible):
        start = at[i] - wall[i] * 0.018
        if any(np.linalg.norm(start - r) < 0.41 for r in anchors):
            continue
        anchors.append(start)
        for q in range(rng.integers(2, 5)):
            length = u(0.25, 0.96)
            scale = u(0.61, 1.27)
            count = max(4, int(22 * length))
            phase = u(-pi, pi)
            outward = unit(np.array([-np.sign(start[0]), 0.0, u(-1.0, 1.0)]))
            cross = np.cross(outward, Y)
            path = []
            for k, s in enumerate(np.linspace(0.0, 1.0, count)):
                reach = s * (0.095 + 0.031 * np.sin(9 * s + phase)) + 0.114 * (
                    1.0 - np.exp(-s * 11)
                )
                point = (
                    start
                    + reach * outward
                    + cross * s * (0.1 + 0.063 * np.cos(9 * s + phase))
                    - s * length * Y
                )
                path.append(point)
                if k == 0:
                    continue
                leaf = scale * u(0.045, 0.124) * (1.0 - 0.4 * s)
                wing = cross if k % 2 else -cross
                tip = point + leaf * (0.63 * wing + 0.41 * outward - u(0.15, 0.88) * Y)
                w = unit(np.cross(tip - point, outward)) * 0.37 * leaf
                n = unit(0.58 * outward + 0.48 * Y + 0.26 * wing)
                hue = u(0.51, 1.0) * (0.61 + 0.47 * s) * np.array([0.89, 1.0, 0.7])
                plain.put(
                    [point - w, point + w, tip - w, tip + w],
                    [[0, 1, 2], [2, 1, 3]],
                    [[0, 1], [1, 1], [0, 0], [1, 0]],
                    hue,
                    n,
                )
            stems.tube(path, np.linspace(0.0035, 0.00083, count), 3, [0.28, 0.27, 0.11])
        if len(anchors) >= 54:
            break
    save(plain, "brake")
    save(stems, "stalks")


if __name__ == "__main__":
    streaks()
    drops()
    stone()
