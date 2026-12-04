// Shaders del motor (WGSL). wgpu los traduce a lo que tenga el navegador:
// WGSL nativo en WebGPU o GLSL ES 3.0 en WebGL2.

struct U {
  view_proj: mat4x4<f32>,
  sun_vp: mat4x4<f32>,
  inv_vp: mat4x4<f32>,
  cam: vec4<f32>,      // xyz ojo, w tiempo
  sun: vec4<f32>,      // xyz dirección hacia el sol, w distancia de la niebla
  aim: vec4<f32>,   // xyz bloque apuntado, w = 1 si hay
  params: vec4<f32>,   // x bajo el agua, y salida ya en sRGB, z tamaño de texel de sombra
};

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var atlas: texture_2d_array<f32>;
@group(0) @binding(2) var samp: sampler;
@group(0) @binding(3) var shadow_map: texture_depth_2d;
@group(0) @binding(4) var shadow_samp: sampler_comparison;

const PI: f32 = 3.14159265;

// ---------------------------------------------------------------- utilidades
fn normal_of(n: u32) -> vec3<f32> {
  switch n {
    case 0u: { return vec3<f32>(1.0, 0.0, 0.0); }
    case 1u: { return vec3<f32>(-1.0, 0.0, 0.0); }
    case 2u: { return vec3<f32>(0.0, 1.0, 0.0); }
    case 3u: { return vec3<f32>(0.0, -1.0, 0.0); }
    case 4u: { return vec3<f32>(0.0, 0.0, 1.0); }
    case 5u: { return vec3<f32>(0.0, 0.0, -1.0); }
    default: { return vec3<f32>(0.0, 1.0, 0.0); }   // plantas
  }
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
  let a = hash2(i);
  let b = hash2(i + vec2<i32>(1, 0));
  let c = hash2(i + vec2<i32>(0, 1));
  let d = hash2(i + vec2<i32>(1, 1));
  return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}

fn to_linear(c: vec3<f32>) -> vec3<f32> { return pow(c, vec3<f32>(2.2)); }

// salida: si la superficie no es sRGB, se aplica la gamma aquí
fn out_color(c: vec3<f32>, a: f32) -> vec4<f32> {
  var col = c / (1.0 + c * 0.15);          // tono suave para que el sol no queme
  if (u.params.y < 0.5) { col = pow(max(col, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2)); }
  return vec4<f32>(col, a);
}

// ---------------------------------------------------------------- cielo
fn sky_base(d: vec3<f32>) -> vec3<f32> {
  let k = sqrt(clamp(d.y, 0.0, 1.0));
  let horizon = to_linear(vec3<f32>(0.74, 0.85, 0.97));
  let zenith = to_linear(vec3<f32>(0.25, 0.48, 0.86));
  var c = mix(horizon, zenith, k);
  if (d.y < 0.0) { c = mix(horizon, to_linear(vec3<f32>(0.55, 0.68, 0.82)), clamp(-d.y * 3.0, 0.0, 1.0)); }
  // halo del sol
  let s = max(dot(d, u.sun.xyz), 0.0);
  c += to_linear(vec3<f32>(1.0, 0.85, 0.6)) * (pow(s, 12.0) * 0.25 + pow(s, 200.0) * 0.8);
  return c;
}

fn sky_color(d: vec3<f32>, with_sun: bool) -> vec3<f32> {
  var c = sky_base(d);
  let s = dot(d, u.sun.xyz);
  if (with_sun && s > 0.9986) { c = vec3<f32>(6.0, 5.6, 4.6); }
  // nubes cúbicas en un plano a y = 110
  if (d.y > 0.01) {
    let t = (110.0 - u.cam.y) / d.y;
    let p = u.cam.xz + d.xz * t + vec2<f32>(u.cam.w * 2.0, 0.0);
    let n = vnoise(floor(p / 12.0) / 3.2);
    let fade = clamp(1.6 - t / 500.0, 0.0, 1.0);
    if (n > 0.6) {
      let lit = 0.9 + 0.1 * s;
      c = mix(c, vec3<f32>(1.0, 1.0, 1.0) * lit, 0.85 * fade);
    }
  }
  return c;
}

fn fog_color(d: vec3<f32>) -> vec3<f32> { return sky_base(d); }

// ---------------------------------------------------------------- vértices
struct VOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) world: vec3<f32>,
  @location(1) uv: vec2<f32>,
  @location(2) ao: f32,
  @location(3) @interpolate(flat) layer: u32,
  @location(4) @interpolate(flat) normal: u32,
  @location(5) shadow_pos: vec3<f32>,
};

struct Decoded { world: vec3<f32>, uv: vec2<f32>, layer: u32, normal: u32, ao: f32 };

fn decode(v: vec2<u32>) -> Decoded {
  var d: Decoded;
  let x = f32(i32(v.x & 0xfffu) - 2048);
  let z = f32(i32((v.x >> 12u) & 0xfffu) - 2048);
  let y = f32((v.x >> 24u) & 0x7fu);
  d.layer = v.y & 0xffu;
  d.normal = (v.y >> 8u) & 7u;
  d.ao = f32((v.y >> 11u) & 3u);
  let corner = (v.y >> 13u) & 3u;
  let lowered = (v.y >> 15u) & 1u;
  var p = vec3<f32>(x, y, z);
  if (lowered == 1u) {
    p.y -= 0.125 + 0.04 * sin(u.cam.w * 1.3 + p.x * 0.7 + p.z * 0.5);   // agua: algo más baja y ondulante
  }
  if (d.normal == 6u) {
    // plantas: uv por esquina y balanceo con el viento en la parte de arriba
    d.uv = vec2<f32>(select(0.0, 1.0, corner == 1u || corner == 2u), select(0.0, 1.0, corner < 2u));
    if (corner >= 2u) {
      p.x += sin(u.cam.w * 1.7 + p.z * 0.7 + p.x * 0.3) * 0.07;
      p.z += cos(u.cam.w * 1.3 + p.x * 0.6) * 0.05;
    }
  } else if (d.normal < 2u) {
    d.uv = vec2<f32>(p.z, -p.y);
  } else if (d.normal < 4u) {
    d.uv = vec2<f32>(p.x, p.z);
  } else {
    d.uv = vec2<f32>(p.x, -p.y);
  }
  d.world = p;
  return d;
}

fn shadow_coords(world: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
  let s = u.sun_vp * vec4<f32>(world + n * 0.05, 1.0);
  return vec3<f32>(s.x * 0.5 + 0.5, 0.5 - s.y * 0.5, s.z);
}

@vertex fn vs_terrain(@location(0) v: vec2<u32>) -> VOut {
  let d = decode(v);
  var o: VOut;
  o.pos = u.view_proj * vec4<f32>(d.world, 1.0);
  o.world = d.world;
  o.uv = d.uv;
  o.ao = d.ao;
  o.layer = d.layer;
  o.normal = d.normal;
  o.shadow_pos = shadow_coords(d.world, normal_of(d.normal));
  return o;
}

// ---------------------------------------------------------------- sombras
fn shadow(sp: vec3<f32>) -> f32 {
  if (sp.x <= 0.0 || sp.x >= 1.0 || sp.y <= 0.0 || sp.y >= 1.0 || sp.z >= 1.0) { return 1.0; }
  let t = u.params.z;
  var s = 0.0;
  for (var i = -1; i <= 1; i++) {
    for (var j = -1; j <= 1; j++) {
      s += textureSampleCompareLevel(shadow_map, shadow_samp, sp.xy + vec2<f32>(f32(i), f32(j)) * t, sp.z);
    }
  }
  return s / 9.0;
}

fn apply_fog(c: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
  let dv = world - u.cam.xyz;
  let dist = length(dv);
  if (u.params.x > 0.5) {
    // bajo el agua: niebla azul densa
    return mix(c * vec3<f32>(0.4, 0.7, 0.9), to_linear(vec3<f32>(0.08, 0.27, 0.45)), clamp(0.2 + dist / 18.0, 0.0, 1.0));
  }
  let f = smoothstep(u.sun.w * 0.5, u.sun.w, dist);
  return mix(c, fog_color(dv / max(dist, 0.001)), f);
}

// luz de un punto con normal n, oclusión ao (0..3) y sombra
fn lighting(n: vec3<f32>, ao: f32, sh: f32, plant: bool) -> vec3<f32> {
  var ndl = max(dot(n, u.sun.xyz), 0.0);
  if (plant) { ndl = 0.65; }
  let a = ao / 3.0;
  let occl = 0.38 + 0.62 * a * a;
  // luz ambiente: cielo desde arriba, rebote cálido del suelo desde abajo
  let sky = mix(to_linear(vec3<f32>(0.66, 0.6, 0.5)), to_linear(vec3<f32>(0.7, 0.78, 0.94)), 0.5 + 0.5 * n.y) * 0.8;
  let sun = vec3<f32>(1.25, 1.12, 0.95);
  return sky * occl + sun * ndl * sh * (0.6 + 0.4 * occl);
}

@fragment fn fs_terrain(v: VOut) -> @location(0) vec4<f32> {
  let tex = textureSample(atlas, samp, v.uv, v.layer);
  if (tex.a < 0.5) { discard; }
  let n = normal_of(v.normal);
  let sh = shadow(v.shadow_pos);
  var c = tex.rgb * lighting(n, v.ao, sh, v.normal == 6u);
  // contorno del bloque apuntado
  if (u.aim.w > 0.5) {
    let rel = v.world - u.aim.xyz;
    if (all(rel > vec3<f32>(-0.001)) && all(rel < vec3<f32>(1.001))) {
      let e = min(min(rel, 1.0 - rel), vec3<f32>(1.0));
      // distancia al borde de la cara, ignorando el eje de la normal
      var m = 1.0;
      if (abs(n.x) < 0.5) { m = min(m, e.x); }
      if (abs(n.y) < 0.5) { m = min(m, e.y); }
      if (abs(n.z) < 0.5) { m = min(m, e.z); }
      if (m < 0.03) { c *= 0.15; }
    }
  }
  return out_color(apply_fog(c, v.world), 1.0);
}

// ---------------------------------------------------------------- agua
@fragment fn fs_water(v: VOut) -> @location(0) vec4<f32> {
  let p = v.world;
  let t = u.cam.w;
  var n = normal_of(v.normal);
  if (v.normal == 2u) {
    let dx = 0.05 * cos(p.x * 1.9 + t * 1.6) + 0.035 * cos(p.z * 2.7 + p.x + t * 2.1) + 0.02 * cos(p.x * 6.1 - p.z * 4.3 + t * 3.1);
    let dz = 0.05 * cos(p.z * 2.2 - t * 1.3) + 0.035 * cos(p.x * 3.1 + p.z - t * 1.7) + 0.02 * cos(p.z * 5.7 + p.x * 3.9 - t * 2.7);
    n = normalize(vec3<f32>(-dx, 1.0, -dz));
  }
  let view = normalize(p - u.cam.xyz);
  var nn = n;
  if (dot(view, nn) > 0.0) { nn = -nn; }      // visto desde abajo
  var r = reflect(view, nn);
  r.y = abs(r.y);
  let cosv = max(dot(-view, nn), 0.0);
  let fres = 0.02 + 0.98 * pow(1.0 - cosv, 5.0);
  let sh = shadow(v.shadow_pos);
  let deep = to_linear(vec3<f32>(0.06, 0.24, 0.38));
  let body = deep * (0.45 + 0.55 * sh) * (0.7 + 0.3 * max(dot(n, u.sun.xyz), 0.0));
  let refl = sky_color(r, false);
  var c = mix(body, refl, fres);
  // destellos del sol
  c += vec3<f32>(5.0, 4.6, 3.8) * pow(max(dot(r, u.sun.xyz), 0.0), 350.0) * sh;
  let a = mix(0.62, 0.97, fres);
  return out_color(apply_fog(c, p), a);
}

// ---------------------------------------------------------------- cielo (triángulo a pantalla completa)
struct SkyOut { @builtin(position) pos: vec4<f32>, @location(0) ndc: vec2<f32> };

@vertex fn vs_sky(@builtin(vertex_index) i: u32) -> SkyOut {
  let xy = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
  var o: SkyOut;
  o.pos = vec4<f32>(xy, 1.0, 1.0);
  o.ndc = xy;
  return o;
}

@fragment fn fs_sky(v: SkyOut) -> @location(0) vec4<f32> {
  let w = u.inv_vp * vec4<f32>(v.ndc, 1.0, 1.0);
  let d = normalize(w.xyz / w.w - u.cam.xyz);
  if (u.params.x > 0.5) { return out_color(to_linear(vec3<f32>(0.08, 0.27, 0.45)), 1.0); }
  return out_color(sky_color(d, true), 1.0);
}

// ---------------------------------------------------------------- mapa de sombras
struct ShOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32>, @location(1) @interpolate(flat) layer: u32 };

@vertex fn vs_shadow(@location(0) v: vec2<u32>) -> ShOut {
  let d = decode(v);
  var o: ShOut;
  o.pos = u.sun_vp * vec4<f32>(d.world, 1.0);
  o.uv = d.uv;
  o.layer = d.layer;
  return o;
}

@fragment fn fs_shadow(v: ShOut) {
  // hojas y plantas: la luz pasa por los huecos
  if (textureSampleLevel(atlas, samp, v.uv, v.layer, 0.0).a < 0.5) { discard; }
}
