// Común a todos los shaders: uniformes, decodificación de vértices, ruido y tonemapping.

struct U {
  view_proj: mat4x4<f32>,
  inv_vp: mat4x4<f32>,
  sun_vp0: mat4x4<f32>,   // cascada de sombras cercana
  sun_vp1: mat4x4<f32>,   // cascada lejana
  prev_vp: mat4x4<f32>,   // view_proj del fotograma anterior (sin jitter), para el TAA
  cam: vec4<f32>,         // xyz ojo, w tiempo
  sun: vec4<f32>,         // xyz dirección al sol, w distancia de visión
  sun_col: vec4<f32>,     // rgb irradiancia del sol, w exposición
  amb_up: vec4<f32>,      // rgb luz del cielo desde arriba, w nivel del mar
  amb_side: vec4<f32>,    // rgb luz ambiente horizontal, w pasos de SSR
  amb_down: vec4<f32>,    // rgb rebote del suelo, w calidad (0 baja, 1 alta)
  screen: vec4<f32>,      // ancho, alto, 1/ancho, 1/alto (resolución interna)
  params: vec4<f32>,      // x bajo el agua, y salida sRGB, z escala HDR, w texel de sombra
  near_far: vec4<f32>,    // near, far, sol en pantalla (x, y)
  aim: vec4<f32>,         // bloque apuntado, w = 1 si hay
  extra: vec4<f32>,       // x visibilidad del sol en pantalla, y historial TAA válido
  taa: vec4<f32>,         // xy jitter (uv), z TAA activo, w número de fotograma
};

const PI: f32 = 3.14159265;
const LEAVES_L0: u32 = 15u;   // capas de textura de las hojas (5 * 3 ..)
const GLASS_L0: u32 = 27u;
const WATER_L0: u32 = 30u;

fn normal_of(n: u32) -> vec3<f32> {
  switch n {
    case 0u: { return vec3<f32>(1.0, 0.0, 0.0); }
    case 1u: { return vec3<f32>(-1.0, 0.0, 0.0); }
    case 2u: { return vec3<f32>(0.0, 1.0, 0.0); }
    case 3u: { return vec3<f32>(0.0, -1.0, 0.0); }
    case 4u: { return vec3<f32>(0.0, 0.0, 1.0); }
    case 5u: { return vec3<f32>(0.0, 0.0, -1.0); }
    default: { return vec3<f32>(0.0, 1.0, 0.0); }
  }
}

// ejes de la textura en el mundo (+u, +v) para cada cara
fn tangent_of(n: u32) -> vec3<f32> {
  if (n < 2u) { return vec3<f32>(0.0, 0.0, 1.0); }
  return vec3<f32>(1.0, 0.0, 0.0);
}
fn bitangent_of(n: u32) -> vec3<f32> {
  if (n == 2u || n == 3u) { return vec3<f32>(0.0, 0.0, 1.0); }
  return vec3<f32>(0.0, -1.0, 0.0);
}

fn hash2(p: vec2<i32>) -> f32 {
  var h = u32(p.x) * 374761393u + u32(p.y) * 668265263u;
  h = (h ^ (h >> 13u)) * 1274126177u;
  h = h ^ (h >> 16u);
  return f32(h & 0xffffu) / 65536.0;
}

fn vnoise(p: vec2<f32>) -> f32 {
  let i = vec2<i32>(floor(p));
  var f = fract(p);
  f = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash2(i), hash2(i + vec2<i32>(1, 0)), f.x),
             mix(hash2(i + vec2<i32>(0, 1)), hash2(i + vec2<i32>(1, 1)), f.x), f.y);
}

fn fbm(p0: vec2<f32>, oct: i32) -> f32 {
  var p = p0;
  var s = 0.0;
  var a = 0.5;
  for (var i = 0; i < oct; i++) {
    s += a * vnoise(p);
    p = p * 2.03 + vec2<f32>(17.1, 9.7);
    a *= 0.5;
  }
  return s / (1.0 - 2.0 * a);   // suma de amplitudes
}

// ruido de gradiente entrelazado (para rotar las muestras por píxel); cambia en
// cada fotograma para que el TAA lo promedie
fn ign(p: vec2<f32>) -> f32 {
  let q = p + vec2<f32>(5.588238, 5.588238) * (u.taa.w % 64.0);
  return fract(52.9829189 * fract(dot(q, vec2<f32>(0.06711056, 0.00583715))));
}

// función de fase de Henyey-Greenstein
fn hg(mu: f32, g: f32) -> f32 {
  let g2 = g * g;
  return (1.0 - g2) / (4.0 * PI * pow(1.0 + g2 - 2.0 * g * mu, 1.5));
}

// dirección del rayo de cámara que pasa por uv (0..1)
fn view_ray(uv: vec2<f32>) -> vec3<f32> {
  let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
  let w = u.inv_vp * vec4<f32>(ndc, 1.0, 1.0);
  return normalize(w.xyz / w.w - u.cam.xyz);
}

fn linear_depth(d: f32) -> f32 {
  let n = u.near_far.x;
  let f = u.near_far.y;
  return n * f / (f - d * (f - n));
}

// ACES (ajuste de Narkowicz)
fn aces(x: vec3<f32>) -> vec3<f32> {
  return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}

struct Decoded { world: vec3<f32>, uv: vec2<f32>, layer: u32, layer2: u32, normal: u32, ao: f32, n: vec3<f32>, flags: u32 };

fn oct_decode(e: u32) -> vec3<f32> {
  let f = vec2<f32>(f32(e & 0xffu), f32((e >> 8u) & 0xffu)) / 255.0 * 2.0 - 1.0;
  var n = vec3<f32>(f.x, f.y, 1.0 - abs(f.x) - abs(f.y));
  if (n.z < 0.0) {
    let o = n.xy;
    n = vec3<f32>((1.0 - abs(o.y)) * sign(o.x), (1.0 - abs(o.x)) * sign(o.y), n.z);
  }
  return normalize(n);
}

fn decode(v: vec3<u32>) -> Decoded {
  var d: Decoded;
  let x = f32(v.x & 0xffffu) / 16.0 - 2048.0;
  let z = f32(v.x >> 16u) / 16.0 - 2048.0;
  let y = f32(v.y & 0xffffu) / 256.0 - 16.0;
  d.layer = (v.y >> 16u) & 0xffu;
  d.normal = (v.y >> 24u) & 7u;
  d.ao = f32((v.y >> 27u) & 3u);
  let corner = (v.y >> 29u) & 3u;
  let lowered = (v.y >> 31u) & 1u;
  d.layer2 = (v.z >> 16u) & 0xffu;
  var p = vec3<f32>(x, y, z);
  let t = u.cam.w;
  if (lowered == 1u) { p.y -= 0.12; }
  d.flags = corner;
  if (d.normal == 7u) {
    d.n = oct_decode(v.z & 0xffffu);
    d.uv = p.xz;
    if (d.layer >= LEAVES_L0 && d.layer < LEAVES_L0 + 3u) {
      p += vec3<f32>(sin(t * 1.3 + p.x * 0.6 + p.y * 0.4), sin(t * 1.7 + p.z * 0.5) * 0.5, cos(t * 1.1 + p.z * 0.6 + p.y * 0.3)) * 0.04;
    }
  } else if (d.normal == 6u) {
    d.n = vec3<f32>(0.0, 1.0, 0.0);
    d.uv = vec2<f32>(select(0.0, 1.0, corner == 1u || corner == 2u), select(0.0, 1.0, corner < 2u));
    if (corner >= 2u) {
      let gust = 0.6 + 0.4 * sin(t * 0.7 + p.x * 0.05);
      p.x += sin(t * 1.9 + p.z * 0.7 + p.x * 0.3) * 0.09 * gust;
      p.z += cos(t * 1.4 + p.x * 0.6) * 0.06 * gust;
    }
  } else {
    d.n = normal_of(d.normal);
    if (d.normal < 2u) { d.uv = vec2<f32>(p.z, -p.y); }
    else if (d.normal < 4u) { d.uv = vec2<f32>(p.x, p.z); }
    else { d.uv = vec2<f32>(p.x, -p.y); }
    // hojas: se mecen un poco (función solo de la posición: sin grietas)
    if (d.layer >= LEAVES_L0 && d.layer < LEAVES_L0 + 3u) {
      p += vec3<f32>(sin(t * 1.3 + p.x * 0.6 + p.y * 0.4), sin(t * 1.7 + p.z * 0.5) * 0.5, cos(t * 1.1 + p.z * 0.6 + p.y * 0.3)) * 0.025;
    }
  }
  d.world = p;
  return d;
}
