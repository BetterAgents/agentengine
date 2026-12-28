"""Rebuild the pictures with `python art/make.py SOURCE` (NumPy, Pillow, SciPy).

SOURCE holds the six Poly Haven sets below, each as four 1K PNGs with their original
filenames (diff, nor_gl, arm, disp), and ambientCG's Moss001_1K-PNG.zip. The kit
already includes the finished pictures. No downloads, Python or source files in play.
"""
from io import BytesIO
from pathlib import Path
import sys
from zipfile import ZipFile

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter

HERE = Path(__file__).resolve().parents[1]
TEXTURES = HERE / "assets/textures/natural"

# Original name, sRGB tint, change to dry roughness, moisture held in hollows.
SCANS = {
    "stone":  ("rock_boulder_dry",    (.88, .93, .98),  .00, .22),
    "gravel": ("rocks_ground_01",     (.95, .98, 1.0), -.06, 1.0),
    "earth":  ("brown_mud_dry",       (1.0, 1.0, 1.0),  .17, .00),
    "litter": ("leaves_forest_ground",(1.0, 1.0, 1.0),  .00, .00),
    "moss":   ("Moss001",             (.69, .87, .61),  .20, .09),
    "bark":   ("pine_bark",           (1.0, 1.0, 1.0),  .00, .00),
    "timber": ("weathered_planks",    (1.2, 1.16, 1.11), .00, .00),
}


def unit(a):
    return np.clip(a, 0., 1.)


def normalized(x, y, z):
    v = np.dstack((x, y, z))
    return v / np.maximum(np.linalg.norm(v, axis=2, keepdims=True), .001)


def normal(height, strength):
    # +X to the right, +Y up the picture. Repeat at all four edges.
    def rise(axis):
        return (np.roll(height, -1, axis) - np.roll(height, 1, axis)) * strength * .5
    return normalized(-rise(1), rise(0), np.ones_like(height))


def pixels(file):
    with Image.open(file) as picture:
        a = np.asarray(picture)
    return a.astype(np.float32) / np.iinfo(a.dtype).max


def scan(source, asset, tint, rougher, wet):
    if asset == "Moss001":
        with ZipFile(source / "Moss001_1K-PNG.zip") as archive:
            def read(kind):
                return pixels(BytesIO(archive.read(f"Moss001_1K-PNG_{kind}.png")))
            color, bumps, height = read("Color"), read("NormalGL"), read("Displacement")
            ao, rough = read("AmbientOcclusion"), read("Roughness")
    else:
        def read(kind):
            return pixels(source / f"{asset}_{kind}_1k.png")
        color, bumps, height = read("diff"), read("nor_gl"), read("disp")
        ao, rough, metal = np.moveaxis(read("arm"), 2, 0)
        if metal.max() > .01:
            raise ValueError(f"{asset}: expected a dielectric, check ORM blue")
    if height.ndim == 3:
        height = height[..., 0]
    # Equal footing when a wet or moss layer covers scans with different height origins.
    low, high = np.percentile(height, [1, 99])
    height = unit(.10 + .80 * (height - low) / (high - low))

    # Undo any overall tilt of the scanner's ground plane. Normals are vectors, never sRGB.
    x, y, z = np.moveaxis(2 * bumps - 1, 2, 0)
    bumps = normalized(x - x.mean(), y - y.mean(), np.maximum(z, .38))
    # The scan's cavities only attenuate indirect light. Leave some for screen and baked AO.
    ao = .38 + .62 * ao
    # A film in the hollows outlasts the film on ridges. No standing water or second reflection.
    damp = wet * (.29 + .71 * unit((.83 - height) / .63))
    color = color * tint * (1 - .32 * damp[..., None])
    rough = np.clip(rough + rougher, .18, .95) * (1 - .67 * damp)
    if asset == "weathered_planks":
        rough -= .16 * unit((height - .45) * 3)
    return color, bumps, np.dstack((ao, rough, np.zeros_like(ao))), height


def noise(seed):
    rng = np.random.default_rng(seed)

    def field(width):
        a = gaussian_filter(rng.standard_normal((512, 512)), width, mode="wrap")
        return (a - a.mean()) / a.std()
    return field


def blend(a, b, amount):
    return np.asarray(a) * (1 - amount[..., None]) + np.asarray(b) * amount[..., None]


def bronze():
    """Cast bronze with turning marks, pits and an insulating crust of verdigris."""
    field = noise(31)
    grain = field(.5)
    marks = field((.45, 16))
    pits = unit(-field(1.2) - 1.45)
    wear = field(27) * .57 + field(7) * .24 + field(2) * .15 + grain * .09
    bare = unit(.61 + wear * .49 + .11 * marks - .66 * pits)
    crust = unit(-.59 - 1.04 * wear + .25 * grain + .44 * pits)
    height = unit(.5 + .028 * grain + .014 * marks - .31 * pits + .11 * crust)
    color = blend([114, 71, 46], [232, 181, 111], bare)
    color = blend(color, [69, 125, 111], crust) / 255
    color *= 1 + (.035 * grain + .027 * marks)[..., None]
    rough = unit(.54 - .31 * bare + .20 * crust + .05 * marks)
    orm = np.dstack((1 - .29 * pits, rough, (1 - crust) * (.72 + .28 * bare)))
    return color, normal(height, 3), orm, height


def leaf():
    """One alder-like blade, folded at the midrib. The petiole starts at bottom centre."""
    field = noise(89)
    y, x = (np.indices((512, 512)) + .5) / 512
    t = unit((y - .018) / .82)
    x = x - .5 - .024 * np.sin(6.3 * y) * (1 - y)
    side = np.sign(x)
    x = np.abs(x)
    arc = 9 * t + 4.9 * x + 2.8 * x ** 2 + .15 * side + .015 * field(5)
    rib = np.exp(-((arc - np.round(arc)) * 25) ** 2) * unit(1 - 2.9 * x)
    edge = .32 * (np.sin(np.pi * t) ** .78) * (.64 + .6 * t)
    edge *= 1 + .023 * np.sin(8 * np.pi * arc) + .015 * field(3)
    stem = .003 + .006 * y
    distance = np.maximum(edge - x, np.minimum(stem - x, np.minimum(.987 - y, y - .027)))
    alpha = unit(.5 + 512 * distance)
    vein = np.exp(-(x / stem) ** 2)
    stipple = field(.7)
    mottled = field(7) + .46 * field(2) + .24 * stipple
    spots = unit(-mottled - 1.9) * unit(6 * x)
    color = blend([39, 71, 23], [119, 148, 48], unit(.42 + .15 * mottled + .23 * t))
    color = blend(color, [166, 174, 74], unit(.91 * vein + .43 * rib))
    color = blend(color, [123, 71, 25], spots) / 255
    height = .65 - 1.1 * x + .14 * vein + .064 * rib + .025 * np.cos(6.28 * arc) + .008 * stipple
    orm = np.dstack((.93 + .07 * vein, .48 + .07 * mottled + .12 * spots, np.zeros_like(y)))
    return np.dstack((color, alpha)), normal(height, 6), orm, height


def write(name, color, bumps, orm, height):
    out = TEXTURES / name
    out.mkdir(exist_ok=True, parents=True)

    def image(a):
        return Image.fromarray(np.uint8(np.round(255 * unit(a))))

    # Keep color under transparent texels for filtered edges, and full chroma resolution for normals.
    if name == "leaf":
        image(color).save(out / "color.webp", lossless=True, exact=True)
    else:
        image(color).save(out / "color.webp", quality=89, method=6)
    image(.5 + .5 * bumps).save(out / "normal.jpg", quality=85, subsampling=0)
    if orm.shape[0] == 1024:
        # Reserve the fine detail for color and bumps. Average the slower data over two by two texels.
        orm = orm.reshape(512, 2, 512, 2, 3).mean((1, 3))
        height = height.reshape(512, 2, 512, 2).mean((1, 3))
    # Chroma subsampling would smear roughness into AO and create metal on stone.
    packed = np.round(unit(orm) * 63) / 63
    image(packed).save(out / "orm.webp", lossless=True, method=6)
    if name != "leaf":
        image(height).save(out / "height.webp", quality=91, method=6)
    print(name, "roughness", np.round(np.percentile(packed[..., 1], [1, 99]), 2))


if __name__ == "__main__":
    for name, settings in SCANS.items():
        write(name, *scan(Path(sys.argv[1]), *settings))
    write("leaf", *leaf())
    write("bronze", *bronze())
