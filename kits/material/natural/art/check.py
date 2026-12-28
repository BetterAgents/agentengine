"""python art/check.py [assets/materials/*.toml] checks these finished tiles, with no source scans.

Use Python 3.11 (or tomli), NumPy and Pillow. These limits suit this collection. Run again
with --min-ao 0 or --min-roughness 0 to review deliberately dark or polished materials.
"""
import argparse
from pathlib import Path

import numpy as np
from PIL import Image

try:
    import tomllib
except ImportError:
    import tomli as tomllib


def check(path, limits):
    values = tomllib.loads(path.read_text())
    tile = float(values["tile"])

    def read(field):
        filename = path.parents[1] / values[field]
        with Image.open(filename) as image:
            if image.width != image.height or image.width % 4:
                raise ValueError(f"{field} needs a square tile with sides divisible by four")
            if field in ("normal", "orm") and image.mode not in ("RGB", "RGBA"):
                raise ValueError(f"{field} is {image.mode}, pack the data channels into RGB")
            return np.asarray(image.convert("RGBA"), dtype=np.float32) / 255

    color, normal, orm = read("texture"), read("normal"), read("orm")
    if not np.isfinite(tile) or tile <= 0 or color.shape != normal.shape:
        raise ValueError("give the tile a positive width and use matching color and normal dimensions")
    xy = 2 * normal[..., :2] - 1
    if np.linalg.norm(xy.mean(axis=(0, 1))) > .08:
        raise ValueError("the whole tile leans, level the normal map or check its color space")
    if np.mean(np.sum(xy ** 2, axis=2) > 1.05) > .01:
        raise ValueError("red and green exceed a unit normal, export the normals as linear data")
    if "height" in values:
        relief = read("height")[..., 0]
        n, h = len(normal), len(relief)
        if n % h:
            raise ValueError("the height map should fit an integral number of times across the normal map")
        # A bump leans away from the high side. Image rows run down, normal green runs up.
        x, y = np.moveaxis(xy.reshape(h, n // h, h, n // h, 2).mean((1, 3)), 2, 0)
        dy, dx = np.gradient(relief)
        for name, slope, expected in [("red", x, -dx), ("green", y, dy)]:
            if np.mean(slope * expected) <= 0:
                raise ValueError(f"{name} disagrees with height, check alignment and use OpenGL normals")
    ao = orm[..., 0]
    rough = np.clip(orm[..., 1] * values.get("roughness", .6) / .6, 0, 1)
    lo, hi = np.percentile(rough, [1, 99])
    if lo < limits.min_roughness:
        raise ValueError(f"roughness {lo:.2f} at the first percentile, check ORM green or the roughness scale")
    if np.percentile(ao, 1) < limits.min_ao:
        raise ValueError("deep cavity shadows, check ORM red and avoid baked shadows in the color")
    # Decode only the base color, leaving the numbers in the other maps alone.
    cut = values.get("cut", 0)
    rgb = color[..., :3][color[..., 3] >= cut]
    if not len(rgb):
        raise ValueError("no visible pixels, check alpha and cut")
    linear = np.where(rgb <= .04045, rgb / 12.92, ((rgb + .055) / 1.055) ** 2.4)
    luminance = np.median(np.einsum("ij,j->i", linear, [.2126, .7152, .0722]))
    report = f"{tile:g} m, {len(color)} texels, median linear Y {luminance:.2f}, roughness {lo:.2f}–{hi:.2f}"
    if cut:
        alpha = color[..., 3]
        coverage = np.mean(alpha >= cut)
        if coverage == 1:
            raise ValueError("no holes, check alpha and cut")
        # Compare integrated coverage across levels before block compression or shader compensation.
        while len(alpha) > 4 and len(alpha) % 2 == 0:
            m = len(alpha) // 2
            alpha = alpha.reshape(m, 2, m, 2).mean((1, 3))
        report += f", coverage {coverage:.1%}, mean alpha at {len(alpha)} px {alpha.mean():.1%}"
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", nargs="*", type=Path)
    parser.add_argument("--min-ao", type=float, default=.15)
    parser.add_argument("--min-roughness", type=float, default=.12)
    args = parser.parse_args()
    materials = Path(__file__).resolve().parents[1] / "assets/materials"
    failed = False
    for path in args.paths or sorted(materials.glob("natural-*.toml")):
        try:
            print(path.stem, check(path.resolve(), args))
        except (OSError, ValueError, KeyError, TypeError) as error:
            print(f"{path} — {error}")
            failed = True
    raise SystemExit(int(failed))
