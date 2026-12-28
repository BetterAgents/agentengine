"""The watchman's hut, a reusable gable on stone piers. Door and windows face -Z."""
from math import cos, sin, pi
import numpy as np

from forms import Mesh, X, Y, Z, unit


def hut():
    rng = np.random.default_rng(6201)
    u = rng.uniform
    panel, door, trim = (Mesh(timber=True) for _ in range(3))
    frame, light, slate, base, iron, rope = (Mesh() for _ in range(6))
    # Batter at the foot of the wall. Separate stone courses hide changes in the level of the beach.
    for i in range(10):
        a = -.134 - .224*i
        base.beam([-1.993,a,0],[1.993,a,0],3.925, .24,cut=.019,color=u(.65,.92))
    for side in (-1,1):
        # Shiplap, with a shadow line between boards. On the gable ends each course shortens.
        for n in range(24):
            y = n*.156 + .079
            span = 1.883 - max(0., y-2.31) / .68
            if span < .05:
                continue
            a = np.array([-span,y,1.816*side])
            panel.beam(a, a+X*span*2, .134,.17, up=Y+Z*.078*side,cut=.007,
                       seam=(u(),u()),color=u(.72,1.))
            if n < 15:
                a = np.array([1.833*side,y,-1.844])
                panel.beam(a, a+Z*3.688,.137,.17,up=Y+X*.078*side,cut=.007,
                           seam=(u(),u()),color=u(.76,1.))
        # Deep green folded zinc roofing, standing seams, bargeboards and a ridge cap.
        peak = Y*3.667
        heel = Y*2.166 + X*2.218*side
        outward = unit(X*side*.68 + Y)
        slate.beam(peak, heel, 4.593,.12,up=outward,cut=.008)
        for z in np.linspace(-2.27,2.27,17):
            p = Z*z + outward*.073
            slate.beam(peak+p,heel+p,.041,.056,up=outward,color=u(.58,.79),cut=.007)
        trim.beam(heel-Z*2.31, heel+Z*2.31, .077,.19,cut=.008)
        for sign in (-1,1):
            p = Z*2.31*sign
            trim.beam(peak+p,heel+p,.104,.177,up=outward,cut=.013)
            trim.beam([1.85*side,0,sign*1.854],[1.85*side,2.394,sign*1.854],.173,.163,cut=.011)
            # An eave bracket.
            trim.beam([1.85*side,1.74,sign*1.854],[2.1*side,2.18,sign*2.19],.081,.081,cut=.006)
        for z in (-1.42,-.8,-.35,.35,.8,1.42):
            panel.beam(peak+Z*z-Y*.147,heel+Z*z-Y*.147,.09,.102,up=outward)
    slate.tube([Y*3.68-2.36*Z,Y*3.68+2.36*Z],.129,12,cap=True)
    for y,r in ((3.1,.27),(3.87,.32),(3.97,.31)):
        base.beam([1.15,y,.73],[1.15,y+(1.13 if y<3.5 else .21),.73],2*r,2*r,cut=.024)
    iron.tube([[1.15,4.12,.73],[1.15,4.62,.73]],.162,16,cap=True)
    iron.tube([[1.15,4.59,.73],[1.15,4.68,.73]],[.22,.11],16,cap=True)
    # The west door. Tarnished strap hinges and a lever on a round spindle.
    for i in range(7):
        x = -.69 + (i-3)*.138
        door.beam([x,.047,-1.913],[x,2.02,-1.913],.134,.095,cut=.007,seam=(u(),u()))
    for x in (-1.236,-.144):
        trim.beam([x,0,-1.939],[x,2.031,-1.939],.124,.157,cut=.009)
    for y in (.013,2.034):
        trim.beam([-1.35,y,-1.971],[-.033,y,-1.971],.175,.123,cut=.011)
    for y in (.255,1.713):
        iron.beam([-.13,y,-1.98],[-.92,y,-1.98],.029,.071,cut=.009)
        for x in (-.19,-.34,-.64,-.89):
            iron.tube([[x,y,-1.99],[x,y,-2.014]],.02,6,cap=True)
    iron.tube([[-1.044,.98,-1.96],[-1.044,.98,-2.067]],.046,12,cap=True)
    iron.beam([-1.044,.98,-2.067],[-.89,.98,-2.067],.033,.033,cut=.009)
    for n in range(2):
        a = np.array([-1.36, -.12-.21*n,-2.163-.318*n])
        base.beam(a,a+X*1.325,.38,.304,cut=.02)
    # Each window has a sill and a frame with a light inside.
    def window(center, n, x, y):
        side = np.cross(n,Y)
        frame.beam(center-Y*(y+.07),center+Y*(y+.07),2*x+.14,.083,up=n)
        spot = center+n*.047
        light.panel(spot-side*x-Y*y,spot-side*x+Y*y,spot+side*x+Y*y,spot+side*x-Y*y)
        place = center+n*.09
        for i in (-1,0,1):
            p = place+side*x*i
            trim.beam(p-Y*y,p+Y*y,.04 if i==0 else .087,.081,up=n,cut=.006)
            p = place+Y*y*i
            trim.beam(p-side*(x+.102),p+side*(x+.102),.21 if i<0 else .096,
                      .037 if i==0 else .088,cut=.007)
    window([.888,1.312,-1.924],-Z,.436,.438)
    window([.014,2.816,-1.914],-Z,.205,.239)
    window([-1.952,1.33,0],-X,.427,.446)
    window([1.952,1.33,0],X,.49,.442)
    window([0,1.33,1.916],Z,.566,.45)
    # Two oars propped by the front window, and coils of line on a hook.
    for sign in (-1.,1.):
        origin = np.array([1.493+sign*.09,-.189,-2.287])
        a = unit(Y+X*(sign*.19)+Z*.123)
        panel.tube([origin,origin+a*1.575],.032,10,cap=True)
        panel.beam(origin+a*1.525,origin+a*2.05,.155,.041,up=Z,cut=.016)
    iron.tube([[.194,1.684,-1.92],[.194,1.684,-2.076]],.024,8)
    for j in range(5):
        z = -1.982-j*.021
        rope.tube([[.194+cos(t)*u(.156,.165),1.353+sin(t)*u(.31,.322),z]
                   for t in np.linspace(0,pi*2,45)],.015,6)
    for name, mesh in zip(('clapboard','red','trim','frame','window','slate','sill','hardware','coils'),
                          (panel,door,trim,frame,light,slate,base,iron,rope)):
        mesh.save('hut-'+name)


if __name__ == '__main__':
    hut()
