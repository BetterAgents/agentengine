"""Model tools for the coast. Positions in metres. Right handed, Y up. Counterclockwise faces."""
import json
from pathlib import Path
import struct

import numpy as np


def unit(vec):
    return vec / np.maximum(np.linalg.norm(vec, axis=-1, keepdims=True), 1e-12)


X, Y, Z = np.eye(3)


def grid(nx, ny):
    a = np.arange(nx * ny).reshape((ny, nx))[:-1, :-1].ravel()
    return np.array([[a, a+1, a+nx], [a+1, a+nx+1, a+nx]]).transpose(0, 2, 1).reshape(-1, 3)


def normals(v, f):
    a, b, c = v[f].transpose(1, 0, 2)
    n = np.cross(b-a, c-a)
    total = np.zeros_like(v, dtype=float)
    for corners in f.T:
        np.add.at(total, corners, n)
    return unit(total)


class Mesh:
    def __init__(self, timber=False):
        self.timber = timber
        self.size = 0
        self.parts = []
        self.count = 0

    def put(self, v, f, uv=None, color=None, n=None):
        v = np.asarray(v, float).reshape(-1, 3)
        f = np.asarray(f, int).reshape(-1, 3)
        uv = np.asarray(uv).reshape(-1, 2) if uv is not None else None
        self.parts.append((v, f+self.size, uv, color, n))
        self.size += len(v)
        self.count += len(f)

    def save(self, name):
        assert self.size
        v, f, uv, colors, n = zip(*self.parts)
        f = np.concatenate(f)
        vertices = np.vstack(v)
        directions = normals(vertices, f)
        base = 0
        for p, normal in zip(v, n):
            if normal is not None:
                directions[base:base+len(p)] = normal
            base += len(p)
        assert np.isfinite(vertices).all() and np.isfinite(directions).all()
        # Coplanar caps sometimes meet on the axis.
        directions[(directions**2).sum(1) < .01] = Y
        data = bytearray()
        obj = dict(asset={'version': '2.0'}, scene=0, scenes=[dict(nodes=[0])],
                   nodes=[dict(mesh=0)], accessors=[], bufferViews=[])

        def add(a, kind, code=5126, normalized=False, bounds=False):
            a = np.asarray(a, dtype={5126: '<f4', 5120: 'i1', 5121: 'u1', 5123: '<u2', 5125: '<u4'}[code])
            i = len(obj['accessors'])
            view = dict(buffer=0, byteOffset=len(data), byteLength=a.nbytes)
            accessor = dict(bufferView=i, componentType=code, count=len(a), type=kind)
            if bounds:
                accessor.update(min=a.min(0).tolist(), max=a.max(0).tolist())
            if normalized:
                accessor['normalized'] = True
            obj['accessors'].append(accessor)
            obj['bufferViews'].append(view)
            data.extend(a.tobytes())
            data.extend(bytes(-len(data) % 4))
            return i

        # Keep positions exact, including on the collision meshes. Three signed bytes
        # and a pad byte give a four-byte stride in a quantized glTF.
        obj['extensionsUsed'] = obj['extensionsRequired'] = ['KHR_mesh_quantization']
        attrs = dict(POSITION=add(vertices, 'VEC3', bounds=True))
        packed = np.column_stack((np.rint(unit(directions)*127), np.zeros(len(directions))))
        attrs['NORMAL'] = add(packed, 'VEC3', 5120, True)
        obj['bufferViews'][-1]['byteStride'] = 4
        if any(u is not None for u in uv):
            texture = np.vstack([u if u is not None else p[:, [0, 2]] for u, p in zip(uv, v)])
            if texture.min() >= 0 and texture.max() <= 1:
                attrs['TEXCOORD_0'] = add(np.rint(texture*65535), 'VEC2', 5123, True)
            else:
                attrs['TEXCOORD_0'] = add(texture, 'VEC2')
        if any(c is not None for c in colors):
            def painted(p, c):
                if np.shape(c)[-1:] == (4,):
                    return np.broadcast_to(c, (len(p), 4))
                rgb = np.broadcast_to(c if c is not None else 1., (len(p), 3))
                return np.column_stack((rgb, np.ones(len(p))))
            rgba = np.vstack([painted(p, c) for p, c in zip(v, colors)])
            attrs['COLOR_0'] = add(np.rint(np.clip(rgba, 0, 1)*255), 'VEC4', 5121, True)
        ix = add(f.ravel(), 'SCALAR', 5123 if self.size < 65535 else 5125)
        obj.update(meshes=[dict(primitives=[dict(attributes=attrs, indices=ix)])],
                   buffers=[dict(byteLength=len(data))])
        desc = json.dumps(obj, separators=(',', ':')).encode()
        desc += b' '*(-len(desc) % 4)
        path = Path(__file__).resolve().parents[1] / 'assets/models/headland' / (name+'.glb')
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_bytes(struct.pack('<4sIIII', b'glTF', 2, 28+len(desc)+len(data), len(desc), 0x4E4F534A)
                         + desc + struct.pack('<II', len(data), 0x004E4942) + data)
        print(f'{name:22} {self.size:8} vertices {self.count:8} triangles {path.stat().st_size/1e6:6.2f} MB')

    def panel(self, a, b, c, d, size=(1., 1.), color=None, base=(0., 0.)):
        uv = np.array([[0, 1], [1, 1], [1, 0], [0, 0]])*size + base
        self.put([a, b, c, d], [[0, 1, 2], [0, 2, 3]], uv, color)

    def beam(self, a, b, width, height=None, up=Y, color=None, seam=(0, 0), cut=0.):
        a, b = np.asarray(a), np.asarray(b)
        height = height or width
        axis = unit(b-a)
        side = unit(np.cross(axis, up if abs(axis @ up) < .9999 else Z))
        rise = np.cross(side, axis)
        length = np.linalg.norm(b-a)
        x, y = width/2, height/2
        cut = min(cut, x*.9, y*.9)
        if cut:
            corners = np.array([[-x+cut, -y], [x-cut, -y], [x, -y+cut], [x, y-cut],
                                [x-cut, y], [-x+cut, y], [-x, y-cut], [-x, -y+cut]])
        else:
            corners = np.array([[-x, -y], [x, -y], [x, y], [-x, y]])
        cross = np.outer(corners[:, 0], side) + np.outer(corners[:, 1], rise)
        # The weathered timber scan has nine boards to a tile. Keep the grain running along
        # each member and avoid drawing a second joint in the middle of a real plank.
        center = .112 + .112 * (int((seam[0]+4.)*19) % 8)
        for c, d in zip(cross, np.roll(cross, -1, 0)):
            edge = np.linalg.norm(d-c)
            if self.timber:
                span = min(.094, edge / 2.14)
                uv = np.array([[0, 0], [0, 1], [1, 1], [1, 0]]) * [span, length / 2.14]
                uv += [center - span/2, seam[1]]
                self.put([a+c, b+c, b+d, a+d], [[0, 1, 2], [0, 2, 3]], uv, color)
            else:
                self.panel(a+c, b+c, b+d, a+d, (length, edge), color, seam)
        end = np.array([[0, i, i+1] for i in range(1, len(cross)-1)])
        self.put(a+cross, end, corners+seam, color)
        self.put(b+cross, end[:, ::-1], corners+seam, color)

    def tube(self, path, radius, steps=8, color=None, cap=False, turns=0., seam=0.):
        points = np.array(path)
        directions = unit(np.gradient(points, axis=0))
        axis = np.eye(3)[np.argmin(abs(directions[0]))]
        forw = []
        for tangent in directions:
            axis = unit(axis - tangent*(axis @ tangent))
            forw.append(axis)
        arc = np.linspace(0, 2*np.pi, steps+1)
        t = np.linalg.norm(np.diff(points, axis=0), axis=1)
        t = np.r_[0., np.cumsum(t)]
        angle = arc + turns * t[:, None]
        outward = np.array(forw)[:, None]*np.cos(angle)[:, :, None]
        outward += np.cross(directions, forw)[:, None]*np.sin(angle)[:, :, None]
        v = points[:, None] + outward * np.asarray(radius).reshape(-1, 1, 1)
        uv = np.dstack(np.meshgrid(arc * np.mean(radius), t+seam))
        self.put(v, grid(steps+1, len(points)), uv, color, outward.reshape(-1, 3))
        if cap:
            faces = np.array([[0, i, i+1] for i in range(1, steps-1)])
            for i in [0, -1]:
                self.put(v[i, :-1], faces[:, ::-1] if i == 0 else faces, uv[i, :-1], color)

    def lathe(self, pos, profile, steps=32, color=None):
        # Outer profile (height, radius), bottom to top. Repeat a point for a sharp edge
        # by making the two adjacent sections with separate calls.
        arc = np.linspace(0, -np.pi*2, steps+1)
        rise, r = np.asarray(profile).T
        ring = np.outer(np.cos(arc), X) + np.outer(np.sin(arc), Z)
        v = pos + np.outer(rise, Y)[:, None] + ring*r[:, None, None]
        uv = np.dstack(np.meshgrid(-arc*np.mean(r), -rise))
        f = grid(len(arc), len(rise))
        n = normals(v.reshape(-1, 3), f).reshape(v.shape)
        n[:, -1] = n[:, 0] = unit(n[:, -1]+n[:, 0])
        self.put(v, f, uv, color, n.reshape(-1, 3))
