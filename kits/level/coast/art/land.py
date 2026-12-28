"""The path and the stone around it. The collision and plant placement use the same height."""
from collections import defaultdict
from functools import lru_cache
from math import cos, pi, sin

import numpy as np
from scipy.spatial import ConvexHull

from forms import Mesh, grid, unit


def smooth(a):
    a = np.clip(a, 0., 1.)
    return a*a*(3.-2.*a)


def ease(a, b, x):
    return smooth((x-a)/(b-a))


def path(z):
    return (7.8*ease(-6., -32., z) + 1.12*np.sin(.39*(z+6))*ease(-6., -10., z)*ease(-31., -23., z)
            - 1.9*ease(10., 18., z))


def height(x, z):
    """A spine rising out of a sheltered beach. The walkway spans a notch in it."""
    u = x-path(z)
    r = np.abs(u)
    coast = np.sin(1.6*x + .78*z) + .57*np.sin(2.1*z-.43*x)
    seam = .71*np.cos(x*4.2+.9*z) + .35*np.sin(7.7*z+x*3.18) + .26*np.sin(9.4*x+12.9*z)
    rough = .17*coast + .13*np.sin(.65*z-1.72*x) + .062*seam
    ridge = 4.12*ease(-7., -31., z)
    road = .62 + ridge + .45*ease(10., 20., z) + .065*np.cos(.85*z)
    road += .022*seam + rough*ease(.78, 3.7, r)
    # Water at each side of the headland. Leave a beach around the bend.
    beach = .8*np.sin(z*.48) + .77*np.cos(z*.77)
    left = 1.-ease(1.25, 5.2, -u+.54*beach)
    right = 1.-ease(4.2, 11.5, u+beach)
    neck = 1.-.94*ease(5.9, 1.25, z)*ease(-6.5, -2.3, z)*ease(5.7, 1.1, u+rough)
    road += ease(1.4, 6., u)*(.43 + .43*np.cos(.43*z) + .25*coast + 1.71*ease(-5., 7., z))
    back = 1.-ease(-35., -40., z+.52*np.sin(1.6*x))
    foot = 1.-ease(17., 22., z)
    flat = .14*np.sin(.77*x-.66*z) + .27*rough - .42 - .25*ease(3., 6.4, r)
    flat -= 1.75*ease(6.5, 10., -u) + 1.24*ease(-36., -46., z)
    flat -= ease(9., 15., u) + ease(17., 23., z)
    y = flat + (road-flat)*left*right*back*foot*neck
    # A level pad where the light stands and two firm abutments.
    pad = np.hypot(x-7.8, z+32.)
    y += (4.76-y)*ease(4.8, 2.7, pad)
    for end in (4.85, -5.55):
        y += (.665-y)*ease(1.64, .87, r)*ease(1.8, .085, np.abs(z-end))
    return y


def shore():
    x = np.r_[-17, -15, -13, -11, -10, -9, -8.4, -7.9, -7.5, np.arange(-7.2, 13., .16),
              np.arange(13.16, 19.6, .26), 20., 21., 23., 26.]
    z = np.r_[-46., -43., -41., -40.4, np.arange(-40., -17., .24), np.arange(-17., 16., .145),
              np.arange(16., 22., .25), 23., 24.]
    xx, zz = np.meshgrid(x, z)
    # Break the regular silhouettes of the cells, without moving an edge past a neighbour.
    rng = np.random.default_rng(1625)
    xx += rng.uniform(-.042, .042, xx.shape)
    zz += rng.uniform(-.042, .042, xx.shape)
    y = height(xx, zz)
    r = np.abs(xx - path(zz))
    trail = ease(1.54, .46, r+.19*np.sin(xx*3.7+zz*1.9)+.24*np.sin(zz*.9))
    trail *= .85 + .13*np.sin(zz*2.5 - xx)
    sand = .8*ease(.82, .24, y)
    slate = .87*ease(1.05, 2.66, r)*(.65+.35*np.cos(zz*2.51+xx*1.5))
    # RGB is path, shore, cliff. A normalized byte palette avoids a linear to sRGB conversion.
    colors = np.stack([trail, sand, slate], axis=2).reshape(-1, 3)
    v = np.stack([xx, y, zz], axis=2)
    ground = Mesh()
    ground.put(v, grid(len(x), len(z))[:, ::-1], color=colors)
    ground.save('beach')


@lru_cache(None)
def sphere(n):
    # A unit sphere sampled with a Fibonacci spiral. Cache the triangulation for each size.
    a = np.arange(n)
    h = (2.*a + 1.)/n - 1.
    angle = a * (np.pi * (3.-np.sqrt(5)))
    ring = np.sqrt(1.-h*h)
    p = np.column_stack([ring*np.sin(angle), h, ring*np.cos(angle)])
    f = ConvexHull(p).simplices.copy()
    a, b, c = p[f].transpose(1, 0, 2)
    wrong = np.sum(a*np.cross(b-a, c-a), axis=1) < 0
    f[wrong] = f[wrong, ::-1]
    return p, f


def slab(mesh, where, radii, rng, count, yaw=0., tilt=.08, shade=1., smoothness=.12):
    """A wedge delimited by two bedding planes and oblique fractures. Cut before scaling."""
    p, f = sphere(count)
    axes = unit(rng.normal(size=(13, 3)))
    d = rng.uniform(.76, 1.22, size=len(axes))
    dot = np.maximum(np.max(np.einsum('ij,kj->ik', p, axes)/d, axis=1), np.max(np.abs(p)*[.96, 1.15, .99], axis=1))
    v = p / (smoothness + (1.-smoothness)*dot[:, None])
    veins = np.sin(np.einsum('ij,jk->ik', v, rng.uniform(-16., 16., size=(3, 4))))
    rough = np.einsum('ij,j->i', veins, [.017, .029, .043, .023])
    bed = np.sin(v[:, 1]*16. + v[:, 0]*2.7 + v[:, 2]*1.8)
    # Fine horizontal beds survive the main break. The narrower fractures open
    # in flat faces as well as the outline. Do not disturb the small shingle.
    if count >= 72:
        x, y, z = v.T
        joint = 6.5*x + 4.4*z - 1.9*y + .62*np.sin(z*5.2+x)
        seam = np.exp(-18.*np.sin(joint)**2)
        ledge = np.sin(17.3*y+3.1*x+2.8*z+.78*np.cos(x*4.2-z*3.6))
        rough += .029*ledge - .084*seam
        rough += .021*np.sin(31*x-21*z+41*y)*np.cos(22*x+31*y)
    v *= 1. + (rough+.027*bed)[:, None]
    v *= radii
    v[:, 1] += tilt*v[:, 0] + rng.uniform(-.055, .055)*v[:, 2]
    v[:, [0, 2]] = np.einsum('ij,jk->ik', v[:, [0, 2]], [[cos(yaw), -sin(yaw)], [sin(yaw), cos(yaw)]])
    # Dark at contact and in the seams.
    grey = shade*(.74+.23*ease(-.56, .34, p[:, 1])+.035*bed + .27*rough)
    hue = rng.uniform([.94, .93, .88], [1.04, 1., 1.035])
    pigment = grey[:, None]*hue
    if count >= 72:
        x, y, z = (v+where).T
        wet = 1.-ease(.04,.41,y+.045*np.sin(x*9.7+z*4.31))
        run = .055*np.sin(z*7+x*5.1+3.*np.sin(y*3.7+x))+.042*np.sin(x*11.3+z*5.9)
        pigment *= (1.+run-.18*seam-.19*wet)[:,None]
        pigment += (wet*.029)[:,None]*[.55,1.,.55]
    mesh.put(v+where, f, color=pigment)


def islands(mesh):
    """Two weathered ridges across the bay. Break the horizon up on several scales."""
    for n, (radius, amplitude) in enumerate(((98., 15.), (158., 26.))):
        angle = np.linspace(-np.pi, np.pi, 613)
        a, t = np.meshgrid(angle, np.linspace(-1., 1., 13))
        skew = a+.035*t*np.sin(13*a+n)
        h = .84 + .19*np.sin(7*skew+4*n)+.125*np.cos(18*skew-6*n)
        h += .099*np.cos(32*skew-7*n)+.066*np.sin(79*skew)+.03*np.cos(196*skew)
        h *= ease(.05, .32, np.abs(a+.253))
        h *= .58+.36*np.sin(5*a-2*n)
        h *= .85+.15*np.sin(19*a)
        h += .086*np.sin(17*skew+4*t)*np.cos(36*a-6*t) + .048*np.cos(124*skew + 14*t)
        h = amplitude*h*(1.-np.abs(t)**1.32)-2.6
        d = radius+24*t+8.*np.sin(12*a+3*n)+3.*np.sin(33*a)+1.7*np.cos(93*skew)
        mesh.put(np.stack([d*np.sin(a), h, -d*np.cos(a)], 2),
                 grid(a.shape[1], a.shape[0]), color=[.67, .77, .73])


def rocks():
    rng = np.random.default_rng(8692)
    u = rng.uniform
    m = defaultdict(Mesh)
    # The high stacks sit on submarine shelves. Expose broken ledges, with the bottom wider than the crown.
    stacks = [(-34, -67, 5.4, 14.7), (-43, -64, 4.1, 6.1), (-35, -36, 6.2, 5.7),
              (-58, -18, 12., 10.), (-56, -5, 8., 14.), (-24, 4., 4., 4.), (-39, 25., 8., 9.),
              (-18, 35., 5., 7.), (20., -58., 5., 13.), (34., -38., 4., 7.),
              (53., -25., 17., 28.), (42., 14., 15., 23.), (20., 42., 9., 11.)]
    for x, z, width, high in stacks:
        for i in range(36):
            a = i*2.4
            r = (i/35)**.61
            w = width * u(.13, .41) * (1.26-.6*r)
            h = high * u(.47, 1.) * (1.-.89*r*r)*(1.-.27*r*cos(a))
            slab(m['stacks'], (x+width*r*cos(a), h*.32-.85, z+width*r*sin(a)), (w, h*.86, w*1.34),
                 rng, 171 if i < 5 else 64, u(-.54, .16), u(.39,.83), u(.49,.91))
    islands(m['stacks'])
    rng = np.random.default_rng(421)
    u = rng.uniform
    # Faces of the headland, split into sections so that the renderer can drop most of it up close.
    for side in (-1, 1):
        z = -36.
        while z < 18.:
            far = z < -13.
            x = path(z) + side*(u(2.65, 4.4) if side == -1 else u(4.65, 6.4))
            if side == 1 and -16. < z < 16.:
                x = u(5.7, 7.55)
            base = height(x, z)
            cliff = (side == 1 and -19 < z < 18) or z > 12.
            if (side < 0 and -8.8 < z < 8.3) or (side < 0 and 8.3 < z < 12. and x < -3.7):
                z += 1.47
                continue
            high = .28 + (u(.2, 1.4) if cliff else u(.12, .54))
            high += max(0., base)
            group = ('north' if far else 'cove' if z < 6.3 else 'ridge')
            for i in range(7):
                w = u(.48, 1.43)*(1.35 if cliff else .93)
                deep = u(.48, 1.4)
                top = high * (1.-.124*i) + u(-.15, .24)
                dx = side*i*.35 + u(-.27, .27)
                if side == 1 and cliff:
                    dx *= -1
                    w = min(w, max(.3, x+dx-path(z)-1.25))
                if abs(x+dx-path(z)) < w+1.04:
                    continue
                h = min(u(.43, 1.15) if not cliff else u(.8, 2.6), max(.33, top+.27))
                slab(m[group], (x+dx, top-h*.9, z+u(-.6,.6)), (w, h, deep), rng,
                     125 if far else 163, u(-.55, .3), u(-.16, .27), u(.72, 1.))
                if top-h*1.4> -.5:
                    slab(m[group], (x+dx, (top-h*1.25)*.43-.61, z), (w*1.15, max(1.,(top-h)*.71+1.), deep*1.1),
                         rng, 42, u(-.35, .47), .06, u(.55, .84))
            z += u(.7, 1.32)
    # Wave-worn reef out towards the horizon. Leave a gap to reflect the sun through.
    for x,z,w,h in [(-6.,3.,1.8,1.26),(-9.,1.2,2.1,1.54),(-12.,-10.,2.3,1.1),(-8.,-13.,.98,.6),
                    (-3.25,-4.,.82,.61),(-7.,10.,2.2,2.43),(-16.,8.,1.75,1.6),(2.66,-1.3,.93,.91),
                    (-2.45, 7.8, .95, .75),(-3.2,8.3,.82,1.12),(2.55,7.5,.83,1.23),(-1.9,-9.,.85,.98)]:
        for i in range(14):
            a = 2.4*i
            r = (i/14)**.57
            b = w*u(.45, .95)*(1.-.65*r)
            t = h*(1.-r*r)*u(.58,1.)
            slab(m['reef'], (x+r*w*cos(a), t*.24-.15, z+r*w*sin(a)), (b,t*.8+.19,b*1.43), rng,
                 (816 if b>.99 else 345) if i < 5 else 87, u(-.5, .34), u(.09,.32), u(.72, .95))
    # Shell gravel. Cluster it on the high-water line and leave the walking track open.
    x = rng.uniform(-5.4, 7., 5300)
    z = rng.uniform(-15., 14., len(x))
    y = height(x, z)
    for a,b,c in zip(x,y,z):
        r = abs(a-path(c))
        if b < -.85 or b>1.9 or (r<1.1 and (-6.3 < c < 5.2)):
            continue
        w = .014+.28*u()**3.5
        w *= .14+.86*ease(.64, 2.15, r)
        if w<.027 and (c<1. or u()<.52):
            continue
        h = w*u(.36,.9)
        slab(m['cobbles' if b<.26 else 'shingle'], (a,b-h*.36-.008,c), (w,h,w*u(.6,1.5)), rng,
             14 if w < .08 else 28 if w<.22 else 65, u(0,pi), u(-.18,.25), u(.57,1.08), u(.24,.97))
    for name, mesh in m.items():
        mesh.save(name)


if __name__ == '__main__':
    shore()
    rocks()
    print('eye ground', height(0., 10.))
