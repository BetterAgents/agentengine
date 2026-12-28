"""Make exposed rock from the union of beds. Units are metres."""

import numpy as np
from forms import Mesh
from joints import contact


def surface(field):
    """Surface nets. One vertex per crossing cell, one quad per crossing edge."""
    inside = field < 0

    def diff(axis):
        return np.nonzero(np.diff(inside, axis=axis))

    offsets = np.array([field.shape[1] * field.shape[2], field.shape[2], 1])
    corners = []
    samples = []
    reverse = []
    for axis in range(3):
        xyz = np.stack(diff(axis), axis=-1)
        base = xyz @ offsets
        span, step, rise = np.roll(offsets, -axis)
        a = field.ravel()[base]
        b = field.ravel()[base + span]
        p = xyz.astype(np.float32)
        p[:, axis] += a / (a - b)
        samples.append(p)
        corners.append(base[:, None] - np.array([step + rise, rise, 0, step]))
        reverse.append(a > 0)
    cell, face, n = np.unique(
        np.vstack(corners).ravel(), return_inverse=True, return_counts=True
    )
    quads = face.reshape(-1, 4)
    points = np.zeros((len(cell), 3), np.float32)
    p = np.vstack(samples)
    for edge in quads.T:
        np.add.at(points, edge, p)
    points /= n[:, None]
    flip = np.concatenate(reverse)
    quads[flip] = quads[flip, ::-1]
    a, b, c, d = points[quads].transpose(1, 0, 2)
    short = ((b - d) ** 2).sum(1) < ((a - c) ** 2).sum(1)
    quads[short] = np.roll(quads[short], 1, axis=1)
    return points, quads[:, [0, 1, 2, 2, 3, 0]].reshape(-1, 3)


class Quarry:
    """Broad cuts in a common formation, broken by narrower perpendicular joints."""

    def __init__(self, pitch=0.046):
        self.pitch = pitch
        self.offset = np.array([-6.95, -2.4, -7.72])
        self.grid = np.full(
            np.ceil(np.array([13.9, 10.84, 14.98]) / pitch).astype(int), 10, np.float32
        )
        self.axes = [
            start + np.arange(n, dtype=np.float32) * pitch
            for n, start in zip(self.grid.shape, self.offset)
        ]
        self.rng = np.random.default_rng(7921)

    def cut(self, center, radii, yaw=0.0, tilt=-0.13):
        u = self.rng.uniform
        size = np.array(radii)
        w, h, d = size
        margin = (
            np.array([w + abs(yaw) * d, h + 0.23 * w + 0.11 * d, d + abs(yaw) * w])
            + 0.21
        )
        blocks = tuple(
            slice(max(1, a.searchsorted(c - m)), min(len(a) - 1, a.searchsorted(c + m)))
            for a, c, m in zip(self.axes, center, margin)
        )
        dx, y, dz = [
            (a[s] - c).reshape(tuple(-1 if i == k else 1 for i in range(3)))
            for k, (a, s, c) in enumerate(zip(self.axes, blocks, center))
        ]
        x = np.cos(yaw) * dx - np.sin(yaw) * dz
        z = np.cos(yaw) * dz + np.sin(yaw) * dx
        y = y - tilt * x - u(-0.08, 0.08) * z
        # Slab, with a rough bevel on its edges and skew cuts through four corners.
        x = x + u(-0.24, 0.24) * y
        z = z + u(-0.17, 0.17) * y
        q = np.maximum.reduce(
            [
                abs(x) - w,
                abs(y) - h,
                abs(z) - d,
                (abs(x) + abs(z) - w - d + u(0.08, 0.42) * min(w, d)) * 0.707,
            ]
        )
        q = np.maximum(
            q,
            (abs(y) + abs(x) * 0.74 - 0.74 * w - h + u(0.09, 0.38) * min(w, h)) * 0.81,
        )
        q = np.maximum(
            q,
            (abs(y) + abs(z) * 0.74 - 0.74 * d - h + u(0.09, 0.41) * min(d, h)) * 0.81,
        )
        q += (
            0.049
            * np.sin(x * 4.62 + y * 2.6 + z * 3.7)
            * np.sin(x * 1.7 - y * 6.48 + z * 0.78)
        )
        q += 0.035 * np.sin(x * 7.7 + z * 3.72 + y * 6.35)
        current = self.grid[blocks]
        current[:] = (
            np.minimum(current, q)
            - 0.03 * np.maximum(0, 1.0 - np.abs(current - q) / 0.12) ** 2
        )

    def mesh(self):
        p, f = surface(self.grid)
        p = p * self.pitch + self.offset
        # Erosion is continuous across blocks with no seam between the beds.
        x, y, z = p.T
        bedding = y + 0.146 * x - 0.092 * z + 0.033 * np.sin(x * 2.91 + z * 4.86)
        band = (
            17.3 * bedding
            + 0.29 * np.sin(4.1 * x + 6.23 * z)
            + 0.49 * np.cos(2.5 * bedding)
        )
        vertical = x + 0.4 * z + 0.31 * y
        line = 8.42 * vertical + 0.43 * np.sin(6 * z + 2.4 * bedding)
        split = np.exp(-3.1 * (1.0 - np.cos(band)))
        crack = np.exp(-5.1 * (1.0 - np.cos(line)))
        crest = np.sin(x * 10.8 + z * 5.2 - y * 7.68) * np.sin(
            x * 4.72 - z * 7.17 - y * 9.58
        )
        from forms import normals

        soft = normals(p, f)
        p = p + soft * (0.034 * crest - 0.058 * split - 0.056 * crack)[:, None]
        p[:, 1] += 0.026 * np.sin(12.27 * x + 5.8 * z + 4.4 * bedding)
        bulk = Mesh()
        bulk.put(p, f)
        print(len(p), len(f))
        result = contact(bulk, 104000, 0.072)
        p, f, uv, _, n = result.parts[0]
        x, y, z = p.T
        shade = (
            0.88
            + 0.104 * np.sin(x * 6.5 + 2.4 * z + 4.8 * y)
            + 0.12 * np.cos(4 * y - 1.24 * z + 2 * x)
        )
        color = np.tile(shade[:, None], (1, 3))
        result.parts[0] = (p, f, uv, color, n)
        return result
