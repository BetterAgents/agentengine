"""Run with Python 3 and NumPy. Y up, front towards -Z, in metres.

The walls and their collision boxes are in wayside/shell.toml. Every roof starts
at the same eaves. Each interior has a clear path up the middle.
"""
import json
from math import cos, sin, tau
from pathlib import Path
import struct

import numpy as np


DEST = Path(__file__).resolve().parents[1] / "assets/models/wayside"
X, Y, Z = np.eye(3)
oak, dark, cedar = "915133", "503034", "b97945"
lime, chalk, gold = "ffdf9b", "fff2cc", "f5ae32"
sea, spruce, glass = "43978a", "26535a", "6fbac1"
red, brick, slate = "d84e32", "993933", "35536a"
rng = np.random.default_rng(1107)


def unit(v):
    return v / np.linalg.norm(v)


def tint(color, gain):
    rgb = np.array(list(bytes.fromhex(color))) / 255
    return [*np.rint(np.minimum(1, ((rgb + .055) / 1.055)**2.4 * gain) * 255), 255]


class Model:
    """Flat painted facets. Pack the normal and the four linear colours in eight bytes."""

    def __init__(self):
        self.points, self.normals, self.colors, self.indices = [], [], [], []

    def face(self, points, color, gain=1):
        a, b, c = np.asarray(points)[:3]
        normal = [*np.rint(unit(np.cross(b-a, c-a)) * 127), 0]
        start = len(self.points)
        self.points.extend(points)
        self.normals.extend([normal] * len(points))
        self.colors.extend([tint(color, gain)] * len(points))
        for i in range(1, len(points)-1):
            self.indices.extend([start, start+i, start+i+1])

    def box(self, center, size, color, axes=(X, Y, Z), gain=1):
        x, y, z = [d * n * .5 for d, n in zip(axes, size)]
        for a, b, c in [(x, y, z), (y, z, x), (z, x, y)]:
            for s in (-1, 1):
                p = center + c*s
                self.face([p-a*s-b, p+a*s-b, p+a*s+b, p-a*s+b], color, gain)

    def beam(self, start, end, width, depth, color, up=Y, gain=1):
        a, b = np.array(start), np.array(end)
        x = unit(b-a)
        z = unit(np.cross(x, up if abs(up @ x) < .999 else Z))
        self.box((a+b)*.5, [np.linalg.norm(b-a), width, depth], color, (x, np.cross(z, x), z), gain)

    def lathe(self, center, profile, color, sides=12, axis=Y, caps=True):
        """The profile is (height, radius) from base to tip."""
        y = unit(axis)
        x = unit(np.cross(y, Z if abs(y @ Z) < .99 else X))
        z = np.cross(x, y)
        ring = [x*cos(a) + z*sin(a) for a in np.arange(sides)*tau/sides]
        rows = [[center + y*h + p*r for p in ring] for h, r in profile]
        for lower, upper in zip(rows, rows[1:]):
            for i in range(sides):
                self.face([lower[i-1], upper[i-1], upper[i], lower[i]], color)
        if caps:
            self.face(rows[0], color)
            self.face(rows[-1][::-1], color)

    def save(self, name):
        data = bytearray()
        doc = dict(asset={"version": "2.0"}, scene=0, scenes=[dict(nodes=[0])], nodes=[dict(mesh=0)],
                   extensionsUsed=["KHR_mesh_quantization"], extensionsRequired=["KHR_mesh_quantization"],
                   bufferViews=[], accessors=[])

        def add(values, dtype, kind, code, **extra):
            a = np.array(values, dtype)
            index = len(doc["accessors"])
            view = dict(buffer=0, byteOffset=len(data), byteLength=a.nbytes)
            if code == 5120:
                view.update(byteStride=4)
            if code == 5126:
                extra.update(min=a.min(axis=0).tolist(), max=a.max(axis=0).tolist())
            doc["bufferViews"].append(view)
            doc["accessors"].append(dict(bufferView=index, componentType=code, count=len(a), type=kind, **extra))
            data.extend(a.tobytes())
            data.extend(bytes(-len(data) % 4))
            return index

        attrs = dict(POSITION=add(self.points, "<f4", "VEC3", 5126),
                     NORMAL=add(self.normals, "i1", "VEC3", 5120, normalized=True),
                     COLOR_0=add(self.colors, "u1", "VEC4", 5121, normalized=True))
        idx = add(self.indices, "<u2", "SCALAR", 5123)
        doc.update(meshes=[dict(primitives=[dict(attributes=attrs, indices=idx)])], buffers=[dict(byteLength=len(data))])
        desc = json.dumps(doc, separators=(",", ":")).encode()
        desc += b" " * (-len(desc) % 4)
        DEST.mkdir(parents=True, exist_ok=True)
        out = DEST / (name + ".glb")
        out.write_bytes(struct.pack("<4sIIII", b"glTF", 2, 28+len(desc)+len(data), len(desc), 0x4e4f534a)
                        + desc + struct.pack("<II", len(data), 0x004e4942) + data)
        print(name, len(self.indices)//3, "triangles,", out.stat().st_size, "bytes")


def window(m, x, y, z, shutter):
    # Closed front and rear casements. The two side windows look outdoors.
    m.box([x, y, z], [1.14, 1.53, .1], dark)
    m.box([x, y, z], [.96, 1.33, .12], glass)
    m.box([x, y, z], [.064, 1.34, .15], chalk)
    for dy in (-.2, .24):
        m.box([x, y+dy, z], [1., .067, .15], chalk)
    for s in (-1, 1):
        at = x+s*.766
        m.box([at, y, z], [.35, 1.51, .17], shutter)
        for dy in (-.54, .54):
            m.box([at, y+dy, z], [.35, .085, .222], dark)
    m.box([x, y-.81, z], [1.41, .14, .41], cedar)


def frame():
    m = Model()
    # Planks, joists, sill beams and corner posts.
    for i in range(20):
        m.box([0, .075, (i-9.5)*.3], [5.98, .05, .296], cedar, gain=rng.uniform(.78, 1.06))
    for x in [-2.83, -1.45, 0, 1.45, 2.83]:
        m.box([x, 2.99, 0], [.17, .18, 5.98], oak)
    for s in (-1, 1):
        for t in (-1, 1):
            m.box([s*2.916, 1.56, t*2.916], [.26, 3.12, .26], dark)
            m.beam([s*2.95, 2.2, t*3.019], [s*2.27, 3.04, t*3.019], .15, .12, oak)
        for y in (.28, 2.99):
            m.box([s*2.924, y, 0], [.234, .21, 6.02], dark)
            if s == 1 or y > 1:
                m.box([0, y, s*2.924], [6.02, .21, .234], dark)
        # Real windows with a sill high enough to lean on.
        for y in (.99, 2.47):
            m.box([s*2.92, y, 0], [.46, .12, 2.52], oak)
        for z in (-1.12, 1.12):
            m.box([s*2.92, 1.7, z], [.32, 1.47, .13], dark)
        for z in (-.38, .38):
            m.box([s*2.92, 1.7, z], [.095, 1.48, .072], cedar)
        m.box([s*2.92, 1.98, 0], [.1, .073, 2.35], cedar)
        m.box([s*2, .28, -2.924], [2.08, .21, .234], dark)
        m.box([s*.986, 1.3, -2.914], [.174, 2.6, .36], oak)
        m.box([s*.986, .23, -2.914], [.24, .46, .46], dark)
        window(m, 2*s, 1.73, -3.014, sea)
        window(m, 1.66*s, 1.73, 3.014, spruce)
    m.box([0, 2.54, -2.91], [2.37, .2, .4], dark)
    m.box([0, .04, -3.23], [2.13, .12, .57], "b9a183")
    m.save("frame")


def gable():
    m = Model()
    for sign in (-1, 1):
        s = sign * 3
        m.face([[s, 3.08, s], [0, 5.36, s], [-s, 3.08, s]], lime)
        m.box([0, 4.12, s], [.16, 2.07, .15], oak)
        for i in (-1, 1):
            m.beam([0, 3.12, s], [1.42*i, 4.2, s], .14, .12, oak)
        m.lathe([0, 4.26, s], [(.05, .523), (.2, .523)], dark, 16, Z*sign)
        m.lathe([0, 4.26, s], [(.2, .42), (.22, .42)], glass, 16, Z*sign)
        m.box([0, 4.26, s*1.079], [.057, .86, .05], chalk)
        m.box([0, 4.26, s*1.079], [.86, .057, .05], chalk)
    for s in (-1, 1):
        peak = Y*5.405
        edge = s*X*3.54 + Y*2.86
        m.beam(peak, edge, .19, 7.35, brick)
        for z in [-3.63, 3.63]:
            m.beam(peak + Z*z, edge + Z*z, .32, .19, dark)
            m.beam(peak + Z*z + Y*.144, edge + Z*z + Y*.144, .106, .213, red)
        # Stagger the courses and give every clay tile its own firing colour.
        for j in range(10):
            a = peak + (edge-peak)*j/10 + Y*.1
            b = a + (edge-peak)*.105 + Y*.045
            for i in range(13):
                shift = .08 * ((j % 2)-.5)
                z = Z * ((i-6)*.55 + shift)
                m.beam(a+z, b+z, .067, .54, red, gain=rng.uniform(.73, 1.26))
    m.box([0, 5.585, 0], [.23, .18, 7.56], brick)
    m.box([-1.83, 4.62, .67], [.61, 2.24, .73], "c7906f")
    for i in range(5):
        m.box([-1.83, 4.47+i*.27, .67], [.66, .12, .78], brick)
    m.box([-1.83, 5.84, .67], [.86, .17, .92], dark)
    # A striped canvas awning and two window boxes of flowers.
    for i in range(-4, 5):
        m.beam([.254*i, 2.98, -3.06], [.254*i, 2.66, -3.91], .065, .256, red if i%2 else chalk)
        m.box([.254*i, 2.59, -3.91], [.255, .16, .061], red if i%2 else chalk)
    for x in (-2, 2):
        m.box([x, .735, -3.157], [1.28, .29, .337], oak)
        for i in range(10):
            p = np.array([x+.119*(i-4.5), .95+rng.uniform(-.04, .1), -3.245+rng.uniform(-.06, .06)])
            m.lathe(p, [(-.096, .116), (.03, .085)], sea, 5)
            m.lathe(p, [(.008, .042), (.094, .082)], (chalk, red, gold)[i%3], 6)
    m.save("gable")


def mill():
    m = Model()
    m.box([0, 3.22, 0], [6.62, .31, 6.62], slate)
    m.lathe([0, 0, 0], [(3.31, 3.15), (8.3, 2.1)], chalk, 12)
    for y in (3.5, 4.9, 5.05, 7.9):
        r = 3.22-(y-3.31)*.21
        m.lathe([0, y, 0], [(0, r), (.116, r)], oak, 12)
    m.lathe([0, 0, 0], [(8.18, 2.57), (8.5, 2.54), (10., 1.4), (10.68, .18)], slate)
    m.lathe([0, 10.65, 0], [(0, .24), (.6, .066)], gold)
    for s in (-1, 1):
        m.box([0, 6.29, s*2.459], [.83, 1.44, .36], dark)
        m.box([0, 6.29, s*2.566], [.62, 1.18, .234], glass)
        m.box([0, 6.29, s*2.69], [.061, 1.19, .071], chalk)
        for i in range(-3, 4):
            m.box([i, 3.86, 3.18*s], [.095, 1.07, .095], oak)
            m.box([3.18*s, 3.86, i], [.095, 1.07, .095], oak)
        m.box([0, 4.39, 3.18*s], [6.54, .124, .142], dark)
        m.box([3.18*s, 4.39, 0], [.142, .124, 6.54], dark)
    m.lathe([0, 8.13, 0], [(2, .23), (3.88, .23)], dark, axis=-Z)
    m.save("mill")
    m = Model()
    for s in (X, Y, -X, -Y):
        side = np.cross(s, Z)
        m.beam(s*.19, s*5.34, .16, .158, oak, up=side)
        m.beam(s*1.4 + side*.61, s*5.26 + side*.61, 1.02, .047, chalk, up=side)
        for j in range(8):
            p = s*(1.41+j*.55)
            m.beam(p, p+side*1.27, .082, .074, red if j in [0, 7] else cedar, up=s)
        m.beam(s*1.34 + side*1.14, s*5.37 + side*1.14, .084, .114, oak, up=side)
    m.lathe([0, 0, 0], [(-.21, .45), (.11, .45), (.34, .254)], red, axis=-Z)
    m.lathe([0, 0, 0], [(.34, .16), (.45, .16)], gold, axis=-Z)
    m.save("sails")


def dome():
    m = Model()
    m.box([0, 3.214, 0], [6.54, .27, 6.54], spruce)
    m.box([0, 3.38, 0], [6.75, .12, 6.75], gold)
    m.lathe([0, 0, 0], [(3.39, 2.96), (4.72, 2.96)], slate, 24)
    m.lathe([0, 4.67, 0], [(0, 3.15), (.19, 3.15)], gold, 24)
    for i in range(16):
        radial = X*cos(tau*i/16) + Z*sin(tau*i/16)
        m.box(radial*2.985+Y*4.04, [.29, .29, .095], gold, (unit(np.cross(Y, radial)+Y), unit(Y-np.cross(Y, radial)), radial))
    for j in range(6):
        a, b = j*tau/24, (j+1)*tau/24
        m.lathe(Y*4.84, [(2.72*sin(a), 2.96*cos(a)+.061), (2.72*sin(b), 2.96*cos(b)+.026)], sea, 24)
    for i in range(8):
        r = X*cos(tau*i/8) + Z*sin(tau*i/8)
        points = [r*(3*cos(a)+.05) + Y*(4.85+2.73*sin(a)) for a in np.arange(7)*tau/24]
        for a, b in zip(points, points[1:]):
            m.beam(a, b, .1, .094, spruce)
    tube = unit(-Z*1.8 + Y*.97 + X*.73)
    m.lathe(Y*4.84, [(2.68, .48), (5.02, .68)], dark, 16, tube)
    for d in (3.13, 4.61, 5.):
        r = .54+(d-2.68)*.093
        m.lathe(Y*4.84, [(d, r), (d+.17, r)], gold, 16, tube)
    m.lathe(Y*4.84, [(5.17, .614), (5.18, .614)], glass, 16, tube)
    m.save("dome")


def bench(m, center, width, depth, top):
    p = np.array(center)
    m.box(p + .81*Y, [width, .115, depth], top)
    for x in (-1, 1):
        for z in (-1, 1):
            leg = p + X*x*(width*.5-.105) + Z*z*(depth*.5-.105)
            m.box(leg+Y*.39, [.114, .78, .114], dark)


def crock(m, p, r, h, color):
    m.lathe(p, [(0, r*.66), (h*.31, r), (h*.64, r*.96), (h*.85, r*.58), (h, r*.62)], color, 9)
    m.lathe(p+Y*h, [(0, r*.71), (.043, r*.71)], gold, 9)


def interior(name, accent):
    m = Model()
    # A runner to the central table. The two side benches and the rear shelf
    # share collision shapes so the furnishings can change independently.
    m.box([0, .009, -.39], [2.39, .018, 4.52], accent)
    for s in (-1, 1):
        for d in (1.032, 1.102):
            m.box([s*d, .022, -.39], [.038, .008, 4.46], lime)
        for z in (-2.5, 1.678):
            m.box([0, .022, z], [2.039, .008, .049], gold)
    bench(m, [0, 0, .47], 1.59, 1.08, oak)
    bench(m, [-2.29, 0, .56], .88, 3.77, cedar)
    bench(m, [2.29, 0, .56], .88, 3.77, cedar)
    # A rear dresser, with drawer pulls and an arch of brightly coloured books.
    m.box([0, 1.195, 2.574], [3.12, 2.39, .365], dark)
    for i in range(4):
        m.box([i*.775-1.16, .41, 2.291], [.74, .725, .42], cedar)
        m.lathe([i*.775-1.16, .635, 2.076], [(0, .053), (.076, .046)], gold, 8, -Z)
    for y in (.84, 1.61, 2.36):
        m.box([0, y, 2.28], [3.26, .076, .56], oak)
    for s in (-1, 1):
        m.box([s*1.52, 1.55, 2.28], [.1, 1.62, .57], cedar)
        # A framed graphic on each side of the cupboard.
        m.box([s*2.21, 1.72, 2.755], [.84, 1.08, .077], dark)
        card = X*(s*2.21) + Y*1.72 + Z*2.711
        night = "213853"
        ground = dict(kitchen=glass, granary=spruce, study=night)[name]
        m.box(card, [.715, .951, .026], ground)
        if name == "study":
            moon = card - X*(s*.07) + Y*.1
            m.lathe(moon, [(.02, .19), (.04, .19)], chalk, 16, -Z)
            m.lathe(moon+X*(s*.078)+Y*.044, [(.041, .17), (.048, .17)], night, 16, -Z)
            for dx, dy in [(.19, .32), (-.2, -.24), (.1, -.32), (.23, -.095)]:
                m.lathe(card+X*(dx*s)+Y*dy, [(.02, .033), (.032, .033)], gold, 4, -Z)
        elif name == "granary":
            foot = card - Y*.36 - Z*.03
            m.beam(foot, foot+Y*.62, .02, .024, lime)
            for j in range(4):
                for side in (-1, 1):
                    stem = foot+Y*(.148+j*.127)
                    m.beam(stem, stem+X*(side*.144)+Y*.113, .082, .025, gold, up=Z)
        else:
            m.lathe(card-X*(s*.12)+Y*.2, [(.018, .142), (.042, .142)], gold, 10, -Z)
            m.face([[s*2.21-.351, 1.26, 2.69], [s*2.21-.092, 1.82, 2.69],
                    [s*2.21+.351, 1.26, 2.69]], spruce)
    for j in range(2):
        for i in range(6):
            x = i*.473-1.182
            y = .878+j*.77
            if name == "study" or (i+j)%3 == 0:
                for k in range(3):
                    h = rng.uniform(.32, .601)
                    color = (spruce, slate, red, gold, sea, lime)[(i+j+k)%6]
                    m.box([x+(k-1)*.142, y+h*.5, 2.291], [.131, h, .352], color)
                    m.box([x+(k-1)*.142, y+h*.78, 2.107], [.132, .026, .023], gold)
            else:
                crock(m, np.array([x, y, 2.28]), .17, rng.uniform(.29, .54), (sea, lime, red)[i%3])
    if name == "kitchen":
        for s in (-1, 1):
            for i in range(4):
                crock(m, np.array([s*2.36, .873, i*.372+.344]), .165, .31+.101*(i%2), (red, sea, chalk, gold)[i])
            m.lathe([s*2.21, .88, -.602], [(0, .22), (.14, .36)], sea)
            for i in range(6):
                p = [s*2.21+.176*cos(i), 1., -.602+.176*sin(i)]
                m.lathe(p, [(0, .088), (.09, .122), (.2, .062)], (red, gold, red)[i%3], 7)
    elif name == "granary":
        for s in (-1, 1):
            for z in (-.753, .225, 1.21):
                p = np.array([2.27*s, .877, z])
                if s < 0:
                    m.lathe(p, [(0, .261), (.32, .37), (.53, .32), (.633, .247), (.753, .295)], lime)
                    m.lathe(p, [(.526, .33), (.585, .289)], oak)
                    m.lathe(p, [(.753, .26), (.864, .064)], gold)
                else:
                    m.lathe(p, [(0, .283), (.361, .348), (.721, .28)], cedar)
                    for h in (.055, .569):
                        m.lathe(p, [(h, .311), (h+.081, .325)], dark)
    else:
        for s in (-1, 1):
            p = np.array([s*2.28, .877, .67])
            m.lathe(p, [(0, .32), (.093, .287), (.15, .067), (.28, .067)], gold)
            profile = [(.625+.38*sin(a), .38*cos(a)) for a in np.linspace(-1.49, 1.49, 10)]
            m.lathe(p, profile, sea if s < 0 else slate, 16)
            m.lathe(p, [(.607, .402), (.656, .402)], gold, 16)
            for i in range(4):
                m.box(p+[0, .048+i*.097, -1.26], [.416, .092, .651], (red, sea, lime, slate)[i])
    m.save(name)


def bell():
    # Pivot of the yoke at the origin. The brass is separate from the stand.
    m = Model()
    for s in (-1, 1):
        m.box([s*.581, .506, 0], [.091, 1.012, .132], dark)
        m.box([s*.581, .042, 0], [.176, .084, .481], cedar)
        m.beam([s*.581, .644, 0], [s*.346, .96, 0], .098, .086, oak)
    m.box([0, 1.029, 0], [1.42, .13, .156], oak)
    m.save("stand")
    m = Model()
    m.lathe(Y*-.17, [(-.611, .416), (-.56, .421), (-.384, .306), (-.079, .26), (0, .158)], "df8624", 24)
    for y, r in ((-.724, .426), (-.58, .348), (-.279, .287), (-.19, .206)):
        m.lathe(Y*y, [(0, r), (.041, r)], gold, 24)
    m.lathe(Y*-.851, [(0, .073), (.048, .096), (.117, .068)], dark)
    m.lathe(Y*-.167, [(0, .076), (.167, .061)], dark)
    m.save("bell")


def rail():
    m = Model()
    for s in (-1, 1):
        x = 1.427*s
        m.box([x, .39, 0], [.144, 1.44, .144], oak)
        m.box([x, 1.087, 0], [.191, .102, .19], cedar)
        m.lathe(X*x+Y*1.136, [(0, .133), (.114, .018)], red, 4)
    for y in (.431, .881):
        m.box([0, y, -.083], [3, .121, .075], cedar)
    m.beam([-1.365, .379, .021], [1.365, .949, .021], .104, .062, oak)
    m.save("rail")


if __name__ == "__main__":
    frame()
    gable()
    mill()
    dome()
    for room, color in (("kitchen", brick), ("granary", spruce), ("study", slate)):
        interior(room, color)
    bell()
    rail()
