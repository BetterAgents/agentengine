"""Cheap collision geometry for the finished models. Run last, with NumPy and meshoptimizer."""
import json
from pathlib import Path
import struct
import meshoptimizer as mo
import numpy as np
from forms import Mesh


def parts(name, goal, tolerance):
    path = Path(__file__).resolve().parents[1]/'assets/models/headland'/(name+'.glb')
    data = path.read_bytes()
    end = 20 + struct.unpack('<I', data[12:16])[0]
    doc = json.loads(data[20:end])

    def read(i, dim):
        a = doc['accessors'][i]
        v = doc['bufferViews'][a['bufferView']]
        dt = {5123: '<u2', 5125: '<u4', 5126: '<f4'}[a['componentType']]
        assert v.get('byteStride', dim*np.dtype(dt).itemsize) == dim*np.dtype(dt).itemsize
        start = end+8+v.get('byteOffset', 0)+a.get('byteOffset', 0)
        return np.frombuffer(data, dt, a['count']*dim, start).reshape(-1, dim)

    for index, mesh in enumerate(doc['meshes']):
        part = mesh['primitives'][0]
        points = read(part['attributes']['POSITION'], 3)
        # Weld material and UV seams. Each loose stone uses the origin of its own node.
        p, table = np.unique(points, axis=0, return_inverse=True)
        before = table.ravel()[read(part['indices'], 1).ravel()].astype('uint32')
        dest = np.empty_like(before)
        error = np.zeros(1, np.float32)
        count = mo.simplify(dest, before, p, target_index_count=3*goal, target_error=tolerance,
                            options=mo.SIMPLIFY_ERROR_ABSOLUTE, result_error=error)
        used, f = np.unique(dest[:count], return_inverse=True)
        result = Mesh()
        result.put(p[used], f)
        suffix = '-'+str(index+1) if len(doc['meshes'])>1 else ''
        print(f'{len(before)//3:7} faces, estimated error {error[0]:.3f} m →', end=' ')
        result.save('contact-'+name+suffix)


if __name__ == '__main__':
    parts('beach', 15000, .021)
    for kind in ('reef', 'north', 'ridge', 'cove'):
        parts(kind, 4350, .18)
    parts('face', 2180, .018)
    parts('bluff', 4700, .25)
    parts('stones', 482, .037)
