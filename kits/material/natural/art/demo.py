"""python art/demo.py (NumPy and SciPy). Make the metre-wide broken stone and the leaves."""
import json
from pathlib import Path
from struct import pack

import numpy as np
from scipy.spatial import ConvexHull


def unit(p):
    return p / np.linalg.norm(p, axis=1, keepdims=True)


def rock():
    rng = np.random.default_rng(379)
    # Even directions on a sphere. Keep this triangulation while chiselling off planes.
    i = np.arange(1700)
    y = 1 - (i + .5) * 2 / len(i)
    angle = i * np.pi * (3 - np.sqrt(5))
    r = np.sqrt(1 - y * y)
    rays = np.column_stack((r * np.cos(angle), y, r * np.sin(angle)))
    hull = ConvexHull(rays)
    faces = hull.simplices.copy()
    a, b, c = rays[faces].transpose(1, 0, 2)
    reversed_face = (np.cross(b - a, c - a) * a).sum(axis=1) < 0
    faces[reversed_face] = faces[reversed_face, ::-1]

    planes = unit(rng.normal(size=(26, 3)))
    distances = rng.uniform(.69, 1.25, 26)
    p = rays / np.maximum(.88, (np.einsum('ij,kj->ik', rays, planes) / distances).max(axis=1))[:, None]
    for frequency, depth in [(6, .065), (14, .026), (33, .009)]:
        waves = rng.normal(size=(3, 6)) * frequency
        p += rays * depth * np.sin(np.einsum('ij,jk->ik', p, waves)).mean(axis=1, keepdims=True)
    p *= [1, .64, .83]
    p = (p - p.min(axis=0)) / np.ptp(p[:, 0])
    p[:, [0, 2]] -= np.ptp(p[:, [0, 2]], axis=0) * .5
    return glb(p, faces)


def sprig():
    # Eight blades, bent down towards their tips and folded up on either side of the vein.
    points, faces, uv = [], [], []
    for i, tilt in enumerate([18, 34, 60, 42, 71, 29, 54, 23]):
        angle = i * 2.4  # roughly a golden angle
        right = np.array([np.cos(angle), 0., -np.sin(angle)])
        forward = np.array([np.sin(angle), 0., np.cos(angle)])
        length = .16 - .004 * i
        for row in range(7):
            t = row / 6
            turn = np.radians(tilt) + .48 * (.68 - t)
            center = t * np.array([0., np.sin(turn), 0.]) + (t * np.cos(turn) + .03) * forward
            for col in range(5):
                w = col / 4 - .5
                points.append(length * (center + w * right + [0., abs(w) * .24, 0.]))
                uv.append((col / 4, 1 - t))
                if col and row:
                    last = len(points) - 1
                    faces.extend(((last-6, last-1, last), (last-6, last, last-5)))
    return glb(np.array(points), np.array(faces), uv)


def glb(p, faces, uv=None):
    a, b, c = p[faces].transpose(1, 0, 2)
    normals = np.zeros_like(p)
    for corners in faces.T:
        np.add.at(normals, corners, np.cross(b - a, c - a))
    p = p.astype("<f4")
    parts = [p, unit(normals).astype("<f4"), faces.astype("<u2")]
    attributes = {"POSITION": 0, "NORMAL": 1}
    scene = {
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
        "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{"attributes": attributes, "indices": 2}]}],
        "bufferViews": [],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": len(p), "type": "VEC3",
             "min": p.min(axis=0).tolist(), "max": p.max(axis=0).tolist()},
            {"bufferView": 1, "componentType": 5126, "count": len(p), "type": "VEC3"},
            {"bufferView": 2, "componentType": 5123, "count": faces.size, "type": "SCALAR"},
        ]
    }
    if uv is not None:
        attributes["TEXCOORD_0"] = 3
        parts.append(np.array(uv, dtype="<f4"))
        scene["accessors"].append({"bufferView": 3, "componentType": 5126, "count": len(p), "type": "VEC2"})
    data = b""
    for part in parts:
        data += bytes(-len(data) % 4)
        scene["bufferViews"].append({"buffer": 0, "byteOffset": len(data), "byteLength": part.nbytes})
        data += part.tobytes()
    scene["buffers"] = [{"byteLength": len(data)}]
    text = json.dumps(scene, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 4)
    data += bytes(-len(data) % 4)
    return (pack("<4sII", b"glTF", 2, 28 + len(text) + len(data)) +
            pack("<I4s", len(text), b"JSON") + text + pack("<I4s", len(data), b"BIN\0") + data)


if __name__ == "__main__":
    dest = Path(__file__).resolve().parents[1] / "demo/models"
    dest.mkdir(exist_ok=True, parents=True)
    (dest / "natural-rock.glb").write_bytes(rock())
    (dest / "natural-sprig.glb").write_bytes(sprig())
