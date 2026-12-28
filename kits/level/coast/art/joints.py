"""Projected materials, weathering and simplified solids for procedural stone."""

import meshoptimizer as mo
import numpy as np
from forms import Mesh, normals, unit
from land import ease


def fractured(mesh, paint, crease=0.59):
    """Split the edge at an abrupt change of normal. Keep a soft bevel along it.
    The callback gets positions, smooth normals and colour before the split.
    """
    p = np.vstack([part[0] for part in mesh.parts])
    faces = np.concatenate([part[1] for part in mesh.parts])
    colors = np.vstack([part[3] for part in mesh.parts])
    soft = normals(p, faces)
    a, b, c = p[faces].transpose(1, 0, 2)
    flat = unit(np.cross(b - a, c - a))
    agreement = (soft[faces] * flat[:, None]).sum(axis=2)
    row, corner = np.nonzero(agreement < crease)
    old = faces[row, corner]
    weight = ease(0.28, 0.65, agreement[row, corner])[:, None]
    adjusted = unit(flat[row] + weight * soft[old])
    faces[row, corner] = len(p) + np.arange(len(row))
    colors = paint(p, soft, colors)
    result = Mesh()
    result.put(
        np.vstack([p, p[old]]),
        faces,
        color=np.vstack([colors, colors[old]]),
        n=np.vstack([soft, adjusted]),
    )
    return result


def contact(m, goal, limit):
    """Use the visible surface up to a maximum error in metres."""
    points = np.ascontiguousarray(np.vstack([part[0] for part in m.parts]), np.float32)
    faces = np.ascontiguousarray(
        np.concatenate([part[1] for part in m.parts]).ravel(), np.uint32
    )
    reduced = np.empty_like(faces)
    n = mo.simplify(
        reduced,
        faces,
        points,
        target_index_count=3 * goal,
        target_error=limit,
        options=mo.SIMPLIFY_ERROR_ABSOLUTE,
    )
    assert n >= 3
    used, ix = np.unique(reduced[:n], return_inverse=True)
    shape = Mesh()
    shape.put(points[used], ix)
    return shape
