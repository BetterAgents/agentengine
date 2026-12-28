"""Repack the three Poly Haven models named in kit.toml.

Run python art/stone.py SOURCES TIDY with numpy and meshoptimizer. SOURCES has one
folder per model, with the original textures, binary and glTF. TIDY is the example
of agentengine-animation. No part of authoring runs when a game uses the kit.
"""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import meshoptimizer as mo
import numpy as np


def cliff(src, work):
    # Keep each UV island attached to its own side of a seam while decimating the large scan.
    data = json.loads(src.read_text())
    raw = (src.parent/data['buffers'][0]['uri']).read_bytes()
    buffers = data['bufferViews']
    items = data['accessors']
    prim = data['meshes'][0]['primitives'][0]

    def read(i):
        a = items[i]
        view = buffers[a['bufferView']]
        dt = {5125: '<u4', 5126:'<f4'}[a['componentType']]
        return np.frombuffer(raw, dt, view['byteLength']//4, view.get('byteOffset',0)).reshape(a['count'],-1)

    points = read(prim['attributes']['POSITION'])
    before = read(prim['indices']).ravel()
    dest = np.empty_like(before)
    count = mo.simplify(dest, before, points, target_index_count=3*67000, target_error=.006)
    used, f = np.unique(dest[:count], return_inverse=True)
    packed = bytearray()
    for i,a in enumerate(items):
        buf = (f.astype('<u4') if i == prim['indices'] else read(i)[used])
        a['count'] = len(buf)
        view = buffers[a['bufferView']]
        view.update(byteOffset=len(packed),byteLength=buf.nbytes)
        packed.extend(buf.tobytes())
    data['buffers'] = [dict(uri='stone.bin', byteLength=len(packed))]
    for im in data['images']:
        dst = work/im['uri']
        dst.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(src.parent/im['uri'],dst)
    (work/'stone.bin').write_bytes(packed)
    path = work/'stone.gltf'
    path.write_text(json.dumps(data))
    return path


def make(src, tool):
    out = Path(__file__).resolve().parents[1]/'assets/models/headland'
    out.mkdir(parents=True, exist_ok=True)
    files = [('rock_moss_set_01','2k','stones',1536), ('rock_face_02','2k','face',1536),
             ('coastal_cliff_04','4k','bluff',2048)]
    with tempfile.TemporaryDirectory() as tmp:
        for name, size, target, texture in files:
            source = src/name/f'{name}_{size}.gltf'
            if target == 'bluff':
                source = cliff(source, Path(tmp))
            subprocess.run([tool,source,'--out',out/(target+'.glb'),'--texture',str(texture),
                            '--ground','false','--center','false','--merge','false','--turn','0'],check=True)


if __name__ == '__main__':
    make(Path(sys.argv[1]).absolute(), Path(sys.argv[2]).absolute())
