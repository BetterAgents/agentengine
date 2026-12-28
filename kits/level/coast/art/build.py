"""The tidal crossing and light. Local coordinates let the prefabs work in other levels too."""
from collections import defaultdict
from math import cos, sin, pi, tau
import numpy as np

from forms import Mesh, X, Y, Z, unit


def crossing():
    rng = np.random.default_rng(7162)
    u = rng.uniform
    wood = Mesh(timber=True)
    iron, rope, tar, glass, red, white, piling = (Mesh() for _ in range(7))
    bottom, top = -5.55, 4.85
    for x in (-.665, .665):
        wood.beam([x,.535,bottom], [x,.535,top], .18, .2, color=.74, cut=.012)
    # Mismatched oak planks. Expose the rounded edges, screw heads and old end grain.
    n = 45
    dz = (top-bottom)/n
    for i in range(n):
        a = -.937+u(-.063,.05)
        b = .937+u(-.055,.09)
        z = bottom + (i+.5)*dz
        y = .662+u(-.014,.016)
        wood.beam([a,y,z], [b,y+u(-.013,.013),z+u(-.013,.013)], dz-u(.007,.027), .086,
                  color=u(.78,1.), cut=.01, seam=(u(-3,2), u(0,1.7)))
        for x in [-.665,.665]:
            for off in [-.06,.06]:
                start = np.array([x+u(-.018,.018),y+.036,z+off])
                iron.tube([start,start+Y*.0135],.012,6,cap=True)
    posts = np.linspace(top-.1,bottom+.1,7)
    for index,z in enumerate(posts):
        wood.beam([-.97,.36,z], [.97,.36,z],.23,.16, cut=.013)
        for sign in [-1,1]:
            x = sign*1.045
            where = np.array([x,0,z])
            h = 1.68 + u(-.04,.077)
            if (index,sign) in ((0,1),(3,-1),(6,1)):
                h = 1.82
            piling.tube([where-Y*1.21,where+Y*.4,where+Y*h], [.153,.138,.119], 13, seam=u(0,2), cap=True)
            tar.tube([where-Y*.45,where+Y*.36], [.16,.145], 13)
            for y in (h-.042,.47):
                iron.tube([where+Y*(y-.043),where+Y*y], .127 if y>1 else .142, 14)
            for y in (1.13,1.52):
                # Three turns with the line emerging at its natural tangent.
                wrap = [where + Y*(y+.031*t/tau) + .138*(X*cos(t)+Z*sin(t)) for t in np.linspace(0,3*tau,28)]
                rope.tube(wrap,.018,5)
                if index != len(posts)-1:
                    points = [where + [sign*.108,y+.042-(.144 if y>1.4 else .19)*sin(pi*t),
                                       t*(posts[index+1]-z)] for t in np.linspace(0,1,13)]
                    rope.tube(points,.023,7)
            if index<len(posts)-1:
                wood.beam(where+Y*.4-X*sign*.148,[x-sign*.148,-.29,posts[index+1]],.106,.132, color=.78)
            if h>1.8:
                # A guard over the glass. Rims and a conical cap keep the silhouette clear at a distance.
                iron.lathe(where, [(h,.129),(h+.024,.139),(h+.075,.089),(h+.078,.04)],20)
                glass.lathe(where,[(h+.07,.081),(h+.25,.083)],16)
                iron.lathe(where,[(h+.24,.095),(h+.25,.146),(h+.27,.145),(h+.345,.045),(h+.37,.021),(h+.37,.002)],20)
                for angle in np.arange(5)*tau/5:
                    p = where+.093*(X*cos(angle)+Z*sin(angle))
                    iron.tube([p+Y*(h+.03),p+Y*(h+.26)],.007,5)
    # A canvas life ring with four light straps, its outer grab line and a loose length of rope.
    for side,z in [(-1,4.91),(1,-5.82)]:
        center = [side*1.105,1.16,z]
        # A hanger passes over the head of the post and through the ring.
        post = side*1.045
        for offset in (-.047, .047):
            p = post + offset
            rope.tube([[p,1.56,z-.125], [p,1.64,z-.06], [p,1.62,z+.068], [p,1.49,z+.106],
                       [p,1.39,z+.067], [p,1.385,z-.023], [p,1.53,z-.11]], .014, 7)
        for j in range(8):
            material = white if j%2 else red
            a = (j//2)*tau/4
            start,end = (a+.36,a+tau/4) if j%2==0 else (a,a+.36)
            material.tube([center+.318*(X*cos(t)+Y*sin(t)) for t in np.linspace(start,end,12)],.075,14,cap=True)
            r = .418
            rope.tube([center+r*(X*cos(t)+Y*sin(t)) for t in np.linspace(start,end,12)],.013,5)
            if j%2==1:
                p = center+.315*(X*cos(a)+Y*sin(a))
                rope.tube([p-.08*Z,p-.09*Z+(p-center)*.25,p+(p-center)*.35,p+.06*Z],.02,7)
    for i in range(3):
        line = []
        for t in np.linspace(0,tau*3.75,90):
            radius = .228-.0038*t
            line.append([1.02+radius*cos(t),.697+.037*i+.0014*t,5.22+radius*sin(t)])
        rope.tube(line, .022,6)
    for name, part in [('planks',wood),('iron',iron),('line',rope),('tar',tar),('lamps',glass),
                       ('canvas',red),('straps',white),('piling',piling)]:
        part.save(name)


def tower():
    m = defaultdict(Mesh)
    plaster, paint, metal, lens, wood, bronze = [m[k] for k in ('lime','paint','rail','lens','doors','copper')]
    wood.timber = True
    def spin(mesh, pairs, n=64):
        mesh.lathe(np.zeros(3), pairs, n)
    def at(a, r, h):
        return r*(sin(a)*X+cos(a)*Z)+h*Y
    # Separately turned mouldings and worn horizontal mortar courses.
    spin(metal, [(-.72,1.96),(.25,1.96),(.32,1.87),(.38,1.87),(.41,1.78)])
    for i in range(27):
        y = .365+.305*i
        r = 1.79-.074*y
        stone = paint if 12<=i<19 else plaster
        spin(stone, [(y,r-.018),(y+.013,r),(y+.297,r-.021),(y+.306,r-.041)])
    spin(plaster,[(8.57,1.15),(8.71,1.32),(8.82,1.52),(8.89,1.55)])
    spin(metal, [(8.85,1.17),(8.85,1.91),(8.9,1.95),(9.06,1.95),(9.06,.84)])
    spin(paint,[(9.,1.12),(9.48,1.12),(9.57,1.18),(9.64,1.18),(9.65,.47)])
    spin(metal,[(9.61,1.06),(9.73,1.02),(9.73,.86)])
    spin(m['lamp'], [(9.63,.45),(9.93,.51),(10.2,.56),(10.43,.5),(10.65,.41),(10.79,.37)],32)
    for y in np.arange(9.8, 10.7, .11):
        spin(bronze, [(y,.575),(y+.018,.583),(y+.036,.577),(y+.054,.565)],28)
    spin(metal,[(10.765,.94),(10.80,1.2),(10.92,1.26),(10.99,1.06)])
    spin(paint,[(10.983,1.14),(11.29,.962),(11.5,.743),(11.69,.412),(11.76,.12)])
    spin(bronze,[(11.74,.148),(11.84,.136),(11.9,.033),(12.77,.017),(12.82,.002)],16)
    for i in range(26):
        a = tau*i/26
        metal.tube([at(a,1.855,9.),at(a,1.855,10.02)],.028,7)
        if i%2:
            metal.tube([at(a,1.23,8.18),at(a,1.86,8.88)],.065,7)
            metal.tube([at(a,1.,9.6),at(a,1.,10.84)],.033,7)
            metal.tube([at(a,1.,9.68),at(a+tau/13,1.,10.82)],.018,6)
    for y in (9.15,9.53,10.):
        metal.tube([at(a,1.852,y) for a in np.linspace(0,tau,53)],.027 if y<10 else .046,8)
    # Entry and each lamp opening are backed by a dark frame. The rectangle follows the wall batter.
    def opening(a, h, w, depth, door):
        side = at(a+pi/2,1.,0.)
        def point(x,y,z=0.):
            return at(a,1.8-.074*(h+y)+z,h+y)+side*x
        metal.beam(point(0,0),point(0,depth),2*w+.15,.22,up=at(a,1,0),cut=.026)
        if door:
            for i in range(7):
                x = w*(2*i/7-6/7)
                wood.beam(point(x,0,.125),point(x,depth-.035,.125),2*w/7-.008,.06,up=at(a,1,0),cut=.008,
                          seam=(i*.627, i*.095))
            for y in (.29,depth-.28):
                bronze.beam(point(-w,y,.16),point(w-.14,y,.16),.04,.094,cut=.007)
                for x in (-w+.065, -.13, w-.21):
                    metal.tube([point(x,y,.17),point(x,y,.192)],.015,7,cap=True)
            # An oil lamp over the lock, with a small brass lever and a toothed escutcheon.
            x = w-.17
            metal.beam(point(x,.702,.16),point(x,1.063,.16),.153,.034,up=at(a,1,0),cut=.014)
            bronze.beam(point(x-.225,.892,.25),point(x,.88,.25),.04,.032,cut=.01)
            for y in (.729,1.036):
                bronze.tube([point(x,y,.172),point(x,y,.187)],.012,8,cap=True)
            center = point(.0,depth+.196,.291)
            metal.lathe(center, [(-.102,.09),(-.073,.075),(-.056,.06)], 16)
            lens.lathe(center,[(-.056,.059),(.071,.059)],16)
            metal.lathe(center,[(.071,.122),(.142,.044),(.157,.002)],16)
            bronze.tube([point(w-.17,.88,.16),point(w-.17,.88,.25)],.053,14,cap=True)
        else:
            lens.panel(point(-w,0,.12),point(w,0,.12),point(w,depth,.12),point(-w,depth,.12))
            metal.beam(point(0,0,.132),point(0,depth,.132),.05,.05)
            metal.beam(point(-w,depth*.46,.13),point(w,depth*.46,.13),.05,.05)
        for sign in (-1,1):
            plaster.beam(point(sign*(w+.087),0,.063),point(sign*(w+.087),depth,.063),.145,.236,
                         up=at(a,1,0),cut=.02)
        for y in (0.,depth):
            plaster.beam(point(-w-.193,y,.074),point(w+.193,y,.074),.41,.157,cut=.016)
    opening(0.,.205,.502,2.14,True)
    for i in range(3):
        for a in [0.,pi/2,pi,3*pi/2]:
            opening(a,3.04+i*1.97,.205,.69,False)
    for i in range(3):
        plaster.beam([-.92,-.02-.08*i,2.07+.255*i],[.92,-.02-.08*i,2.07+.255*i],.348,.47,cut=.027)
    for name, mesh in m.items():
        mesh.save(name)


if __name__ == '__main__':
    crossing()
    tower()
