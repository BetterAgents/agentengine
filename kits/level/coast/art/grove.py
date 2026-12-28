"""Swept shore pines and a dune sward. Run with Python, NumPy, SciPy and Pillow."""
from collections import defaultdict
from math import sin, cos, pi, tau
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

from forms import Mesh, X, Y, Z, unit
from land import height, path, ease

out = Path(__file__).resolve().parents[1]/'assets'
texture = out/'textures/headland'


def spread(a):
    return X*cos(a)+Z*sin(a)


def pigment(base, light):
    return tuple(np.clip(np.array(base)*light, 0., 255.).astype(int)) + (255,)


class Brush:
    def __init__(self, size):
        self.size = size
        self.canvas = Image.new('RGBA', [size*3]*2, (0,0,0,0))
        self.draw = ImageDraw.Draw(self.canvas)

    def tip(self, start, end, half, arc, color):
        f = (end-start)/np.linalg.norm(end-start)
        side = np.array([-f[1],f[0]])
        h = .5*(start+end)+arc*side
        self.polygon([start-side*half*.3,h-side*half,end,h+side*half,start+side*half*.3],color)

    def polygon(self, points, color):
        self.draw.polygon([tuple(p) for p in np.array(points)*(self.size*3)],fill=color)

    def save(self, name):
        texture.mkdir(exist_ok=True, parents=True)
        # The loader makes coverage-preserving mips during the build.
        self.canvas.resize([self.size]*2,Image.Resampling.LANCZOS).save(texture/(name+'.webp'),
                                                                        lossless=True,method=6)


def needles():
    """One pine shoot, its branchlets and the cones at their forks. Stem at bottom centre."""
    rng = np.random.default_rng(11232)
    u = rng.uniform
    brush = Brush(512)
    def twig(p, angle, length, thickness, level, hue):
        direction = np.array([sin(angle),-cos(angle)])
        end = p+length*direction
        brush.tip(p,end,thickness,.002,pigment((96,65,48),hue))
        n = [21, 14, 5][level]
        for j in range(n):
            t = (.72+j+u(-.32,.24))/n
            origin = p+(end-p)*t
            side = (-1,1)[j%2]
            if level<2:
                d = (1.-t*.76)*length*(.48 if level==0 else .53)*u(.72,1.14)
                tilt = angle+side*(1.26-.61*t+u(-.26,.22))
                twig(origin,tilt,d,thickness*.44,level+1,hue*u(.88,1.25))
                continue
            n1 = 3 if j<3 else 6
            for k in range(n1):
                tilt = angle + u(-1.36,1.36)
                size = u(.014,.042)
                a = origin+direction*u(-.016,.006)
                b = a+np.array([sin(tilt),-cos(tilt)])*size
                half = u(.00165,.0032)
                light = u(.67,1.12)*hue*(.61+.62*t)
                brush.tip(a,b,half,u(-.006,.006),pigment((69,83,52),light))
                if k%4==1:
                    brush.tip((a+b)*.5,b,half*.5,.0,pigment((149,147,91),light*.82))
    twig(np.array([.5,1.]),.01,.848,.012,0,.91)
    brush.save('pine')


def tangle():
    rng = np.random.default_rng(3117)
    u = rng.uniform
    brush = Brush(384)
    for i in range(62):
        width = u(.0023,.0055)
        x = .5+u(-.216,.216)
        tall = u(.32,.99)
        lean = u(-1.,1.)*(1.-.68*tall)
        tone = rng.choice([[118,122,59],[161,146,71],[107,125,55],[198,165,94],[160,154,88]])
        def at(t):
            return np.array([x+lean*(.14*t+.51*t*t), 1.035-tall*(1.4*t-.44*t*t)+abs(lean)*.44*t**3])
        for j in range(9):
            t = j/9
            q = (j+1)/9
            w0, w1 = np.array([width*(1.-t*t),0]), np.array([width*(1.-q*q),0])
            brush.polygon([at(t)-w0,at(t)+w0,at(q)+w1,at(q)-w1],pigment(tone,.54+.45*t))
        if i%13 == 0:
            end = at(1.)
            brush.tip(end,end+(end-at(.81))*.72,.006,.003,pigment((224,196,125),u(.79,1.08)))
    brush.save('rush')


def card(m, base, end, side, droop, color=None, lift=.4, pine_tip=False):
    """Folded along the shoot and bent down at the tip. The centre picks up more sky."""
    axis = end-base
    side = unit(side)*np.linalg.norm(axis)*.49
    center = base+axis*.56+Y*droop
    # The pine shoot narrows towards its tip. Clip the empty corners in
    # position and UV together, leaving room for the lower mip levels.
    mid, tip = (.86, .33) if pine_tip else (1., 1.)
    verts = [base-side, base+side, center-side*mid, center+side*mid, end-side*tip, end+side*tip]
    uv = [[0,1], [1,1], [.5-mid*.5,.46], [.5+mid*.5,.46], [.5-tip*.5,0], [.5+tip*.5,0]]
    n = unit(np.cross(side,axis))
    if n[1]<0:
        n = -n
    n = unit(n*(1.-lift)+Y*lift)
    m.put(verts, [[0,1,2],[2,1,3],[2,3,4],[4,3,5]],uv,color,n)


def pine(name, seed, tall, bend, width, dense):
    rng = np.random.default_rng(seed)
    u = rng.uniform
    bark, needles = Mesh(),Mesh()
    thickness = tall*.042
    def stem(t):
        return Y*(t*tall-.5)+X*(bend*(.65*t+.35*t*t)+.2*sin(7*t)) + Z*(.185*sin(9.1*t)-.245*t)
    ts = np.linspace(0.,1.02,27)
    diam = thickness*(1.-ts*.956)*(.99+.21*np.exp(-30.*ts))
    bark.tube([stem(t) for t in ts],diam,14,cap=True)
    for i in range(11):
        a = i*2.4
        d = spread(a)
        p = [stem(.171), stem(.078)+.27*d, stem(.047)+d*u(.43,.61),stem(-.077)+d*u(.92,1.61)]
        bark.tube(p,thickness*np.array([.37,.47,.25,.12]),8)
    # Worn bark and short dead spurs low down.
    for i in range(15):
        d = spread(u(0,tau))
        p = stem(u(.09,.4))
        bark.tube([p,p+d*.32+Y*.08,p+d*u(.41,.77)-Y*u(-.31,.24)],[.062,.046,.012],5)
    for j in range(41 if dense else 31):
        t = .415+.568*(j+u(-.32,.19))/(41 if dense else 31)
        a = j*2.398+u(-.26,.37)
        d = spread(a)
        r = width*(1.22-.71*t)*u(.6,1.14)*ease(1.1,.83,t)
        up = u(.16,.66)+.11*t
        sweep = bend*.22*u(.21,1.)
        arch = u(-.34,.31)
        vec = d*r + X*sweep
        p = stem(t)
        def branch(h):
            return p+h*vec + Y*r*(h*.13+up*h*h*.46+arch*sin(h*pi)) + .15*spread(a+1.57)*sin(4*h)
        rad = (1.-t*.65)*thickness*u(.22,.52)
        bark.tube([branch(h)for h in [0,.24,.55,.8,1.]],rad*np.array([1.,.8,.51,.19,.038]),6)
        count = 9 if dense else 6
        for i in range(count):
            h = .32+.68*(i+u(.025,.74))/count
            q = branch(h)
            angle = a+(-1)**i*u(.47,1.3)
            leaf = spread(angle)
            length = min(.81,max(.23,r*(1.-.68*h)*u(.4,.72)))
            arm = q + length*(leaf+.16*X*np.sign(bend)+Y*u(-.43,.49))
            bark.tube([q,arm],[rad*.265,.009],4)
            for k in range(5 if dense else 3):
                t0 = k*u(.135,.165)
                b = q + (arm-q)*t0
                rot = angle+u(-.81,.81)
                size = u(.48,.78)*(.64+.44*length)*(1. if dense else 1.31)
                away = spread(rot)
                tip = b+size*unit(away+Y*u(-.64,.66))
                side = spread(rot+pi/2)+Y*u(-1.65,1.73)
                shade = u(.71,1.)*min(1.,.77+t*.31)
                card(needles,b,tip,side,u(-.11,.14),[shade,shade,shade*u(.94,1.)],u(.35,.73),pine_tip=True)
    bark.save(name)
    needles.save(name+'-sprays')


def heath():
    rng = np.random.default_rng(719)
    u = rng.uniform
    m = defaultdict(Mesh)
    # Scatter a parent clump first, then seedlings around it. Keep gaps along the track.
    spawn = []
    for j in range(1070):
        z = u(-35.,15.) if j<685 else u(4.2,13.)
        sign = (-1,1)[j%2]
        shift = sign*u(1.03,4.8 if sign==1 else 2.79)
        x = path(z)+shift
        if z>4. and z<8. and x<0.: x-=.39
        width = u(.23,.72)
        scale = u(.11,.54)*(.86 if x<0 and 4.<z<9. else 1.)
        amber = rng.choice([[.77,.81,.56],[.96,.89,.72],[1.,.94,.83],[.69,.78,.52]])
        for k in range(rng.integers(3,10)):
            a,b = x + u(-width,width), z +u(-width,width)
            spawn.append([a,b,scale*u(.47,1.17),*amber])
    values = np.array(spawn)
    ax,az = values[:,:2].T
    y = height(ax,az)
    r = np.abs(ax-path(az))
    rise = np.abs(height(ax+.05,az)-y) + np.abs(height(ax,az+.05)-y)
    for j, (x,z,h,red,green,blue) in enumerate(values):
        if r[j]<.81+u(-.07,.41) or y[j]<.135 or rise[j]>.109 or -6.<z<5.6 and r[j]<1.43:
            continue
        if np.hypot(x-7.8,z+32)<2.39:
            continue
        root = np.array([x,y[j]-.049,z])
        if z < -21 and u() < .37:
            continue
        color = np.array([red,green,blue])*u(.78,1.)
        mesh = m['dunes' if z < -9.8 else 'foreshore' if z < 5.8 else 'verge']
        for angle in [u(0,pi),u(0,pi)]:
            tip = root+Y*h+X*h*u(.02,.43)+Z*h*u(-.19,.21)
            paint = color*np.repeat(np.array([.14,.94,1.]),2)[:,None]
            card(mesh,root,tip,spread(angle),h*.039,paint,.84)
        if j%6 or z< -21.:
            continue
        # Autumn thrift among the stems.
        for i in range(3):
            p = root+u(.5,1.04)*Y*h + spread(u(0,tau))*.109
            m['stem'].tube([root,p],.0024,3,color=.86)
            for k in range(3):
                side = spread(pi*k/3)
                rad = u(.012,.028)
                m['bells'].panel(p-rad*side-Y*rad,p+rad*side-Y*rad,p+rad*side+Y*rad,p-rad*side+Y*rad)
    for name,mesh in m.items():
        mesh.save(name)


def flowers():
    rng = np.random.default_rng(7162)
    brush = Brush(128)
    for i in range(44):
        a = 2.4*i
        r = .35*(1.-i/44)**.7
        p = np.array([.5+r*cos(a),.52+r*sin(a)])
        glow = rng.uniform(.71,1.08)*(1.-r*.82)
        for k in range(5):
            theta = a+tau*k/5
            brush.tip(p,p+np.array([cos(theta),sin(theta)])*.092,.049,-.013,pigment((242,127,115),glow))
        brush.tip(p,p-np.array([.01,.062]),.03,.008,pigment((255,204,105),glow))
    brush.save('thrift')


if __name__ == '__main__':
    needles()
    tangle()
    flowers()
    pine('pine',433,8.1,-2.63,3.51,True)
    pine('fir',412,9.27,1.14,2.97,False)
    pine('lean',475,6.6,2.81,2.84,False)
    heath()
