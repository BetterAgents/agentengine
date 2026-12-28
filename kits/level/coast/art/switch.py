"""A brass switch. The handle turns about local Z from the moon to the sun."""
from math import sin, cos, radians, tau

import numpy as np

from forms import Mesh, X, Y, Z


def plate(mesh, center, profile, sides=56, color=None):
    # Turn the barrel and then mount it looking out of the door.
    work = Mesh()
    work.lathe(np.zeros(3), profile, sides, color)
    v, f, uv, c, n = work.parts[0]
    def stand(a):
        return a[:, [0, 2, 1]] * [1, -1, 1]
    mesh.put(center+stand(v), f, uv, c, stand(n))


def point(a, r, z):
    a = radians(a)
    return sin(a)*r*X + cos(a)*r*Y + z*Z


def switch():
    brass, iron, face, ivory, handle, grip = (Mesh() for _ in range(6))
    origin = np.zeros(3)
    # The door leans in. A compressed gasket keeps a hairline shadow behind the flange.
    plate(iron, origin, [(-.013,.182),(.007,.182),(.011,.176),(.011,.112)], 84)
    plate(brass, origin, [(.005,.184),(.010,.184),(.012,.181),(.013,.178),(.013,.148),
                          (.016,.146),(.020,.146),(.024,.142),(.027,.139),(.027,.134),
                          (.023,.130),(.015,.128)], 84)
    plate(iron, origin, [(.014,.131),(.023,.130),(.023,.125),(.013,.124)], 72)
    face.tube([.007*Z,.016*Z],.128,72,cap=True)
    plate(brass, origin, [(.015,.120),(.017,.1195),(.017,.118),(.015,.118)], 64)
    plate(iron, origin, [(.014,.057),(.031,.056),(.033,.052),(.033,.002)], 52)
    plate(brass, origin, [(.032,.052),(.038,.048),(.038,.041),(.035,.040)], 52)
    # Cast lugs, bolt heads, washers, and the slot in each screw.
    for i in range(12):
        a = 30*i+15
        base = point(a,.162,0)
        d = point(i*312,.006,0)
        iron.tube([base+.012*Z,base+.014*Z],.0115,16,cap=True)
        plate(brass, base, [(.014,.009),(.018,.009),(.020,.007),(.020,.0001)], 14)
        iron.beam(base-d+.020*Z,base+d+.020*Z,.00145,.0007,up=Z)

    # The dial has no text. Twelve divisions lead from a crescent to a sunburst.
    for i in range(49):
        a = -78+i*3.25
        r, w = (.098,.0023) if i%4 == 0 else (.108,.0013)
        ivory.beam(point(a,r,.0165),point(a,.114,.0165),w,.0016,up=Z)
    for a in (-61,61):
        hub = point(a,.080,.017)
        if a > 0:
            ivory.tube([hub-Z*.001,hub+Z*.001],.0085,24,cap=True)
            for j in range(10):
                ivory.beam(hub+point(j*36,.011,0),hub+point(j*36,.016,0),.0018,.0015,up=Z)
        else:
            path = np.linspace(-.64*tau/2,.64*tau/2,25)
            arc = np.array([hub-.0125*cos(k)*X+.0125*sin(k)*Y for k in path])
            ivory.tube(arc,.00016+.0047*np.sin(np.linspace(0,tau/2,len(arc))),7)
    for a in (-119,119):
        arrest = point(a,.091,0)
        iron.tube([arrest+.014*Z,arrest+.040*Z],.009,12,cap=True)
        brass.tube([arrest+.037*Z,arrest+.043*Z],.011,14,cap=True)
    # Two curved reliefs below the spindle.
    for i in range(3):
        wave = np.linspace(-.052,.052,32)
        cord = np.column_stack((wave, -.074-i*.012+.0048*np.cos(wave*131+i*.24), wave*0+.017))
        ivory.tube(cord,.0015,6)
    # All moving parts share one pivot. A long, ridged porcelain grip stands proud of the hub.
    plate(handle, origin, [(.034,.037),(.047,.038),(.053,.034),(.055,.031),(.055,.0001)],44)
    handle.beam([0,-.034,.049],[0,.119,.049],.031,.019,up=Z,cut=.004)
    handle.tube([.059*Z,.067*Z],.015,8,cap=True)
    for x in (-.009,.009):
        handle.tube([[x,.027,.058],[x,.107,.058]],.0028,7)
    axle = .106*Y
    plate(handle,axle,[(.033,.004),(.041,.021),(.057,.021),(.062,.018),(.074,.016)],28)
    plate(grip,axle,[(.070,.015),(.075,.020),(.079,.021),(.088,.020),(.122,.017),
                      (.133,.020),(.140,.016),(.142,.005)],32)
    for i in range(6):
        seat = .086+i*.006
        r = .020-i*.00052
        plate(grip,axle,[(seat-.0015,r),(seat,r+.0008),(seat+.0015,r)],26)
    plate(handle,axle,[(.138,.016),(.143,.016),(.147,.010),(.148,.0001)],28)
    for name, mesh in [('bezel',brass),('casting',iron),('dial',face),('marks',ivory),
                       ('crank',handle),('grip',grip)]:
        mesh.save(name)


if __name__ == '__main__':
    switch()
