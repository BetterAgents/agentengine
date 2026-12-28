"""The envelope, suspension lines and empty gondola. Python 3 and NumPy."""
from math import cos, sin, tau
from pathlib import Path
import sys

# Use the same vertex colours and GLB writer as the buildings.
here = Path(__file__).resolve()
sys.dont_write_bytecode = True
sys.path.insert(0, str(here.parents[3] / "level/wayside/art"))
import make

make.DEST = here.parents[1] / "game/assets/models"
m = make.Model()
X, Y, Z = make.X, make.Y, make.Z
rows = [(.81, .29), (1.22, .4), (2.12, 1.19), (2.64, 1.38),
        (3.32, 1.35), (3.8, 1.04), (4.08, .61), (4.17, .14)]
for i in range(12):
    a = tau * i/12
    b = tau * (i+1)/12
    for p, q, swell in ((a, (a+b)*.5, (1, 1.085)), ((a+b)*.5, b, (1.085, 1))):
        u = (X*cos(p) + Z*sin(p))*swell[0]
        v = (X*cos(q) + Z*sin(q))*swell[1]
        for (y, r), (h, t) in zip(rows, rows[1:]):
            color = make.red if i % 2 else make.chalk
            m.face([Y*y+u*r, Y*h+u*t, Y*h+v*t, Y*y+v*r], color)
m.lathe(Y*4.17, [(0, .18), (.08, .092)], make.gold)
m.lathe(Y*.79, [(0, .32), (.085, .32)], make.slate)
m.box(Y*.18, [.58, .36, .53], make.cedar)
m.box(Y*.35, [.62, .084, .59], make.dark)
for x in (-1, 1):
    for z in (-1, 1):
        corner = X*x + Z*z
        m.beam(Y*.36 + corner*.25, Y*1.22 + corner*.21, .026, .026, make.dark)
m.save("balloon")
