"""Shell grit and sea grasses along the approach. Keep the path and collision in land.py."""
from math import cos, sin, pi, tau

import numpy as np

from forms import Mesh, X, Y, Z, unit
from grove import card, spread
from land import ease, height, path, slab


def cobble(mesh, rng, px, pz, width, length, angle):
    """Slivers of an old paved track. The top follows the slope, the edge turns back into it."""
    n = 8
    corners = np.array([[-1.,-.6],[-.68,-1.],[.66,-1.],[1.,-.67],
                        [1.,.65],[.78,1.],[-.61,1.],[-1.,.55]])
    ring = corners * rng.uniform(.74,1.04,corners.shape) * [width,length]
    ring = ring @ np.array([[cos(angle), -sin(angle)], [sin(angle), cos(angle)]])
    q = np.vstack([ring, ring*.991, ring*.81, np.zeros((1,2))])
    x,z = px+q[:,0], pz+q[:,1]
    exposed = rng.uniform(.013,.027)
    rim = np.r_[np.full(n,-.05), rng.uniform(-.004,.003,n), rng.uniform(.45,.92,n)*exposed, exposed]
    v = np.stack([x,height(x,z)+rim,z],1)
    f = []
    for j in range(n):
        i = (j+1)%n
        for a in [0,n]:
            f.extend([[a+j,a+j+n,a+i],[a+i,a+j+n,a+i+n]])
        f.append([n*2+j,n*3,n*2+i])
    light = np.repeat([.4,.79,.97],n)
    tint = rng.uniform([.64,.62,.6],[.99,.96,.88])
    mesh.put(v,f,color=np.r_[light,1.][:,None]*tint)


def verge():
    rng = np.random.default_rng(4149)
    u = rng.uniform
    stones, grass, stem, seed, petals = (Mesh() for _ in range(5))
    # Fractured stone on the banks of a worn path. A few wider pieces bridge the middle.
    for z in np.arange(-28.7,-6.25,.395):
        for j in range(-2,3):
            wear = .54+.28*sin(z*.86)+.2*cos(2.19*z+j*.95)-abs(j)*.087
            if u() < wear:
                continue
            x = path(z)+.414*j+u(-.108,.108)
            cobble(stones,rng,x,z+u(-.118,.118),u(.091,.23),u(.067,.192),u(-.43,.95))
    # Farther up the track the smallest loose stones gather just beyond the walking line.
    xz = rng.uniform([-1.74,-29.],[1.74,-7.3],(1540,2))
    z = xz[:,1]
    x = xz[:,0]+path(z)
    y = height(x,z)
    for a,b,c,r in zip(x,y,z,np.abs(xz[:,0])):
        if b<.33 or r<.4 and u()<.7:
            continue
        w = (.015+.094*u()**4)*(.64+.36*ease(.4,1.,r))
        slab(stones,(a,b-.012,c),(w,w*u(.25,.61),w*u(.67,1.53)),rng,12,
             u(0,pi),u(-.42,.42),u(.65,1.),.43)
    stones.save('flags')
    # Cocksfoot on the margins. Salt yellows the seed heads facing the wind.
    rng = np.random.default_rng(729)
    u = rng.uniform
    centers = []
    for i in range(216):
        z = u(-29.65,-6.9)
        side = -1 if i%2 else 1
        dx = u(.95,2.46 if side<0 else 3.45)
        large = u(.18,.62)
        color = rng.choice([[.89,.85,.72],[.93,.98,.88],[1.,1.,1.],[.72,.86,.71]])
        for j in range(rng.integers(8,18)):
            x = path(z)+dx*side+u(-.36,.36)
            centers.append((x,z+u(-.5,.5),large*u(.45,1.06),*color))
    data = np.array(centers)
    x,z = data[:,:2].T
    y = height(x,z)
    width = abs(x-path(z))
    slope = np.hypot(height(x+.08,z)-y,height(x,z+.08)-y)
    for i,(x,z,h,r,g,b) in enumerate(data):
        if y[i] < .29 or slope[i]>.115 or width[i]<.77+.15*cos(z*2.42)+u(-.095,.08):
            continue
        root = np.array([x,y[i]-.052,z])
        shade = np.array([r,g,b])*u(.88,1.08)
        for a in (u(0,pi),u(0,pi)):
            tip = root+h*(X*u(.08,.51)+Y*u(.7,1.)+Z*u(-.17,.17))
            pigment = np.repeat(np.array([.41,.92,1.04]),2)[:,None]*shade
            card(grass, root, tip, spread(a), .015, pigment, .88)
        if i%7:
            continue
        side = spread(u(0,tau))
        end = root+Y*(h*u(.72,1.17))+.078*X
        mid = root*.41+.59*end-.035*side
        stem.tube([root,mid,end], [.0034,.0021,.0014],3)
        if i%3:
            # Salt-combed seed heads. Their bright side still reads against dark rock.
            axis = unit(end-mid)
            seed.tube([end-.004*axis,end+.031*axis,end+.092*axis],[.0045,.008,.0005],4,
                      color=np.array([1.,.9,.65])*u(.6,1.))
        else:
            rad = u(.026,.048)
            for j in range(3):
                axis = spread(pi*j/3)*rad
                tall = Y*rad
                petals.panel(end-axis-tall,end+axis-tall,end+axis+tall,end-axis+tall)
    for name,m in [('bent',grass),('oats',seed),('oat-stem',stem),('bloom',petals)]:
        m.save(name)


def rail():
    """Oak bollards above the exposed edge. Curve the line between the eyes."""
    rng = np.random.default_rng(21)
    u = rng.uniform
    posts, rope, iron, paint = (Mesh() for _ in range(4))
    previous = None
    for j,z in enumerate([-8.05,-10.31,-12.64,-14.74,-16.86,-19.03,-21.36,-23.74,-26.2,-28.15]):
        x = path(z)-u(1.47,1.56)-.68*ease(-12.3,-16.1,z)*ease(-24.5,-20.9,z)
        y = height(x,z)
        foot = np.array([x,y,z])
        # The heads follow the track even where the ground drops.
        up = max(y+.85,height(path(z),z)+.705)+u(-.055,.063)-y
        axis = unit([u(-.085,.04),1.,u(-.069,.063)])
        wood = u(.65,1.)
        r = u(.072,.088)
        def at(t):
            return foot+axis*t
        posts.tube([at(-.45),at(.11),at(up-.018),at(up)], [r*1.29,r*1.15,r,r*.85],
                   12,cap=True,color=wood,seam=u(0,1.34))
        for t in (up-.049,.15):
            k = r*1.07 if t>.42 else r*1.21
            iron.tube([at(t-.037),at(t)], k, 16)
        if j in (0,4,9):
            paint.tube([at(up-.167),at(up-.088)],r*1.08,14)
        hub = at(up-.242)
        # Three visible turns and a seizing.
        around = unit(np.cross(axis,Z))
        across = np.cross(around,axis)
        turns = np.linspace(-3*pi,3*pi,48)
        rope.tube([hub+(cos(t)*around+sin(t)*across)*(r*1.068+.014)+axis*t*.005
                   for t in turns],.016,6,cap=True)
        start = hub+X*(r+.018)
        if previous is not None:
            span = np.linalg.norm(start-previous)
            # Let the lines sag in proportion to their span.
            sag = u(.065,.094)*span
            cord = [previous*(1-t)+start*t-4.*sag*t*(1.-t)*Y for t in np.linspace(0,1,23)]
            rope.tube(cord,.023,7,turns=-13.,seam=u(0,2.))
            for end, neighbor in [(cord[0],cord[1]),(cord[-1],cord[-2])]:
                into = unit(neighbor-end)
                rope.tube([end+into*.053,end+into*.123],.029,8,color=.58,turns=-29.)
        previous = start
    for name,m in [('bollards',posts),('lifeline',rope),('ferrules',iron),('bands',paint)]:
        m.save(name)


if __name__ == '__main__':
    verge()
    rail()
