//! Mundo: bloques, generación, texturas, física del jugador y selección de bloque.

// ------------------------------------------------------------------ constantes
pub const SX: i32 = 256;
pub const SZ: i32 = 256;
pub const SY: i32 = 64;
pub const SEA: i32 = 20;
pub const DT: f32 = 1.0 / 120.0;

pub const AIR: u8 = 0;
pub const GRASS: u8 = 1;
pub const DIRT: u8 = 2;
pub const STONE: u8 = 3;
pub const LOG: u8 = 4;
pub const LEAVES: u8 = 5;
pub const SAND: u8 = 6;
pub const PLANKS: u8 = 7;
pub const BRICK: u8 = 8;
pub const GLASS: u8 = 9;
pub const WATER: u8 = 10;
pub const TALLGRASS: u8 = 11;
pub const ROSE: u8 = 12;
pub const DANDELION: u8 = 13;
pub const NBLOCKS: usize = 14;

pub const TOP: usize = 0;
pub const BOTTOM: usize = 1;
pub const SIDE: usize = 2;

/// capa de la textura de una cara de un bloque
pub fn layer(b: u8, face: usize) -> u32 {
    (b as usize * 3 + face) as u32
}

/// bloque opaco: tapa por completo lo que hay detrás
pub fn opaque(b: u8) -> bool {
    matches!(b, GRASS | DIRT | STONE | LOG | SAND | PLANKS | BRICK)
}

pub fn plant(b: u8) -> bool {
    matches!(b, TALLGRASS | ROSE | DANDELION)
}

/// tapa la luz ambiental (oclusión por vértice)
pub fn occludes(b: u8) -> bool {
    opaque(b) || b == LEAVES
}

// ------------------------------------------------------------------ utilidades
pub fn hash(x: i32, z: i32, s: i32) -> u32 {
    let mut h = (x as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((z as u32).wrapping_mul(668_265_263))
        .wrapping_add((s as u32).wrapping_mul(1_442_695_041));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^ (h >> 16)
}

pub fn rnd(x: i32, z: i32, s: i32) -> f32 {
    (hash(x, z, s) & 0xffff) as f32 / 65536.0
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn frac(v: f32) -> f32 {
    v - v.floor()
}

pub fn ifloor(v: f32) -> i32 {
    v.floor() as i32
}

fn noise(x: f32, z: f32, cell: f32, s: i32) -> f32 {
    let (gx, gz) = (x / cell, z / cell);
    let (ix, iz) = (ifloor(gx), ifloor(gz));
    let (tx, tz) = (smooth(frac(gx)), smooth(frac(gz)));
    lerp(
        lerp(rnd(ix, iz, s), rnd(ix + 1, iz, s), tx),
        lerp(rnd(ix, iz + 1, s), rnd(ix + 1, iz + 1, s), tx),
        tz,
    )
}

// ------------------------------------------------------------------ mundo
pub struct World {
    pub blocks: Vec<u8>,
    pub seed: i32,
}

impl World {
    pub fn new(seed: i32) -> Self {
        let mut w = World { blocks: vec![0; (SX * SZ * SY) as usize], seed };
        w.generate();
        w
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32, z: i32) -> u8 {
        if y < 0 {
            return STONE;
        }
        if y >= SY {
            return AIR;
        }
        if (x as u32) >= SX as u32 || (z as u32) >= SZ as u32 {
            // fuera de la isla: océano con fondo de arena
            return if y > SEA { AIR } else if y < SEA - 5 { SAND } else { WATER };
        }
        // SAFETY: coordenadas comprobadas arriba
        unsafe { *self.blocks.get_unchecked((x + (z << 8) + (y << 16)) as usize) }
    }

    pub fn set(&mut self, x: i32, y: i32, z: i32, b: u8) {
        if (0..SX).contains(&x) && (0..SY).contains(&y) && (0..SZ).contains(&z) {
            self.blocks[(x + (z << 8) + (y << 16)) as usize] = b;
        }
    }

    /// sólido para la física (los bordes de la isla son pared)
    pub fn solid(&self, x: i32, y: i32, z: i32) -> bool {
        if !(0..SX).contains(&x) || !(0..SZ).contains(&z) {
            return true;
        }
        let b = self.get(x, y, z);
        b != AIR && b != WATER && !plant(b)
    }

    pub fn top(&self, x: i32, z: i32) -> i32 {
        (0..SY).rev().find(|&y| self.solid(x, y, z)).unwrap_or(-1)
    }

    fn generate(&mut self) {
        let s = self.seed;
        for x in 0..SX {
            for z in 0..SZ {
                let (fx, fz) = (x as f32, z as f32);
                let mut hf = 15.0 + noise(fx, fz, 42.0, s) * 22.0 + noise(fx, fz, 12.0, s + 1) * 6.0;
                hf += 26.0 * (noise(fx, fz, 30.0, s + 2) - 0.62).max(0.0);
                let e = x.min(SX - 1 - x).min(z).min(SZ - 1 - z);
                if e < 26 {
                    hf -= (26 - e) as f32 * 0.75;
                }
                let h = hf.max(4.0) as i32;
                for y in 0..=h.max(SEA) {
                    let mut b = if y > h {
                        WATER
                    } else if y < h - 3 {
                        STONE
                    } else if h <= SEA + 1 {
                        SAND
                    } else if y == h {
                        GRASS
                    } else {
                        DIRT
                    };
                    if h > 40 && b == GRASS {
                        b = STONE;
                    }
                    self.set(x, y, z, b);
                }
            }
        }
        for x in 3..SX - 3 {
            for z in 3..SZ - 3 {
                // bosques: más árboles donde el ruido lo dice
                let forest = noise(x as f32, z as f32, 40.0, s + 30);
                if rnd(x, z, s + 9) < 0.004 + 0.03 * ((forest - 0.45) * 2.0).clamp(0.0, 1.0) {
                    self.tree(x, z);
                }
            }
        }
        // hierba alta y flores
        for x in 0..SX {
            for z in 0..SZ {
                let h = self.top(x, z);
                if h < 0 || h >= SY - 1 || self.get(x, h, z) != GRASS || self.get(x, h + 1, z) != AIR {
                    continue;
                }
                // hierba densa casi por todas partes, con claros y manchas de flores
                let r = rnd(x, z, s + 21);
                let patch = noise(x as f32, z as f32, 9.0, s + 22);
                let flowers = noise(x as f32, z as f32, 14.0, s + 24);
                if r < 0.05 * ((flowers - 0.55) * 4.0).clamp(0.0, 1.0) + 0.006 {
                    self.set(x, h + 1, z, if hash(x, z, s + 23) & 1 == 0 { ROSE } else { DANDELION });
                } else if r < 0.35 + 0.5 * patch {
                    self.set(x, h + 1, z, TALLGRASS);
                }
            }
        }
    }

    /// árbol con copa orgánica: una masa de hojas irregular (ruido) sobre un tronco
    fn tree(&mut self, x: i32, z: i32) {
        let h = self.top(x, z);
        if self.get(x, h, z) != GRASS || h > SY - 14 {
            return;
        }
        let s = self.seed;
        let big = hash(x, z, s + 5) % 10 >= 7;
        let th = if big { 7 + (hash(x, z, s + 3) % 3) as i32 } else { 5 + (hash(x, z, s + 3) % 3) as i32 };
        let r: f32 = if big { 3.6 } else { 2.6 };
        let cy = h + th - if big { 1 } else { 0 };
        let ri = r.ceil() as i32 + 1;
        for dy in -ri..=ri {
            for dx in -ri..=ri {
                for dz in -ri..=ri {
                    let (fx, fy, fz) = (dx as f32, dy as f32 * 1.25, dz as f32);
                    let d = (fx * fx + fy * fy + fz * fz).sqrt() + (rnd(x * 7 + dx, z * 7 + dz, s + dy * 13) - 0.5) * 1.4;
                    if d < r && dy >= -2 {
                        let (px, py, pz) = (x + dx, cy + dy, z + dz);
                        if self.get(px, py, pz) == AIR || plant(self.get(px, py, pz)) {
                            self.set(px, py, pz, LEAVES);
                        }
                    }
                }
            }
        }
        for i in 1..=th {
            self.set(x, h + i, z, LOG);
        }
        // ramas en los árboles grandes
        if big {
            for k in 0..3 {
                let a = rnd(x, z, s + 40 + k) * std::f32::consts::TAU;
                let (bx, bz) = (a.cos(), a.sin());
                let by = h + th - 3 + k;
                for l in 1..=2 {
                    self.set(x + (bx * l as f32).round() as i32, by + l / 2, z + (bz * l as f32).round() as i32, LOG);
                }
            }
        }
    }

    /// DDA por la rejilla: primer bloque (que no sea agua) en la dirección d.
    /// Devuelve (celda tocada, celda vacía delante de la cara).
    pub fn pick(&self, o: [f32; 3], d: [f32; 3], maxd: f32) -> Option<([i32; 3], [i32; 3])> {
        let mut c = [ifloor(o[0]), ifloor(o[1]), ifloor(o[2])];
        let mut step = [0i32; 3];
        let mut tdelta = [f32::INFINITY; 3];
        let mut tmax = [f32::INFINITY; 3];
        for a in 0..3 {
            if d[a] > 0.0 {
                step[a] = 1;
                tdelta[a] = 1.0 / d[a];
                tmax[a] = ((c[a] + 1) as f32 - o[a]) * tdelta[a];
            } else if d[a] < 0.0 {
                step[a] = -1;
                tdelta[a] = -1.0 / d[a];
                tmax[a] = (o[a] - c[a] as f32) * tdelta[a];
            }
        }
        loop {
            let a = if tmax[0] < tmax[1] && tmax[0] < tmax[2] { 0 } else if tmax[1] < tmax[2] { 1 } else { 2 };
            let prev = c;
            c[a] += step[a];
            if tmax[a] > maxd {
                return None;
            }
            tmax[a] += tdelta[a];
            let b = self.get(c[0], c[1], c[2]);
            if b != AIR && b != WATER {
                return Some((c, prev));
            }
        }
    }
}

// ------------------------------------------------------------------ jugador
pub struct Player {
    pub p: [f32; 3],
    pub vy: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub ground: bool,
    pub inwater: bool,
    acc: f32,
    /// altura de los pies que se muestra: sigue a la física con suavidad, así
    /// subir un escalón del terreno se nota como una rampa
    pub ey: f32,
}

impl Player {
    pub fn spawn(w: &World) -> Self {
        let (mut x, mut z) = (SX / 2, SZ / 2);
        for i in 0..400 {
            let t = w.top(x, z);
            if t > SEA && w.get(x, t, z) == GRASS {
                break;
            }
            x = SX / 2 - 40 + (hash(i, 1, w.seed) % 80) as i32;
            z = SZ / 2 - 40 + (hash(i, 2, w.seed) % 80) as i32;
        }
        Player {
            p: [x as f32 + 0.5, (w.top(x, z) + 1) as f32, z as f32 + 0.5],
            vy: 0.0,
            yaw: 0.6,
            pitch: -0.12,
            ground: false,
            inwater: false,
            acc: 0.0,
            ey: (w.top(x, z) + 1) as f32,
        }
    }

    pub fn eye(&self) -> [f32; 3] {
        [self.p[0], self.ey + 1.62, self.p[2]]
    }

    pub fn forward(&self) -> [f32; 3] {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        [sy * cp, sp, cy * cp]
    }

    pub fn collide(w: &World, x: f32, y: f32, z: f32) -> bool {
        for i in ifloor(x - 0.3)..=ifloor(x + 0.3) {
            for j in ifloor(y)..=ifloor(y + 1.79) {
                for k in ifloor(z - 0.3)..=ifloor(z + 0.3) {
                    if w.solid(i, j, k) {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn update(&mut self, w: &World, dt: f32, mx: f32, mz: f32, jump: bool) {
        self.acc += dt.clamp(0.0, 0.1);
        let mut n = 0;
        while self.acc >= DT && n < 16 {
            self.step(w, mx, mz, jump);
            self.acc -= DT;
            n += 1;
        }
        let d = self.p[1] - self.ey;
        if d.abs() > 2.5 || d < -0.0 && self.vy < -0.1 && !self.ground {
            self.ey = self.p[1];
        } else {
            self.ey += d * (1.0 - (-dt.clamp(0.0, 0.1) * 11.0).exp());
        }
    }

    fn step(&mut self, w: &World, mx: f32, mz: f32, jump: bool) {
        let [px, py, pz] = self.p;
        self.inwater = w.get(ifloor(px), ifloor(py + 0.5), ifloor(pz)) == WATER;
        let spd = if self.inwater { 2.6 } else { 4.4 };
        let (sy, cy) = self.yaw.sin_cos();
        let vx = (sy * mz - cy * mx) * spd;
        let vz = (cy * mz + sy * mx) * spd;
        let mut blocked = false;
        // subir escalones de un bloque andando (como una rampa) en vez de saltar
        let can_step = self.ground && !self.inwater;
        let nx = self.p[0] + vx * DT;
        if Self::collide(w, nx, self.p[1], self.p[2]) {
            let up = self.p[1].floor() + 1.0;
            if can_step && up - self.p[1] <= 1.01 && !Self::collide(w, nx, up, self.p[2]) && !Self::collide(w, self.p[0], up, self.p[2]) {
                self.p[1] = up;
                self.p[0] = nx;
            } else {
                blocked = true
            }
        } else {
            self.p[0] = nx
        }
        let nz = self.p[2] + vz * DT;
        if Self::collide(w, self.p[0], self.p[1], nz) {
            let up = self.p[1].floor() + 1.0;
            if can_step && up - self.p[1] <= 1.01 && !Self::collide(w, self.p[0], up, nz) && !Self::collide(w, self.p[0], up, self.p[2]) {
                self.p[1] = up;
                self.p[2] = nz;
            } else {
                blocked = true
            }
        } else {
            self.p[2] = nz
        }
        if self.inwater {
            self.vy = self.vy * 0.96 - 9.0 * DT;
            if jump || blocked {
                self.vy = (self.vy + 30.0 * DT).min(4.0);
            }
            self.vy = self.vy.max(-4.0);
        } else {
            if self.ground && (jump || blocked) {
                self.vy = 8.2;
                self.ground = false;
            }
            self.vy = (self.vy - 26.0 * DT).max(-45.0);
        }
        let ny = self.p[1] + self.vy * DT;
        if Self::collide(w, self.p[0], ny, self.p[2]) {
            if self.vy < 0.0 {
                self.ground = true;
                let snap = ny.floor() + 1.0;
                if !Self::collide(w, self.p[0], snap, self.p[2]) {
                    self.p[1] = snap;
                }
            }
            self.vy = 0.0;
        } else {
            self.p[1] = ny;
            self.ground = false;
        }
    }
}
