"""A common gull gliding on coastal updrafts, wingspan 1.22 m."""
import numpy as np

from forms import X, Y, Z, Mesh, grid

m = Mesh()
m.tube([-.236*Z+.021*Y, -.195*Z+.025*Y, -.123*Z, -.05*Z, .085*Z, .151*Z, .206*Z],
       [.021, .049, .043, .072, .066, .031, .017], 12, cap=True)
m.tube([-.238*Z+.022*Y, -.297*Z+.017*Y], [.014,.003], 8, color=[.945,.57,.115], cap=True)
m.panel([-.032,.013,.146],[-.107,.026,.307],[.107,.026,.307],[.032,.013,.146],color=.87)
for side in [-1., 1.]:
    # Forearm rising to the wrist, long primaries sweeping back down.
    wing = np.array([
        [.034, .034, -.094, .107],
        [.138, .073, -.077, .133],
        [.245, .119, -.113, .113],
        [.353, .135, -.107, .068],
        [.436, .106, -.044, .061],
        [.53, .042, .025, .105],
        [.607, -.009, .138, .143],
    ])
    x,y,z0,z1 = wing.T
    u = np.linspace(0., np.pi*2, 11)
    ring = np.dstack([np.outer(side*x, np.ones_like(u)), y[:,None]+np.outer((z1-z0)*.059,np.sin(u)),
                      z0[:,None]+np.outer(z1-z0,.5+.5*np.cos(u))])
    f = grid(len(u),len(x))
    color = np.repeat([.54,.53,.58,.57,.47,.061,.086],len(u))[:,None] * [.946,.971,1.]
    m.put(ring, f if side>0 else f[:,::-1], color=color)
    p = [.036*side,.035,-.212]
    m.tube([p,p+X*.008*side],.006,7,color=.018,cap=True)
m.save("gull")
