//! Prefabs face +Z. Their origin is at the entrance. Local -Z leads into the building.

pub const HOUSE: &str = r##"
[parts.floor]
at = [0, 0, -7]
mesh.box.size = [10, 0.08, 14]
material.color = "#916745"
solid = {}

[parts.side]
at = [[-4.9, 1.65, -7], [4.9, 1.65, -7]]
mesh.box.size = [0.2, 3.3, 14]
material.color = "#e5d2b9"
solid = {}

[parts.back]
at = [0, 1.65, -13.9]
mesh.box.size = [9.6, 3.3, 0.2]
material.color = "#e5d2b9"
solid = {}

[parts.front]
at = [[-2.9, 1.65, 0], [2.9, 1.65, 0]]
mesh.box.size = [3.8, 3.3, 0.2]
material.color = "#e5d2b9"
solid = {}

[parts.lintel]
at = [0, 2.85, 0]
mesh.box.size = [2, 0.9, 0.2]
material.color = "#ab8764"
solid = {}

# The door stays at the threshold. Its leaf stands open against the left jamb.
[parts.door]
at = [0, 0, 0]
parts.leaf = { at = [-0.94, 1.21, -1], mesh.box.size = [0.1, 2.32, 1.98], material.color = "#603b29", solid = {} }
parts.knob = { at = [-0.83, 1, -1.8], mesh.ball.radius = 0.065, material.color = "#d8aa58" }

[parts.roof]
at = [0, 3.45, -7]
mesh.box.size = [10.6, 0.3, 14.8]
solid = {}
"##;

// Two furnished rooms with a straight passage through the partition. Small objects rest on solid furniture.
pub const ROOMS: &str = r##"
[parts.wall]
at = [[-2.9, 1.65, -7], [2.9, 1.65, -7]]
mesh.box.size = [3.8, 3.3, 0.2]
material.color = "#d6b996"
solid = {}

[parts.beam]
at = [0, 2.85, -7]
mesh.box.size = [2, 0.9, 0.2]
material.color = "#946549"
solid = {}

[parts.table]
at = [2.85, 0.82, -3.6]
mesh.rounded_box = { size = [1.6, 0.12, 3], radius = 0.04 }
material.color = "#aa724e"
solid = {}
parts.leg = { at = { grid = [2, 2], step = [1.3, 2.7], center = [0, -0.42, 0] }, mesh.box.size = [0.12, 0.72, 0.12], material.color = "#754c37", solid = {} }

[parts.stool]
at = { grid = [2, 3], step = [2.4, 1], center = [2.85, 0.47, -3.6] }
mesh.cylinder = { radius = 0.3, height = 0.1 }
material.color = "#86523c"
solid = {}
parts.foot = { at = [0, -0.24, 0], mesh.cylinder = { radius = 0.1, height = 0.38 }, material.color = "#684632" }

[parts.plate]
at = { grid = [2, 3], step = [1, 1], center = [2.85, 0.9, -3.6] }
mesh.cylinder = { radius = 0.23, height = 0.04 }
material.color = "#98bace"
parts.rim = { at = [0, 0.02, 0], mesh.torus = { radius = 0.21, thickness = 0.018 }, material.color = "#427085" }
parts.cup = { at = [0, 0.08, 0.34], mesh.cylinder = { radius = 0.075, height = 0.2 }, material.color = "#ddc296" }

[parts.shelf]
at = { grid = [1, 5, 1], step = 0.5, from = [-4.45, 0.16, -4.3] }
mesh.box.size = [0.7, 0.08, 4]
material.color = "#8c5b40"
solid = {}

[parts.frame]
at = [[-4.45, 1.14, -6.35], [-4.45, 1.14, -2.25]]
mesh.box.size = [0.7, 2.2, 0.1]
material.color = "#754c37"
solid = {}

[parts.book]
at = { grid = [1, 4, 16], step = [1, 0.5, 0.15], from = [-4.32, 0.39, -6.2] }
mesh.rounded_box = { size = [0.42, 0.38, 0.12], radius = 0.015 }
material.color = "#395c5b"

[parts.jar]
at = { grid = [1, 4, 4], step = [1, 0.5, 0.36], from = [-4.45, 0.35, -3.6] }
mesh.cylinder = { radius = 0.14, height = 0.3 }
material.color = "#dba878"
parts.lid = { at = [0, 0.18, 0], mesh.cylinder = { radius = 0.15, height = 0.06 }, material.color = "#894835" }

[parts.bed]
at = [[-3.25, 0.28, -11.9], [3.25, 0.28, -11.9]]
mesh.box.size = [2.5, 0.48, 3.4]
material.color = "#724533"
solid = {}
parts.cover = { at = [0, 0.39, 0], mesh.rounded_box = { size = [2.4, 0.3, 3.3], radius = 0.13 }, material.color = "#b9b6a8" }
parts.head = { at = [0, 0.42, -1.7], mesh.box.size = [2.5, 1.2, 0.1], material.color = "#674634" }

[parts.cushion]
at = [[-3.83, 0.95, -13], [-2.67, 0.95, -13], [2.67, 0.95, -13], [3.83, 0.95, -13]]
mesh.rounded_box = { size = [1.04, 0.26, 0.72], radius = 0.12 }
material.color = "#aba78b"

[parts.chest]
at = [[-3.3, 0.65, -7.9], [3.3, 0.65, -7.9]]
mesh.box.size = [2.4, 1.22, 1.2]
material.color = "#72523c"
solid = {}
parts.drawer = { at = { grid = [2, 4, 1], step = [1.15, 0.29, 1], center = [0, 0, -0.64] }, mesh.rounded_box = { size = [1.1, 0.25, 0.08], radius = 0.025 }, material.color = "#ac7951" }
parts.handle = { at = { grid = [2, 4, 1], step = [1.15, 0.29, 1], center = [0, 0, -0.72] }, mesh.ball.radius = 0.055, material.color = "#e2bc72" }
parts.bottle = { at = { line = 5, from = [-0.8, 0.83, 0], step = [0.4, 0, 0] }, mesh.cylinder = { radius = 0.12, height = 0.44 }, material.color = "#638c76" }
"##;

// Keep collision simple. The street under each model also supports the player.
pub const SCAN: &str = r##"[entities.court]
at = [120, -0.2, -24]
mesh.box.size = [48, 0.4, 48]
material.color = "#494e54"
solid = {}

[entities.scan]
at = [120, 0, -16]
mesh.model.file = "models/scan.glb"
parts.rock = { at = [0, 8, 0], collider.shape.box.size = [40, 16, 2.4] }
"##;

pub const HALL: &str = r##"[entities.square]
at = [120, -0.2, 24]
mesh.box.size = [48, 0.4, 48]
material.color = "#494e54"
solid = {}

[entities.hall]
at = [120, 0, 40]
mesh.model.file = "models/hall.glb"
parts.sides = { at = [[-22.25, 6.5, -19], [22.25, 6.5, -19]], collider.shape.box.size = [0.5, 13, 39] }
parts.back = { at = [0, 6.5, -38.25], collider.shape.box.size = [44, 13, 0.5] }
parts.front = { at = [[-12.1, 6.5, 0.25], [12.1, 6.5, 0.25]], collider.shape.box.size = [19.8, 13, 0.5] }
parts.lintel = { at = [0, 8.5, 0.25], collider.shape.box.size = [4.4, 9, 0.5] }
parts.banks = { at = [[-11, 0.5, -19], [11, 0.5, -19]], collider.shape.box.size = [17, 1, 30] }
"##;
