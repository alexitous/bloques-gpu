//! Cielo físico: dispersión simple de Rayleigh (aire) y Mie (aerosoles),
//! integrada numéricamente para cada dirección. Se calcula en la CPU una vez
//! (la posición del sol no cambia mientras se juega) y se sube a la GPU como
//! una textura equirectangular en HDR. De ahí salen también el color del sol
//! y la luz ambiente del cielo.

pub const LUT_W: usize = 128;
pub const LUT_H: usize = 64;

const RE: f32 = 6_371_000.0; // radio de la Tierra
const RA: f32 = 6_471_000.0; // radio de la atmósfera
const HR: f32 = 8000.0; // altura de escala Rayleigh
const HM: f32 = 1200.0; // altura de escala Mie
const BR: [f32; 3] = [5.8e-6, 13.5e-6, 33.1e-6];
const BM: f32 = 21e-6;
const G: f32 = 0.76;
pub const SUN_I: f32 = 20.0; // intensidad del sol
const ALT: f32 = 200.0; // altura del observador

type V = [f32; 3];

fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: V, k: f32) -> V {
    [a[0] * k, a[1] * k, a[2] * k]
}

/// distancias a las que el rayo (origen o, dirección d) corta la esfera de radio r
fn sphere(o: V, d: V, r: f32) -> Option<(f32, f32)> {
    let b = dot(o, d);
    let c = dot(o, o) - r * r;
    let disc = b * b - c;
    if disc < 0.0 {
        return None;
    }
    let s = disc.sqrt();
    Some((-b - s, -b + s))
}

/// profundidad óptica (Rayleigh, Mie) desde p hasta el borde de la atmósfera en dirección d
fn optical_depth(p: V, d: V, steps: usize) -> Option<(f32, f32)> {
    if let Some((t0, _)) = sphere(p, d, RE)
        && t0 > 0.0
    {
        return None; // la Tierra tapa el sol
    }
    let (_, t1) = sphere(p, d, RA)?;
    let ds = t1 / steps as f32;
    let (mut r, mut m) = (0.0, 0.0);
    for i in 0..steps {
        let q = add(p, scale(d, (i as f32 + 0.5) * ds));
        let h = dot(q, q).sqrt() - RE;
        r += (-h / HR).exp() * ds;
        m += (-h / HM).exp() * ds;
    }
    Some((r, m))
}

/// radiancia del cielo en la dirección d con el sol en s
pub fn sky(d: V, s: V) -> V {
    let o = [0.0, RE + ALT, 0.0];
    let Some((_, t_atm)) = sphere(o, d, RA) else { return [0.0; 3] };
    let mut tmax = t_atm;
    if let Some((t0, _)) = sphere(o, d, RE)
        && t0 > 0.0
    {
        tmax = t0;
    }
    let steps = 24;
    let ds = tmax / steps as f32;
    let (mut odr, mut odm) = (0.0, 0.0);
    let (mut sr, mut sm) = ([0.0f32; 3], [0.0f32; 3]);
    for i in 0..steps {
        let p = add(o, scale(d, (i as f32 + 0.5) * ds));
        let h = dot(p, p).sqrt() - RE;
        let (hr, hm) = ((-h / HR).exp() * ds, (-h / HM).exp() * ds);
        odr += hr;
        odm += hm;
        if let Some((lr, lm)) = optical_depth(p, s, 8) {
            for c in 0..3 {
                let tau = BR[c] * (odr + lr) + BM * 1.1 * (odm + lm);
                let att = (-tau).exp();
                sr[c] += att * hr;
                sm[c] += att * hm;
            }
        }
    }
    let mu = dot(d, s);
    let pr = 3.0 / (16.0 * std::f32::consts::PI) * (1.0 + mu * mu);
    let pm = 3.0 / (8.0 * std::f32::consts::PI) * ((1.0 - G * G) * (1.0 + mu * mu))
        / ((2.0 + G * G) * (1.0 + G * G - 2.0 * G * mu).powf(1.5));
    let mut out = [0.0; 3];
    for c in 0..3 {
        out[c] = SUN_I * (sr[c] * BR[c] * pr + sm[c] * BM * pm);
    }
    // aproximación de la dispersión múltiple: el horizonte real es blanquecino, no naranja
    let lum = 0.2126 * out[0] + 0.7152 * out[1] + 0.0722 * out[2];
    let w = (-d[1].max(0.0) * 9.0).exp() * 0.55;
    let haze = [lum * 0.9, lum * 0.97, lum * 1.08];
    for c in 0..3 {
        out[c] = out[c] * (1.0 - w) + haze[c] * w;
    }
    // bajo el horizonte: suelo/mar lejano, oscuro y azulado
    if d[1] < 0.0 {
        let k = (-d[1] * 8.0).min(1.0);
        let horizon = sky([d[0], 0.0, d[2]], s);
        for c in 0..3 {
            out[c] = horizon[c] * (1.0 - 0.6 * k);
        }
    }
    out
}

/// color del sol que llega al suelo (ya atenuado por la atmósfera)
pub fn sun_color(s: V) -> V {
    let o = [0.0, RE + ALT, 0.0];
    match optical_depth(o, s, 32) {
        Some((r, m)) => {
            let mut c = [0.0; 3];
            for i in 0..3 {
                c[i] = SUN_I * (-(BR[i] * r + BM * 1.1 * m)).exp();
            }
            c
        }
        None => [0.0; 3],
    }
}

/// dirección de la columna (u, v) de la textura; más resolución cerca del horizonte
pub fn lut_dir(u: f32, v: f32) -> V {
    let az = (u - 0.5) * std::f32::consts::TAU;
    let k = (v - 0.5) * 2.0;
    let e = k.signum() * k * k * std::f32::consts::FRAC_PI_2;
    [e.cos() * az.cos(), e.sin(), e.cos() * az.sin()]
}

pub struct Sky {
    pub lut: Vec<[f32; 3]>,
    pub sun: [f32; 3],
    pub amb_up: [f32; 3],
    pub amb_side: [f32; 3],
    pub amb_down: [f32; 3],
}

pub fn build(s: V) -> Sky {
    let mut lut = vec![[0.0f32; 3]; LUT_W * LUT_H];
    for j in 0..LUT_H {
        for i in 0..LUT_W {
            let d = lut_dir((i as f32 + 0.5) / LUT_W as f32, (j as f32 + 0.5) / LUT_H as f32);
            lut[j * LUT_W + i] = sky(d, s);
        }
    }
    let sun = sun_color(s);
    // irradiancia del cielo (dividida por pi) para normales hacia arriba y horizontales
    let (mut up, mut side) = ([0.0f32; 3], [0.0f32; 3]);
    let (mut wu, mut ws) = (0.0, 0.0);
    for j in 0..LUT_H {
        for i in (0..LUT_W).step_by(4) {
            let d = lut_dir((i as f32 + 0.5) / LUT_W as f32, (j as f32 + 0.5) / LUT_H as f32);
            if d[1] <= 0.0 {
                continue;
            }
            let l = lut[j * LUT_W + i];
            let w = d[1].max(0.0) * (1.0 - d[1] * d[1]).sqrt().max(0.05); // cos x área (aprox.)
            up = add(up, scale(l, w));
            wu += w;
            let ws_ = d[0].max(0.0) * (1.0 - d[1] * d[1]).sqrt().max(0.05);
            side = add(side, scale(l, ws_));
            ws += ws_;
        }
    }
    let amb_up = scale(up, 1.0 / wu);
    let side_sky = scale(side, 0.5 / ws);
    // rebote del suelo iluminado (albedo ~0.25)
    let ground = scale(add(scale(sun, s[1].max(0.0) / std::f32::consts::PI), amb_up), 0.25);
    let amb_side = add(side_sky, scale(ground, 0.5));
    Sky { lut, sun, amb_up, amb_side, amb_down: ground }
}
