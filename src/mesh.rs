//! Mallas de los chunks: una cara por cada lado de bloque visible, con
//! oclusión ambiental por vértice. Cada vértice ocupa 8 bytes (dos u32):
//!   w0: x+2048 (12 bits) | z+2048 (12 bits) << 12 | y (7 bits) << 24
//!   w1: capa de textura (8) | normal (3) << 8 | AO 0..3 (2) << 11 |
//!       esquina (2) << 13 | agua rebajada (1) << 15
//! Las coordenadas de textura se calculan en el shader a partir de la
//! posición, así que una cara grande repite la textura sola.

use crate::world::*;

pub type Vertex = [u32; 2];
pub const CHUNK: i32 = 16;
pub const PLANT_NORMAL: u32 = 6;

fn pack(p: [i32; 3], layer: u32, normal: u32, ao: u32, corner: u32, flags: u32) -> Vertex {
    [
        ((p[0] + 2048) as u32 & 0xfff) | (((p[2] + 2048) as u32 & 0xfff) << 12) | ((p[1] as u32 & 0x7f) << 24),
        (layer & 0xff) | ((normal & 7) << 8) | ((ao & 3) << 11) | ((corner & 3) << 13) | ((flags & 1) << 15),
    ]
}

/// ¿se ve la cara del bloque b que da al bloque n?
fn face_visible(b: u8, n: u8) -> bool {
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
    let mut v = [[0u32; 2]; 4];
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
        v[k] = pack(q, layer, n as u32, ao[k], k as u32, flags);
    }
    // girar la diagonal del quad para que la oclusión se interpole bien
    if ao[0] + ao[2] < ao[1] + ao[3] {
        v.rotate_left(1);
    }
    out.extend_from_slice(&v);
}

/// plantas: dos quads cruzados en diagonal, visibles por los dos lados
fn plant_quads(out: &mut Vec<Vertex>, p: [i32; 3], b: u8) {
    let layer = layer(b, SIDE);
    let [x, y, z] = p;
    let diags = [
        [[x, y, z], [x + 1, y, z + 1], [x + 1, y + 1, z + 1], [x, y + 1, z]],
        [[x + 1, y, z], [x, y, z + 1], [x, y + 1, z + 1], [x + 1, y + 1, z]],
    ];
    for d in diags {
        for order in [[0, 1, 2, 3], [1, 0, 3, 2]] {
            for k in order {
                out.push(pack(d[k], layer, PLANT_NORMAL, 3, k as u32, 0));
            }
        }
    }
}

/// malla de un chunk: (opaca + recortada por alfa, transparente: agua y cristal)
pub fn build_chunk(w: &World, cx: i32, cz: i32) -> (Vec<Vertex>, Vec<Vertex>) {
    let mut solid = Vec::new();
    let mut water = Vec::new();
    const D: [[i32; 3]; 6] = [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]];
    for y in 0..SY {
        for z in cz * CHUNK..(cz + 1) * CHUNK {
            for x in cx * CHUNK..(cx + 1) * CHUNK {
                let b = w.get(x, y, z);
                if b == AIR {
                    continue;
                }
                if plant(b) {
                    plant_quads(&mut solid, [x, y, z], b);
                    continue;
                }
                for (n, d) in D.iter().enumerate() {
                    let nb = w.get(x + d[0], y + d[1], z + d[2]);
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
        out.push(pack([x, y, z], layer, 2, 3, k as u32, flags));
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
