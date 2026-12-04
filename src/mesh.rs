//! Mallas de los chunks.
//!
//! - El terreno natural (hierba, tierra, piedra, arena) es una **superficie
//!   suave** (Surface Nets): se suaviza la ocupación de los bloques y se
//!   extrae la isosuperficie 0.5. Cada vóxel conserva su lado (sólido / aire),
//!   así que la superficie coincide con la física en lo plano y se redondea
//!   en escalones, laderas y acantilados.
//! - Lo construido (troncos, hojas, tablones, ladrillo, cristal) y el agua
//!   siguen siendo cubos, con oclusión ambiental por vértice.
//!
//! Cada vértice ocupa 12 bytes (tres u32):
//!   w0: x (1/16, +2048) 16 bits | z (1/16, +2048) 16 bits << 16
//!   w1: y (1/256, +16) 16 bits | capa 8 << 16 | normal 3 << 24 | AO 2 << 27 |
//!       esquina 2 << 29 | agua rebajada 1 << 31
//!   w2: normal suave (octaedro 8+8) | capa de los lados 8 << 16
//! La normal 7 indica superficie suave (textura triplanar en el shader).

use crate::world::*;

pub type Vertex = [u32; 3];
pub const CHUNK: i32 = 16;
pub const PLANT_NORMAL: u32 = 6;
pub const SMOOTH_NORMAL: u32 = 7;

fn oct(n: [f32; 3]) -> u32 {
    let l = n[0].abs() + n[1].abs() + n[2].abs();
    let (mut x, mut y) = (n[0] / l, n[1] / l);
    if n[2] < 0.0 {
        let (ox, oy) = (x, y);
        x = (1.0 - oy.abs()) * ox.signum();
        y = (1.0 - ox.abs()) * oy.signum();
    }
    let q = |v: f32| ((v * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u32;
    q(x) | (q(y) << 8)
}

#[allow(clippy::too_many_arguments)]
fn pack(p: [f32; 3], layer: u32, normal: u32, ao: u32, corner: u32, flags: u32, n: u32, layer2: u32) -> Vertex {
    let x = ((p[0] + 2048.0) * 16.0).round().clamp(0.0, 65535.0) as u32;
    let z = ((p[2] + 2048.0) * 16.0).round().clamp(0.0, 65535.0) as u32;
    let y = ((p[1] + 16.0) * 256.0).round().clamp(0.0, 65535.0) as u32;
    [
        x | (z << 16),
        y | ((layer & 0xff) << 16) | ((normal & 7) << 24) | ((ao & 3) << 27) | ((corner & 3) << 29) | ((flags & 1) << 31),
        (n & 0xffff) | ((layer2 & 0xff) << 16),
    ]
}

fn packi(p: [i32; 3], layer: u32, normal: u32, ao: u32, corner: u32, flags: u32) -> Vertex {
    pack([p[0] as f32, p[1] as f32, p[2] as f32], layer, normal, ao, corner, flags, 0, 0)
}

/// terreno natural: se dibuja como superficie suave
pub fn smooth(b: u8) -> bool {
    matches!(b, GRASS | DIRT | STONE | SAND)
}

/// ¿se ve la cara del bloque b que da al bloque n?
fn face_visible(b: u8, n: u8) -> bool {
    if smooth(n) || n == LOG || n == LEAVES {
        // la superficie suave puede quedar algo por dentro del vóxel: los cubos
        // dibujan su cara aunque el vecino sea terreno (salvo el agua)
        return b != WATER;
    }
    if opaque(n) {
        return false;
    }
    if b == n && (b == GLASS || b == WATER) {
        return false;
    }
    if b == WATER {
        return n != WATER;
    }
    true
}

/// añade una cara (normal 0..6: +x -x +y -y +z -z) del bloque en p
fn face(out: &mut Vec<Vertex>, w: &World, p: [i32; 3], b: u8, n: usize) {
    let a = n / 2;
    let pos = n % 2 == 0;
    let (ua, va) = ((a + 1) % 3, (a + 2) % 3);
    let tex_face = if a == 1 { if pos { TOP } else { BOTTOM } } else { SIDE };
    let layer = layer(b, tex_face);
    let corners: [(i32, i32); 4] = if pos { [(0, 0), (1, 0), (1, 1), (0, 1)] } else { [(0, 0), (0, 1), (1, 1), (1, 0)] };
    let mut front = p;
    front[a] += if pos { 1 } else { -1 };
    let occ = |du: i32, dv: i32| -> u32 {
        let mut c = front;
        c[ua] += du;
        c[va] += dv;
        occludes(w.get(c[0], c[1], c[2])) as u32
    };
    let flags = (b == WATER && n == 2) as u32;
    let mut v = [[0u32; 3]; 4];
    let mut ao = [0u32; 4];
    for (k, &(cu, cv)) in corners.iter().enumerate() {
        let (du, dv) = (cu * 2 - 1, cv * 2 - 1);
        let (s1, s2, c) = (occ(du, 0), occ(0, dv), occ(du, dv));
        ao[k] = if b == WATER || b == GLASS { 3 } else if s1 == 1 && s2 == 1 { 0 } else { 3 - s1 - s2 - c };
        let mut q = p;
        if pos {
            q[a] += 1;
        }
        q[ua] += cu;
        q[va] += cv;
        v[k] = packi(q, layer, n as u32, ao[k], k as u32, flags);
    }
    // girar la diagonal del quad para que la oclusión se interpole bien
    if ao[0] + ao[2] < ao[1] + ao[3] {
        v.rotate_left(1);
    }
    out.extend_from_slice(&v);
}

/// plantas: dos quads cruzados en diagonal, visibles por los dos lados.
/// `base` es la altura real del suelo (la superficie suave no está en un entero)
fn plant_quads(out: &mut Vec<Vertex>, p: [i32; 3], b: u8, base: f32) {
    let layer = layer(b, SIDE);
    let (x, z) = (p[0] as f32, p[2] as f32);
    // un poco de variación en posición y tamaño para que no parezca una rejilla
    let h = hash(p[0], p[2], 77);
    let (ox, oz) = (((h & 255) as f32 / 255.0 - 0.5) * 0.5, (((h >> 8) & 255) as f32 / 255.0 - 0.5) * 0.5);
    let s = 0.85 + ((h >> 16) & 255) as f32 / 255.0 * 0.45;
    let (y0, y1) = (base - 0.08, base - 0.08 + s);
    let (x, z) = (x + ox, z + oz);
    let diags = [
        [[x, y0, z], [x + 1.0, y0, z + 1.0], [x + 1.0, y1, z + 1.0], [x, y1, z]],
        [[x + 1.0, y0, z], [x, y0, z + 1.0], [x, y1, z + 1.0], [x + 1.0, y1, z]],
    ];
    for d in diags {
        for order in [[0, 1, 2, 3], [1, 0, 3, 2]] {
            for k in order {
                out.push(pack(d[k], layer, PLANT_NORMAL, 3, k as u32, 0, 0, 0));
            }
        }
    }
}

// ------------------------------------------------------------------ superficie suave
const M: i32 = 3; // margen alrededor del chunk
const NX: usize = (CHUNK + 2 * M) as usize;
const NY: usize = (SY + 4) as usize; // y de -2 a SY+1
const Y0: i32 = -2;

/// campo de densidad suavizado alrededor de un chunk (valor en el centro de cada vóxel)
struct Field {
    ox: i32,
    oz: i32,
    d: Vec<f32>,
    ds: Vec<f32>, // más suavizado (sin restricciones): para las normales
    occ: Vec<u8>, // 1 = terreno, 2 = otro bloque que tapa la luz
    blk: Vec<u8>,
}

impl Field {
    #[inline]
    fn idx(&self, x: i32, y: i32, z: i32) -> usize {
        let (ix, iy, iz) = ((x - self.ox) as usize, (y - Y0) as usize, (z - self.oz) as usize);
        (iy * NX + iz) * NX + ix
    }

    fn new(w: &World, cx: i32, cz: i32, pred: fn(u8) -> bool) -> Self {
        let (ox, oz) = (cx * CHUNK - M, cz * CHUNK - M);
        let n = NX * NX * NY;
        let mut occ = vec![0u8; n];
        let mut blk = vec![0u8; n];
        let mut raw = vec![0f32; n];
        for iy in 0..NY {
            for iz in 0..NX {
                for ix in 0..NX {
                    let b = w.get(ox + ix as i32, Y0 + iy as i32, oz + iz as i32);
                    let i = (iy * NX + iz) * NX + ix;
                    blk[i] = b;
                    if pred(b) {
                        occ[i] = 1;
                        raw[i] = 1.0;
                    } else if occludes(b) {
                        occ[i] = 2;
                    }
                }
            }
        }
        // desenfoque de caja 3x3x3 separable
        let mut a = raw.clone();
        let mut b = vec![0f32; n];
        let get = |v: &Vec<f32>, ix: isize, iy: isize, iz: isize, def: f32| -> f32 {
            if ix < 0 || iz < 0 || iy < 0 || ix >= NX as isize || iz >= NX as isize || iy >= NY as isize {
                def
            } else {
                v[(iy as usize * NX + iz as usize) * NX + ix as usize]
            }
        };
        for axis in 0..3 {
            for iy in 0..NY as isize {
                for iz in 0..NX as isize {
                    for ix in 0..NX as isize {
                        let i = (iy as usize * NX + iz as usize) * NX + ix as usize;
                        let c = a[i];
                        let (p, q) = match axis {
                            0 => (get(&a, ix - 1, iy, iz, c), get(&a, ix + 1, iy, iz, c)),
                            1 => (get(&a, ix, iy - 1, iz, 1.0), get(&a, ix, iy + 1, iz, 0.0)),
                            _ => (get(&a, ix, iy, iz - 1, c), get(&a, ix, iy, iz + 1, c)),
                        };
                        b[i] = (p + c + q) / 3.0;
                    }
                }
            }
            std::mem::swap(&mut a, &mut b);
        }
        // otra pasada de desenfoque (en total 5x5x5) para unas normales suaves
        let mut ds = a.clone();
        for axis in 0..3 {
            for iy in 0..NY as isize {
                for iz in 0..NX as isize {
                    for ix in 0..NX as isize {
                        let i = (iy as usize * NX + iz as usize) * NX + ix as usize;
                        let c = ds[i];
                        let (p, q) = match axis {
                            0 => (get(&ds, ix - 1, iy, iz, c), get(&ds, ix + 1, iy, iz, c)),
                            1 => (get(&ds, ix, iy - 1, iz, 1.0), get(&ds, ix, iy + 1, iz, 0.0)),
                            _ => (get(&ds, ix, iy, iz - 1, c), get(&ds, ix, iy, iz + 1, c)),
                        };
                        b[i] = (p + c + q) / 3.0;
                    }
                }
            }
            std::mem::swap(&mut ds, &mut b);
        }
        // cada vóxel se queda en su lado de la isosuperficie
        for i in 0..n {
            a[i] = if raw[i] > 0.5 { a[i].max(0.75) } else { a[i].min(0.25) };
        }
        Field { ox, oz, d: a, ds, occ, blk }
    }

    #[inline]
    fn at(&self, x: i32, y: i32, z: i32) -> f32 {
        if y < Y0 {
            return 1.0;
        }
        if y >= Y0 + NY as i32 {
            return 0.0;
        }
        self.d[self.idx(x, y, z)]
    }

    /// vértice de la celda dual cuyas esquinas son los centros (x..x+1, y..y+1, z..z+1)
    fn dual(&self, x: i32, y: i32, z: i32, iso: f32) -> ([f32; 3], [f32; 3]) {
        let mut v = [0f32; 8];
        for (k, s) in v.iter_mut().enumerate() {
            *s = self.at(x + (k & 1) as i32, y + ((k >> 1) & 1) as i32, z + ((k >> 2) & 1) as i32);
        }
        let mut sum = [0f32; 3];
        let mut cnt = 0.0;
        // las 12 aristas del cubo
        for e in 0..12 {
            let axis = e / 4;
            let r = e % 4;
            let (b1, b2) = ((axis + 1) % 3, (axis + 2) % 3);
            let base = ((r & 1) << b1) | (((r >> 1) & 1) << b2);
            let other = base | (1 << axis);
            let (da, db) = (v[base], v[other]);
            if (da >= iso) != (db >= iso) {
                let t = (iso - da) / (db - da);
                let mut p = [((base & 1) as f32), (((base >> 1) & 1) as f32), (((base >> 2) & 1) as f32)];
                p[axis] = t;
                for c in 0..3 {
                    sum[c] += p[c];
                }
                cnt += 1.0;
            }
        }
        let f = if cnt > 0.0 { [sum[0] / cnt, sum[1] / cnt, sum[2] / cnt] } else { [0.5; 3] };
        // gradiente del campo más suave, interpolado en el punto (de sólido hacia aire)
        let mut v = [0f32; 8];
        for (k, s) in v.iter_mut().enumerate() {
            let (xx, yy, zz) = (x + (k & 1) as i32, y + ((k >> 1) & 1) as i32, z + ((k >> 2) & 1) as i32);
            *s = if yy < Y0 { 1.0 } else if yy >= Y0 + NY as i32 { 0.0 } else { self.ds[self.idx(xx, yy, zz)] };
        }
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let g = |a: usize, b: usize| v[b] - v[a];
        let _ = lerp;
        let gx = g(0, 1) + g(2, 3) + g(4, 5) + g(6, 7);
        let gy = g(0, 2) + g(1, 3) + g(4, 6) + g(5, 7);
        let gz = g(0, 4) + g(1, 5) + g(2, 6) + g(3, 7);
        let l = (gx * gx + gy * gy + gz * gz).sqrt().max(1e-6);
        // centros de los vóxeles en +0.5
        (
            [x as f32 + 0.5 + f[0], y as f32 + 0.5 + f[1], z as f32 + 0.5 + f[2]],
            [-gx / l, -gy / l, -gz / l],
        )
    }

    /// oclusión ambiental 0..3: cuánto sólido hay alrededor del punto, por fuera
    fn ao(&self, p: [f32; 3], n: [f32; 3]) -> u32 {
        let q = [p[0] + n[0] * 0.9, p[1] + n[1] * 0.9, p[2] + n[2] * 0.9];
        let mut s = 0;
        let mut t = 0;
        for dy in -1..=1 {
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let (x, y, z) = (ifloor(q[0]) + dx, ifloor(q[1]) + dy, ifloor(q[2]) + dz);
                    if y < Y0 || y >= Y0 + NY as i32 || x < self.ox || z < self.oz || x >= self.ox + NX as i32 || z >= self.oz + NX as i32 {
                        continue;
                    }
                    t += 1;
                    if self.occ[self.idx(x, y, z)] != 0 {
                        s += 1;
                    }
                }
            }
        }
        if t == 0 {
            return 3;
        }
        let f = s as f32 / t as f32; // ~0.33 en suelo plano
        ((1.0 - (f - 0.33).max(0.0) * 2.2) * 3.0).round().clamp(0.0, 3.0) as u32
    }

    /// altura del suelo suave en la columna (x, z) justo por debajo de y
    fn ground(&self, x: i32, y: i32, z: i32) -> f32 {
        let (d0, d1) = (self.at(x, y - 1, z), self.at(x, y, z));
        if d0 >= 0.5 && d1 < 0.5 {
            y as f32 - 0.5 + (0.5 - d0) / (d1 - d0)
        } else {
            y as f32
        }
    }
}

/// capas de textura (arriba, lados) de la superficie suave de un bloque
fn smooth_layers(b: u8) -> (u32, u32) {
    match b {
        GRASS => (layer(GRASS, TOP), layer(DIRT, TOP)),
        _ => (layer(b, TOP), layer(b, SIDE)),
    }
}

/// tipo de superficie suave: terreno, copa de hojas (recortada por alfa) o su núcleo opaco
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Terrain,
    Leaves,
    LeafCore,
}

fn smooth_surface(out: &mut Vec<Vertex>, f: &Field, cx: i32, cz: i32, kind: Kind) {
    let iso = if kind == Kind::LeafCore { 0.9 } else { 0.5 };
    let mut cache: std::collections::HashMap<(i32, i32, i32), ([f32; 3], [f32; 3], u32)> = std::collections::HashMap::new();
    let mut dual = |x: i32, y: i32, z: i32| -> ([f32; 3], [f32; 3], u32) {
        *cache.entry((x, y, z)).or_insert_with(|| {
            let (p, n) = f.dual(x, y, z, iso);
            let ao = f.ao(p, n);
            (p, n, ao)
        })
    };
    for y in -1..SY + 1 {
        for z in cz * CHUNK..(cz + 1) * CHUNK {
            for x in cx * CHUNK..(cx + 1) * CHUNK {
                let d0 = f.at(x, y, z);
                for axis in 0..3 {
                    let (ex, ey, ez) = [(1, 0, 0), (0, 1, 0), (0, 0, 1)][axis];
                    let d1 = f.at(x + ex, y + ey, z + ez);
                    let s0 = d0 >= iso;
                    if s0 == (d1 >= iso) {
                        continue;
                    }
                    // las 4 celdas duales que comparten esta arista
                    let cells: [(i32, i32, i32); 4] = match axis {
                        0 => [(x, y - 1, z - 1), (x, y, z - 1), (x, y, z), (x, y - 1, z)],
                        1 => [(x - 1, y, z - 1), (x - 1, y, z), (x, y, z), (x, y, z - 1)],
                        _ => [(x - 1, y - 1, z), (x, y - 1, z), (x, y, z), (x - 1, y, z)],
                    };
                    let v: Vec<_> = cells.iter().map(|&(a, b, c)| dual(a, b, c)).collect();
                    // material: el bloque sólido de la arista
                    let (sx, sy, sz) = if s0 { (x, y, z) } else { (x + ex, y + ey, z + ez) };
                    let (l_top, l_side, flag) = if kind == Kind::Terrain {
                        let b = f.blk[f.idx(sx, sy.clamp(Y0, Y0 + NY as i32 - 1), sz)];
                        let b = if smooth(b) { b } else { STONE };
                        // la hierba enterrada (con terreno encima) se ve como tierra
                        let b = if b == GRASS && sy + 1 < Y0 + NY as i32 && smooth(f.blk[f.idx(sx, sy + 1, sz)]) { DIRT } else { b };
                        let (a, c) = smooth_layers(b);
                        (a, c, 0)
                    } else {
                        (layer(LEAVES, TOP), layer(LEAVES, SIDE), (kind == Kind::LeafCore) as u32)
                    };
                    // orden: el producto vectorial debe apuntar de sólido a aire
                    let out_dir = if s0 { [ex as f32, ey as f32, ez as f32] } else { [-ex as f32, -ey as f32, -ez as f32] };
                    let (p0, p1, p2) = (v[0].0, v[1].0, v[2].0);
                    let a = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
                    let c = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
                    let cr = [a[1] * c[2] - a[2] * c[1], a[2] * c[0] - a[0] * c[2], a[0] * c[1] - a[1] * c[0]];
                    let order: [usize; 4] = if cr[0] * out_dir[0] + cr[1] * out_dir[1] + cr[2] * out_dir[2] >= 0.0 { [0, 1, 2, 3] } else { [0, 3, 2, 1] };
                    // diagonal: la más corta, para que los pliegues sigan el terreno
                    let dd = |i: usize, j: usize| {
                        let (p, q) = (v[order[i]].0, v[order[j]].0);
                        (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)
                    };
                    let rot = if dd(1, 3) < dd(0, 2) { 1 } else { 0 };
                    for k in 0..4 {
                        let (p, n, ao) = v[order[(k + rot) % 4]];
                        out.push(pack(p, l_top, SMOOTH_NORMAL, ao, flag, 0, oct(n), l_side));
                    }
                }
            }
        }
    }
}

/// tronco redondo: prisma de 8 lados (con tapa donde acaba el tronco)
fn log_prism(out: &mut Vec<Vertex>, w: &World, p: [i32; 3]) {
    const R: f32 = 0.43;
    let (cx, cz) = (p[0] as f32 + 0.5, p[2] as f32 + 0.5);
    let (y0, y1) = (p[1] as f32, p[1] as f32 + 1.0);
    let (lt, ls) = (layer(LOG, TOP), layer(LOG, SIDE));
    // un poco de giro por bloque para que la corteza no se alinee
    let rot = (hash(p[0], p[2], 9) % 8) as f32 * 0.1;
    let ang = |k: usize| rot + k as f32 * std::f32::consts::TAU / 8.0;
    let below = w.get(p[0], p[1] - 1, p[2]);
    let y0 = if smooth(below) { y0 - 0.6 } else { y0 }; // se mete en el suelo suave
    for k in 0..8 {
        let (a0, a1) = (ang(k), ang(k + 1));
        let (s0, c0, s1, c1) = (a0.sin(), a0.cos(), a1.sin(), a1.cos());
        let n0 = oct([c0, 0.0, s0]);
        let n1 = oct([c1, 0.0, s1]);
        let q = [
            ([cx + c0 * R, y0, cz + s0 * R], n0),
            ([cx + c0 * R, y1, cz + s0 * R], n0),
            ([cx + c1 * R, y1, cz + s1 * R], n1),
            ([cx + c1 * R, y0, cz + s1 * R], n1),
        ];
        for (v, n) in q {
            out.push(pack(v, lt, SMOOTH_NORMAL, 3, 0, 0, n, ls));
        }
    }
    for (dy, y, ny) in [(1, y1, 1.0f32), (-1, y0, -1.0)] {
        if w.get(p[0], p[1] + dy, p[2]) == LOG {
            continue;
        }
        let n = oct([0.0, ny, 0.0]);
        // tapa: 8 triángulos como 4 quads (centro, k, k+1, k+2)
        for k in (0..8).step_by(2) {
            let pt = |j: usize| [cx + ang(j).cos() * R, y, cz + ang(j).sin() * R];
            let mut q = [[cx, y, cz], pt(k), pt(k + 1), pt(k + 2)];
            if ny > 0.0 {
                q = [q[0], q[3], q[2], q[1]];
            }
            for v in q {
                out.push(pack(v, lt, SMOOTH_NORMAL, 3, 0, 0, n, ls));
            }
        }
    }
}

/// ¿agua con aire encima? (superficie del mar o de una laguna)
fn surface_water(w: &World, x: i32, y: i32, z: i32) -> bool {
    w.get(x, y, z) == WATER && w.get(x, y + 1, z) != WATER
}

/// malla de un chunk: (opaca + recortada por alfa, transparente: agua y cristal)
pub fn build_chunk(w: &World, cx: i32, cz: i32) -> (Vec<Vertex>, Vec<Vertex>) {
    let mut solid = Vec::new();
    let mut water = Vec::new();
    let f = Field::new(w, cx, cz, smooth);
    smooth_surface(&mut solid, &f, cx, cz, Kind::Terrain);
    let fl = Field::new(w, cx, cz, |b| b == LEAVES);
    smooth_surface(&mut solid, &fl, cx, cz, Kind::Leaves);
    smooth_surface(&mut solid, &fl, cx, cz, Kind::LeafCore);
    const D: [[i32; 3]; 6] = [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]];
    let wl = layer(WATER, TOP);
    for y in 0..SY {
        for z in cz * CHUNK..(cz + 1) * CHUNK {
            for x in cx * CHUNK..(cx + 1) * CHUNK {
                let b = w.get(x, y, z);
                // orilla: la lámina de agua sigue por encima del terreno vecino, y
                // el terreno suave la corta con su forma natural
                if b != WATER && w.get(x, y + 1, z) != WATER && (b == AIR || plant(b) || smooth(b)) && (b != AIR || w.solid(x, y - 1, z)) {
                    let mut near = false;
                    'n: for dz in -1..=1 {
                        for dx in -1..=1 {
                            if surface_water(w, x + dx, y, z + dz) {
                                near = true;
                                break 'n;
                            }
                        }
                    }
                    if near {
                        quad_up(&mut water, x, z, x + 1, z + 1, y + 1, wl, 1);
                    }
                }
                if b == AIR || smooth(b) || b == LEAVES {
                    continue;
                }
                if b == LOG {
                    log_prism(&mut solid, w, [x, y, z]);
                    continue;
                }
                if plant(b) {
                    let base = if smooth(w.get(x, y - 1, z)) { f.ground(x, y, z) } else { y as f32 };
                    plant_quads(&mut solid, [x, y, z], b, base);
                    continue;
                }
                for (n, d) in D.iter().enumerate() {
                    let nb = w.get(x + d[0], y + d[1], z + d[2]);
                    // el agua no dibuja paredes contra el terreno ni contra el aire de la orilla
                    if b == WATER && n != 2 && nb != WATER {
                        continue;
                    }
                    if face_visible(b, nb) {
                        face(if b == WATER || b == GLASS { &mut water } else { &mut solid }, w, [x, y, z], b, n);
                    }
                }
            }
        }
    }
    (solid, water)
}

/// cara hacia arriba que cubre el rectángulo [x0, x1] x [z0, z1] a la altura y
fn quad_up(out: &mut Vec<Vertex>, x0: i32, z0: i32, x1: i32, z1: i32, y: i32, layer: u32, flags: u32) {
    // mismo orden que face() para +y: u = z, v = x
    for (k, (x, z)) in [(x0, z0), (x0, z1), (x1, z1), (x1, z0)].into_iter().enumerate() {
        out.push(packi([x, y, z], layer, 2, 3, k as u32, flags));
    }
}

/// océano alrededor de la isla hasta el horizonte: (fondo de arena, agua)
pub fn ocean_ring() -> (Vec<Vertex>, Vec<Vertex>) {
    const R: i32 = 1536;
    let rects = [(-R, -R, SX + R, 0), (-R, SZ, SX + R, SZ + R), (-R, 0, 0, SZ), (SX, 0, SX + R, SZ)];
    let mut floor = Vec::new();
    let mut water = Vec::new();
    for (x0, z0, x1, z1) in rects {
        quad_up(&mut floor, x0, z0, x1, z1, SEA - 5, layer(SAND, TOP), 0);
        quad_up(&mut water, x0, z0, x1, z1, SEA + 1, layer(WATER, TOP), 1);
    }
    (floor, water)
}
