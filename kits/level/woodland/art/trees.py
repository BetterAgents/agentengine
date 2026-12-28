"""Woody growth from the base out, including exposed roots, taper and terminal sprays.

Run with numpy, scipy and the helpers in level/coast/art. Distances are
metres. Turn each tree as a whole and let the engine vary its height.
"""

import sys
from math import cos, pi, sin, tau
from pathlib import Path

import numpy as np

root = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(root.parent / "coast/art"))
from forms import Mesh, Y, Z, grid, unit

MODELS = root / "assets/models/woodland"
PREFABS = root / "assets/prefabs/woodland"
for folder in (MODELS, PREFABS):
    folder.mkdir(exist_ok=True, parents=True)


def out(angle):
    return np.array([sin(angle), 0.0, cos(angle)])


def trunk(mesh, points, radii, rng, sides, tint, twist=0.0, root=False):
    """Tapered curved stem. Texture follows its length, with the seam on the underside."""
    p = np.asarray(points)
    r = np.broadcast_to(radii, len(p)).reshape(-1, 1)
    direction = unit(np.gradient(p, axis=0))
    helper = Y if abs(direction[0, 1]) < 0.85 else Z
    right = []
    basis = helper
    for t in direction:
        basis = unit(basis - t * np.dot(basis, t))
        right.append(-basis)
    right = np.array(right)
    other = np.cross(direction, right)
    s = np.linspace(0.0, 1.0, len(p))[:, None]
    theta = np.linspace(0, tau, sides + 1)[None, :]
    phase = theta + twist * (s - 0.5)
    outward = (
        right[:, None, :] * np.cos(phase)[:, :, None]
        + other[:, None, :] * np.sin(phase)[:, :, None]
    )
    rough = 0.051 * np.cos(3 * theta + 5.3 * s) + 0.028 * np.sin(4.0 * theta - 9 * s)
    if sides >= 10:
        rough += 0.067 * np.sin(7 * theta + 2.7 * s) + 0.046 * np.sin(9 * theta + 3 * s)
    if root:
        rough += (0.27 * np.cos(6 * theta) + 0.114 * np.cos(9 * theta)) * np.exp(
            -s * 7.0
        )
    radius = r * (1.0 + rough)
    edge = p[:, None, :] + outward * radius[:, :, None]
    distance = np.r_[0.0, np.cumsum(np.linalg.norm(np.diff(p, axis=0), axis=1))]
    repeats = max(1, round(tau * max(radii) / 1.81))
    u, v = np.meshgrid(theta[0] / tau * repeats, -distance / 1.81)
    uv = np.dstack([u, v]) + rng.uniform(0.0, 1.0, size=2)
    if sides >= 10:
        # Smooth the UV seam but retain the flutes around the base.
        across = np.roll(edge[:, :-1], -1, axis=1) - np.roll(edge[:, :-1], 1, axis=1)
        slope = np.gradient(edge, axis=0)
        n = unit(np.cross(across, slope[:, :-1]))
        n = np.hstack([n, n[:, :1]])
    else:
        n = outward
    value = (0.8 + 0.18 * s + 0.43 * rough) * (
        0.63 + 0.37 * np.clip(edge[:, :, 1] * 1.32, 0.0, 1.0)
    )
    tone = (value[:, :, None] * tint).reshape(-1, 3)
    mesh.put(edge, grid(sides + 1, len(p)), uv, tone, n.reshape(-1, 3))


def foliage(shoots, rng):
    """Slightly arched leaves on a branch. Make separate normals for the crown,
    so the volume is visible through the individual leaves at a distance."""
    base, aim, size, light = zip(*shoots)
    a = np.array(base)
    n = len(a)
    u = rng.uniform
    vec = unit(np.array(aim))
    tangent = unit(np.cross(vec, Y))
    lift = unit(np.cross(tangent, vec))
    angle = rng.normal(0, 0.67, (n, 1))
    side = tangent * np.cos(angle) + lift * np.sin(angle)
    face = np.cross(side, vec)
    s = np.array([0, 0, 0.54, 0.54, 1.0, 1.0])
    t = np.array([-0.31, 0.31, -0.5, 0.5, -0.42, 0.42])
    size = np.array(size)[:, None, None]
    tip = vec[:, None, :] * s[None, :, None]
    cross = side[:, None, :] * t[None, :, None] * u(0.75, 1.17, (n, 1, 1))
    curve = face[:, None, :] * np.square(s)[None, :, None] * u(-0.29, 0.085, (n, 1, 1))
    p = a[:, None, :] + size * (tip + cross + curve)
    rad = unit(np.array(aim) * 0.77 + face * 0.59 + Y * 0.74)
    normal = unit(
        rad[:, None, :] + 1.04 * side[:, None, :] * t[None, :, None] + 0.54 * tip
    )
    tile = rng.integers(0, 2, (n, 1, 2))
    texel = 0.5 * (tile + np.stack([0.5 + t, 1.0 - s], axis=1)[None])
    faces = grid(2, 3)[None, :, :] + np.arange(n)[:, None, None] * 6
    # The cards face up on average. The shader lights their other side too.
    light = np.asarray(light)[:, None, None]
    hue = u([0.89, 0.90, 0.84], [1.15, 1.11, 1.16], (n, 1, 3))
    c = hue * light * (0.68 + 0.4 * s)[None, :, None]
    result = Mesh()
    result.put(p, faces, texel, c.reshape(-1, 3), normal.reshape(-1, 3))
    return result


def tree(name, seed, height, radius, drift, width, shape, first, fall=False):
    rng = np.random.default_rng(seed)
    u = rng.uniform
    wood, twigs = Mesh(), Mesh()
    sprays = []
    direction = out(u(-pi, pi))
    skew = out(u(-pi, pi))
    phase = u(-pi, pi)

    def axis(s):
        offset = drift * (s * 0.66 + s * s * 0.34)
        sweep = radius * (1.12 * sin(7.7 * s) + 0.69 * cos(13.4 * s) - 0.69)
        return (
            Y * (s * height)
            + direction * (offset + 0.26 * s * sin(17 * s))
            + skew * sweep
        )

    def girth(s):
        return radius * (
            1.17 * np.exp(-39.0 * max(s, 0.0)) + 0.033 + 1.06 * (1.0 - s) ** 0.92
        )

    bark = np.array([1.07, 1.0, 0.94])
    # Buttress, crown and a slight bend into the prevailing wind.
    levels = np.r_[
        -0.48 / height,
        0.0,
        0.14 / height,
        0.28 / height,
        np.linspace(0.43 / height, 1.0, 31),
    ]
    pitch = u(-0.89, 0.89)
    trunk(
        wood,
        [axis(t) for t in levels],
        [girth(t) for t in levels],
        rng,
        23,
        bark,
        pitch,
        True,
    )
    for i in range(10 if radius > 0.19 else 6):
        direction0 = out(i * 2.4 + u(-0.2, 0.21))
        side = np.cross(Y, direction0)
        reach = radius * u(2.46, 5.7)
        arc = u(-0.31, 0.35) * reach
        points = []
        steps = np.linspace(0.0, 1.0, 13)
        for s in steps:
            y = radius * (3.18 * (1.0 - s) ** 6 + 0.29 - 1.32 * s**1.7 - 1.54 * s**4)
            where = axis(y / height)
            at = (radius * 0.04 + s * reach) * direction0 + side * (
                arc * s * s + reach * 0.062 * sin(s * 7)
            )
            points.append(where + at)
        trunk(
            wood,
            points,
            [
                radius * (0.024 + 0.62 * (1.0 - s) ** 1.6) * min(0.15 + 5 * s, 1.0)
                for s in steps
            ],
            rng,
            9,
            bark,
            0.35,
        )

    def spray(start, along, lamp, size=1.0):
        sprays.append(
            (
                start,
                unit(along + rng.normal(0, 0.24, 3)),
                u(0.49, 0.91) * size,
                lamp * u(0.78, 1.26),
            )
        )

    def fork(start, radial, run, r, light, depth):
        across = np.cross(radial, Y)
        q = u(-0.56, 0.56)
        bow = u(-0.37, 0.03)
        slope = u(0.12, 0.67) + 0.23 * (depth == 2)

        def line(s):
            flat = radial * run * s * (1.0 - 0.12 * s)
            zig = across * run * (q * s * s + 0.06 * sin(2 * pi * s))
            return start + flat + zig + Y * run * s * (slope + bow * (1.0 - s))

        points = [line(s) for s in np.linspace(0.0, 1.0, 6)]
        main = wood if depth == 2 else twigs
        trunk(
            main, points, np.linspace(r, r * 0.14, 6), rng, 7 if depth == 2 else 4, bark
        )
        for j in range(1, 6):
            d = unit(points[j] - points[j - 1])
            s = 1 if j % 2 else -1
            direction = unit(radial * 0.47 + s * across * u(0.31, 1.0) + d * 0.36)
            direction[1] = 0
            direction = unit(direction)
            if depth == 2:
                point = points[j - 1] * 0.32 + points[j] * 0.68
                fork(
                    point,
                    direction,
                    run * u(0.28, 0.64) * (1.0 - 0.40 * j / 5),
                    r * u(0.21, 0.43),
                    light * (0.68 + 0.054 * j),
                    1,
                )
            else:
                spray(points[j - 1], direction + Y * u(-0.48, 0.67), light, shape)
                spray(points[j], d + Y * u(-0.4, 0.49), light, shape)
                if j > 2:
                    spray(
                        points[j],
                        -s * across + radial * 0.34 + Y * u(-0.88, 0.20),
                        light,
                        shape,
                    )

    for i in range(19):
        t = first + (0.976 - first) * ((i + u(-0.38, 0.42)) / 19)
        radial = out(phase + i * 2.4 + u(-0.28, 0.28))
        at = axis(t)
        reach = (
            width
            * u(0.61, 1.27)
            * (1.0 - 0.27 * (t - first))
            * (1.0 - 0.61 * max(0.0, (t - 0.77) / 0.23))
        )
        light = 0.62 + 0.39 * t
        fork(at, radial, reach, girth(t) * u(0.24, 0.46), light, 2)
    # The oldest branches have lost their foliage below the living canopy.
    # Keep long splinters on just one or two of them.
    for j in range(5):
        d = out(j * 2.4 + phase)
        s = u(0.15, max(0.18, first))
        at = axis(s)
        run = radius * u(1.4, 3.8)
        lift = u(-0.13, 0.62)
        if j > 1 or radius < 0.13:
            continue
        side = np.cross(Y, d)
        pts = [
            at,
            at + d * 0.79 * radius + Y * radius * 0.25,
            at + run * (d * 0.82 + Y * 0.35),
            at + run * (d + Y * lift + side * 0.12),
            at + run * (d * 1.32 + Y * (lift + 0.08) + side * 0.024),
        ]
        trunk(
            wood,
            pts,
            [radius * w for w in (0.18, 0.16, 0.09, 0.047, 0.006)],
            rng,
            7,
            bark,
        )
        if j == 0:
            trunk(
                twigs,
                [
                    pts[2],
                    pts[2] + (0.31 * side + Y * 0.63) * radius,
                    pts[2] + (0.95 * side + Y * 0.91) * radius,
                ],
                [radius * w for w in (0.062, 0.038, 0.004)],
                rng,
                5,
                bark,
            )
    wood.save(str(MODELS / name))
    twigs.save(str(MODELS / (name + "-twig")))
    foliage(sprays, rng).save(str(MODELS / (name + "-leaf")))
    radius = round(radius * 0.85, 3)
    (
        PREFABS / (name + ".toml")
    ).write_text(f"""# Set leaves.material.color on the part for a different season.
spawned = true
mesh.model.file = "models/woodland/{name}.glb"
material = "woodland/trunk"
collider = {{ shape.capsule = {{ radius = {radius}, height = 3.7 }}, offset = [0,1.52,0] }}
surface = "wood"

[parts.boughs]
mesh.model.file = "models/woodland/{name}-twig.glb"
material = "woodland/twig"

[parts.leaves]
mesh.model.file = "models/woodland/{name}-leaf.glb"
material = "woodland/{"gold" if fall else "crown"}"
sway = {{ amount = 0.21, speed = 0.86, toward = 112 }}
""")


if __name__ == "__main__":
    tree("oak", 16625, 13.6, 0.402, 1.56, 3.17, 1.08, 0.296)
    tree("beech", 7156, 16.4, 0.263, 2.23, 3.37, 1.23, 0.331)
    tree("alder", 18749, 9.15, 0.154, 1.68, 2.14, 0.84, 0.327)
    tree("copper", 91483, 11.74, 0.221, 2.56, 2.55, 0.92, 0.219, True)
    tree("hazel", 2611, 4.24, 0.092, 1.62, 1.28, 0.58, 0.21)
