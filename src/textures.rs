//! Texturas realistas de 128x128 generadas por código: color (sRGB + alfa),
//! normal map (a partir de un mapa de alturas) y rugosidad.
//! Todo es periódico (se repite sin costuras) porque cada cara de bloque es
//! una repetición de la textura.

use crate::world::*;

pub const TEX: usize = 128;
const P: f32 = TEX as f32;

/// material de un texel
#[derive(Clone, Copy, Default)]
pub struct Texel {
    pub rgb: [f32; 3], // lineal 0..1
    pub alpha: f32,
    pub height: f32, // 0..1
    pub rough: f32,
}

fn t(rgb: [f32; 3], height: f32, rough: f32) -> Texel {
    Texel { rgb, alpha: 1.0, height, rough }
}

// ------------------------------------------------------------------ ruido periódico
fn h3(x: i32, y: i32, s: u32) -> f32 {
    rnd(x, y, s as i32)
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t)]
}

fn mul3(a: [f32; 3], k: f32) -> [f32; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

fn sstep(e0: f32, e1: f32, x: f32) -> f32 {
    smooth(((x - e0) / (e1 - e0)).clamp(0.0, 1.0))
}

/// ruido de valor que se repite cada `fx` x `fy` celdas a lo ancho de la textura
fn vnoise(x: f32, y: f32, fx: i32, fy: i32, s: u32) -> f32 {
    let gx = x / P * fx as f32;
    let gy = y / P * fy as f32;
    let (ix, iy) = (gx.floor() as i32, gy.floor() as i32);
    let (tx, ty) = (smooth(gx - ix as f32), smooth(gy - iy as f32));
    let w = |a: i32, n: i32| a.rem_euclid(n);
    let v = |a: i32, b: i32| h3(w(a, fx), w(b, fy), s);
    mix(mix(v(ix, iy), v(ix + 1, iy), tx), mix(v(ix, iy + 1), v(ix + 1, iy + 1), tx), ty)
}

/// fbm periódico: octavas que duplican la frecuencia
fn fbm(x: f32, y: f32, f: i32, oct: u32, s: u32) -> f32 {
    fbm2(x, y, f, f, oct, s)
}

fn fbm2(x: f32, y: f32, fx: i32, fy: i32, oct: u32, s: u32) -> f32 {
    let (mut sum, mut amp, mut norm) = (0.0, 1.0, 0.0);
    for o in 0..oct {
        sum += amp * vnoise(x, y, fx << o, fy << o, s + o * 101);
        norm += amp;
        amp *= 0.5;
    }
    sum / norm
}

/// Worley periódico: (distancia al punto más cercano, al segundo, id de la celda)
fn worley(x: f32, y: f32, cells: i32, s: u32) -> (f32, f32, u32) {
    let gx = x / P * cells as f32;
    let gy = y / P * cells as f32;
    let (ix, iy) = (gx.floor() as i32, gy.floor() as i32);
    let (mut d1, mut d2, mut id) = (9.0f32, 9.0f32, 0u32);
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (cx, cy) = (ix + dx, iy + dy);
            let (wx, wy) = (cx.rem_euclid(cells), cy.rem_euclid(cells));
            let px = cx as f32 + h3(wx, wy, s);
            let py = cy as f32 + h3(wx, wy, s + 7);
            let d = ((px - gx).powi(2) + (py - gy).powi(2)).sqrt();
            if d < d1 {
                d2 = d1;
                d1 = d;
                id = (wx + wy * cells) as u32;
            } else if d < d2 {
                d2 = d;
            }
        }
    }
    (d1, d2, id)
}

fn srgb(c: [f32; 3]) -> [f32; 3] {
    // colores elegidos en sRGB -> lineal
    [c[0].powf(2.2), c[1].powf(2.2), c[2].powf(2.2)]
}

// ------------------------------------------------------------------ materiales
fn grass_top(x: f32, y: f32) -> Texel {
    let low = fbm(x, y, 3, 3, 11);
    let blades = fbm2(x, y, 48, 24, 2, 12);
    let fine = h3(x as i32, y as i32, 13);
    let clump = 1.0 - worley(x, y, 20, 14).0.min(1.0);
    let k = 0.45 * blades + 0.25 * clump + 0.15 * fine + 0.15 * low;
    let mut c = mix3(srgb([0.1, 0.19, 0.05]), srgb([0.3, 0.45, 0.15]), k);
    // manchas algo más secas
    let dry = sstep(0.62, 0.8, fbm(x, y, 4, 3, 15));
    c = mix3(c, srgb([0.48, 0.5, 0.22]), dry * 0.45);
    t(c, k, 0.85)
}

fn dirt(x: f32, y: f32) -> Texel {
    let n = fbm(x, y, 6, 5, 21);
    let (f1, _, id) = worley(x, y, 18, 22);
    let mut c = mix3(srgb([0.26, 0.17, 0.1]), srgb([0.44, 0.31, 0.2]), n);
    let mut h = n * 0.5;
    let pebble = f1 < 0.3 && h3(id as i32, 0, 23) > 0.45;
    if pebble {
        let k = (1.0 - f1 / 0.3).sqrt();
        let g = 0.38 + 0.2 * h3(id as i32, 1, 24);
        c = mix3(c, srgb([g + 0.06, g, g - 0.04]), 0.85);
        h = 0.5 + 0.5 * k;
    }
    c = mul3(c, 0.88 + 0.24 * h3(x as i32, y as i32, 25));
    t(c, h, 0.95)
}

fn grass_side(x: f32, y: f32) -> Texel {
    let edge = 14.0 + 16.0 * fbm2(x, 0.0, 16, 1, 3, 31) + 10.0 * (h3(x as i32, 0, 32) - 0.5).max(0.0) * 2.0;
    if y < edge {
        let mut g = grass_top(x, y * 2.0);
        g.rgb = mul3(g.rgb, 0.85 + 0.15 * (1.0 - y / edge));
        g.height = 0.6 + 0.4 * g.height;
        return g;
    }
    let mut d = dirt(x, y);
    // sombra justo debajo del césped
    d.rgb = mul3(d.rgb, 0.55 + 0.45 * sstep(0.0, 14.0, y - edge));
    d
}

fn stone(x: f32, y: f32) -> Texel {
    let n = fbm(x, y, 4, 6, 41);
    let (f1, f2, _) = worley(x, y, 5, 42);
    let crack = 1.0 - sstep(0.0, 0.05, f2 - f1);
    let speck = h3(x as i32, y as i32, 43);
    let g = 0.3 + 0.28 * n + 0.06 * (speck - 0.5);
    let mut c = [g, g * 0.99, g * 0.97];
    c = mul3(c, 1.0 - 0.55 * crack);
    let h = (n * 0.8 + 0.2) * (1.0 - 0.8 * crack);
    t(srgb(c), h, 0.72 - 0.1 * n)
}

fn bark(x: f32, y: f32) -> Texel {
    let warp = fbm2(x, y, 6, 2, 3, 51);
    let ridge = ((x / P * 9.0 + warp * 1.6) * std::f32::consts::PI).sin().abs();
    let streak = fbm2(x, y, 24, 3, 3, 52);
    let h = ridge.powf(0.6) * 0.7 + streak * 0.3;
    let c = mix3(srgb([0.16, 0.1, 0.06]), srgb([0.38, 0.27, 0.17]), h);
    t(c, h, 0.9)
}

fn log_top(x: f32, y: f32) -> Texel {
    let (dx, dy) = (x - 63.5, y - 63.5);
    let r = (dx * dx + dy * dy).sqrt() + 5.0 * fbm(x, y, 4, 3, 61);
    if r > 57.0 {
        return bark(x, y);
    }
    let ring = (r * 0.85).sin() * 0.5 + 0.5;
    let n = fbm(x, y, 16, 3, 62);
    let c = mix3(srgb([0.5, 0.35, 0.2]), srgb([0.7, 0.54, 0.34]), ring * 0.6 + n * 0.4);
    let crack = if (dy.atan2(dx) * 3.0 + 1.3).sin().abs() < 0.015 && r > 10.0 { 0.5 } else { 1.0 };
    t(mul3(c, crack), ring * 0.3 + 0.5, 0.75)
}

fn leaves(x: f32, y: f32) -> Texel {
    // dos capas de hojas (celdas de Worley) con huecos entre ellas
    for (layer, cells) in [(0u32, 11), (1, 15)] {
        let ox = if layer == 1 { 37.0 } else { 0.0 };
        let (f1, _, id) = worley(x + ox, y + ox * 0.6, cells, 71 + layer);
        let size = 0.36 + 0.14 * h3(id as i32, layer as i32, 72);
        if f1 < size {
            let k = 1.0 - f1 / size;
            let g = h3(id as i32, 5, 73);
            let mut c = mix3(srgb([0.1, 0.22, 0.05]), srgb([0.3, 0.48, 0.12]), g);
            c = mul3(c, 0.7 + 0.3 * k + 0.1 * h3(x as i32, y as i32, 74));
            return Texel { rgb: c, alpha: 1.0, height: k * 0.8 + layer as f32 * 0.2, rough: 0.55 };
        }
    }
    Texel { rgb: srgb([0.1, 0.2, 0.05]), alpha: 0.0, height: 0.0, rough: 1.0 }
}

fn sand(x: f32, y: f32) -> Texel {
    let ripple = (((y + 9.0 * fbm(x, y, 3, 3, 81)) / P * 6.0) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
    let grain = h3(x as i32, y as i32, 82);
    let n = fbm(x, y, 8, 3, 83);
    let c = mul3(srgb([0.74, 0.66, 0.5]), 0.86 + 0.1 * n + 0.1 * (grain - 0.5) * 2.0);
    t(c, ripple * 0.5 + grain * 0.3, 0.92)
}

fn planks(x: f32, y: f32) -> Texel {
    let board = (y / 32.0).floor() as i32;
    let by = y - board as f32 * 32.0;
    let seam_x = (h3(board, 0, 91) * P).floor();
    let bs = h3(board, 1, 92);
    let grain_n = fbm2(x, y, 2, 16, 3, 93 + board as u32);
    let grain = ((y / P * 40.0 + grain_n * 4.0 + bs * 10.0) * std::f32::consts::PI).sin() * 0.5 + 0.5;
    let mut c = mix3(srgb([0.45, 0.3, 0.17]), srgb([0.66, 0.48, 0.29]), 0.35 + 0.35 * grain + 0.3 * bs);
    let mut h = 0.7 + 0.15 * grain;
    // juntas entre tablones y corte vertical
    let gap = by < 1.5 || by > 30.5 || (x - seam_x).abs() < 1.0;
    if gap {
        c = mul3(c, 0.3);
        h = 0.05;
    }
    // clavos
    for nx in [seam_x + 6.0, seam_x - 6.0] {
        let d = ((x - nx.rem_euclid(P)).powi(2) + (by - 16.0).powi(2)).sqrt();
        if d < 1.8 {
            c = srgb([0.2, 0.2, 0.22]);
            h = 0.85;
        }
    }
    t(c, h, if gap { 1.0 } else { 0.65 })
}

fn brick(x: f32, y: f32) -> Texel {
    let row = (y / 32.0).floor() as i32;
    let off = if row & 1 == 1 { 32.0 } else { 0.0 };
    let bx = (x + off).rem_euclid(P);
    let col = (bx / 64.0).floor() as i32;
    let (lx, ly) = (bx - col as f32 * 64.0, y - row as f32 * 32.0);
    let dm = lx.min(64.0 - lx).min(ly).min(32.0 - ly); // distancia al mortero
    let n = fbm(x, y, 16, 3, 101);
    if dm < 2.5 {
        let c = mul3(srgb([0.62, 0.6, 0.55]), 0.85 + 0.2 * n);
        return t(c, 0.1 + 0.1 * n, 0.95);
    }
    let id = (col + row * 7) & 15;
    let bc = h3(id, row, 102);
    let mut c = mix3(srgb([0.42, 0.15, 0.1]), srgb([0.62, 0.28, 0.18]), bc);
    c = mul3(c, 0.85 + 0.25 * n + 0.1 * (h3(x as i32, y as i32, 103) - 0.5));
    let h = 0.55 + 0.35 * sstep(2.5, 6.0, dm) + 0.1 * n;
    t(c, h, 0.85)
}

fn glass(x: f32, y: f32) -> Texel {
    let edge = x.min(P - 1.0 - x).min(y).min(P - 1.0 - y);
    if edge < 4.0 {
        return t(srgb([0.8, 0.86, 0.88]), 1.0, 0.3);
    }
    Texel { rgb: [0.0; 3], alpha: 0.0, height: 0.5, rough: 0.05 }
}

fn tallgrass(x: f32, y: f32) -> Texel {
    let v = 1.0 - y / P; // 0 abajo, 1 arriba
    for i in 0..14 {
        let s = i as i32;
        let base = 8.0 + h3(s, 0, 111) * 112.0;
        let height = 0.45 + 0.5 * h3(s, 1, 112);
        let lean = (h3(s, 2, 113) - 0.5) * 40.0;
        if v > height {
            continue;
        }
        let k = v / height;
        let cx = base + lean * k * k;
        let w = 3.5 * (1.0 - k) + 0.6;
        if (x - cx).abs() < w {
            let c = mix3(srgb([0.12, 0.24, 0.05]), srgb([0.45, 0.62, 0.2]), k * 0.8 + 0.2 * h3(s, 3, 114));
            return Texel { rgb: c, alpha: 1.0, height: 0.5, rough: 0.6 };
        }
    }
    Texel { rgb: srgb([0.2, 0.35, 0.1]), alpha: 0.0, height: 0.0, rough: 1.0 }
}

fn flower(x: f32, y: f32, petal: [f32; 3], center: [f32; 3]) -> Texel {
    let (cx, cy) = (64.0, 36.0);
    let (dx, dy) = (x - cx, y - cy);
    let r = (dx * dx + dy * dy).sqrt();
    let a = dy.atan2(dx);
    if r < 7.0 {
        return t(mul3(srgb(center), 0.8 + 0.3 * h3(x as i32, y as i32, 121)), 0.9, 0.7);
    }
    let petal_r = 22.0 * (0.75 + 0.25 * (a * 5.0).cos().abs());
    if r < petal_r {
        let k = r / petal_r;
        return t(mul3(srgb(petal), 0.75 + 0.35 * (1.0 - k) + 0.1 * (a * 30.0).sin()), 0.7, 0.5);
    }
    // tallo y hojas
    if (x - 64.0 - (y - 60.0) * 0.05).abs() < 2.5 && y > 50.0 {
        return t(srgb([0.2, 0.4, 0.1]), 0.5, 0.6);
    }
    for (lx, ly, dir) in [(54.0, 92.0, -1.0), (74.0, 80.0, 1.0)] {
        let (ex, ey) = ((x - lx) * dir, y - ly);
        let ux = ex * 0.8 + ey * 0.6;
        let uy = -ex * 0.6 + ey * 0.8;
        if (ux / 14.0).powi(2) + (uy / 5.0).powi(2) < 1.0 {
            return t(srgb([0.22, 0.45, 0.12]), 0.5, 0.6);
        }
    }
    Texel { rgb: srgb([0.2, 0.4, 0.1]), alpha: 0.0, height: 0.0, rough: 1.0 }
}

/// material de un texel de la cara f del bloque b (y = 0 es arriba)
pub fn material(b: u8, f: usize, x: f32, y: f32) -> Texel {
    match b {
        GRASS => match f {
            TOP => grass_top(x, y),
            BOTTOM => dirt(x, y),
            _ => grass_side(x, y),
        },
        DIRT => dirt(x, y),
        STONE => stone(x, y),
        LOG => if f == SIDE { bark(x, y) } else { log_top(x, y) },
        LEAVES => leaves(x, y),
        SAND => sand(x, y),
        PLANKS => planks(x, y),
        BRICK => brick(x, y),
        GLASS => glass(x, y),
        TALLGRASS => tallgrass(x, y),
        ROSE => flower(x, y, [0.75, 0.08, 0.08], [0.95, 0.75, 0.2]),
        DANDELION => flower(x, y, [0.98, 0.82, 0.15], [0.85, 0.55, 0.1]),
        _ => t(srgb([0.2, 0.35, 0.6]), 0.5, 0.1),
    }
}

/// fuerza del relieve del normal map por bloque
fn bump(b: u8) -> f32 {
    match b {
        STONE => 5.0,
        BRICK => 6.0,
        LOG => 5.0,
        DIRT => 3.0,
        PLANKS => 2.5,
        GRASS => 2.5,
        LEAVES => 2.5,
        SAND => 1.5,
        _ => 1.0,
    }
}

/// genera (color RGBA sRGB, normal+rugosidad RGBA) de una capa, nivel 0
pub fn layer_maps(b: u8, f: usize) -> (Vec<u8>, Vec<u8>) {
    let n = TEX * TEX;
    let mut texels = vec![Texel::default(); n];
    if b != AIR && b != WATER {
        for y in 0..TEX {
            for x in 0..TEX {
                texels[y * TEX + x] = material(b, f, x as f32 + 0.5, y as f32 + 0.5);
            }
        }
    }
    let mut color = vec![0u8; n * 4];
    let mut normal = vec![0u8; n * 4];
    let s = bump(b);
    let hh = |x: i32, y: i32| texels[(y.rem_euclid(TEX as i32) as usize) * TEX + x.rem_euclid(TEX as i32) as usize].height;
    for y in 0..TEX as i32 {
        for x in 0..TEX as i32 {
            let tx = texels[y as usize * TEX + x as usize];
            let i = (y as usize * TEX + x as usize) * 4;
            for c in 0..3 {
                color[i + c] = (tx.rgb[c].clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8;
            }
            color[i + 3] = (tx.alpha * 255.0) as u8;
            // normal en espacio de textura: +x = +u, +y = +v (hacia abajo en la imagen)
            let nx = (hh(x - 1, y) - hh(x + 1, y)) * s;
            let ny = (hh(x, y - 1) - hh(x, y + 1)) * s;
            let l = (nx * nx + ny * ny + 1.0).sqrt();
            normal[i] = ((nx / l * 0.5 + 0.5) * 255.0) as u8;
            normal[i + 1] = ((ny / l * 0.5 + 0.5) * 255.0) as u8;
            normal[i + 2] = ((1.0 / l * 0.5 + 0.5) * 255.0) as u8;
            normal[i + 3] = (tx.rough.clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
    (color, normal)
}

/// mipmaps: color promediado en lineal (solo texels visibles) conservando la
/// cobertura de alfa; normales promediadas y renormalizadas
pub fn mips(level0: Vec<u8>, is_normal: bool) -> Vec<Vec<u8>> {
    let mut out = vec![level0];
    let mut size = TEX;
    while size > 1 {
        let prev = out.last().unwrap();
        let ns = size / 2;
        let mut next = vec![0u8; ns * ns * 4];
        for y in 0..ns {
            for x in 0..ns {
                let o = (y * ns + x) * 4;
                let px = |dx: usize, dy: usize| ((y * 2 + dy) * size + x * 2 + dx) * 4;
                if is_normal {
                    let mut v = [0f32; 4];
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        for c in 0..4 {
                            v[c] += prev[px(dx, dy) + c] as f32 / 255.0 * 0.25;
                        }
                    }
                    let n = [v[0] * 2.0 - 1.0, v[1] * 2.0 - 1.0, v[2] * 2.0 - 1.0];
                    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-4);
                    for c in 0..3 {
                        next[o + c] = ((n[c] / l * 0.5 + 0.5) * 255.0) as u8;
                    }
                    // menos detalle = superficie que parece algo más rugosa
                    next[o + 3] = ((v[3] + (1.0 - l) * 0.5).min(1.0) * 255.0) as u8;
                } else {
                    let (mut acc, mut alpha, mut n) = ([0f32; 3], 0f32, 0f32);
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let i = px(dx, dy);
                        let a = prev[i + 3] as f32 / 255.0;
                        alpha += a;
                        if a > 0.0 {
                            for c in 0..3 {
                                acc[c] += (prev[i + c] as f32 / 255.0).powf(2.2);
                            }
                            n += 1.0;
                        }
                    }
                    for c in 0..3 {
                        next[o + c] = if n > 0.0 { ((acc[c] / n).powf(1.0 / 2.2) * 255.0) as u8 } else { 0 };
                    }
                    next[o + 3] = ((alpha / 4.0 * 1.3).min(1.0) * 255.0) as u8;
                }
            }
        }
        out.push(next);
        size = ns;
    }
    out
}
