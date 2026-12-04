// Escena: cielo, terreno (PBR con normal maps, sombras en cascada, niebla
// atmosférica) y superficies transparentes (agua y cristal con refracción y
// reflejos en pantalla).

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var albedo_tex: texture_2d_array<f32>;
@group(0) @binding(2) var normal_tex: texture_2d_array<f32>;
@group(0) @binding(3) var samp: sampler;
@group(0) @binding(4) var shadow_tex: texture_depth_2d_array;
@group(0) @binding(5) var shadow_samp: sampler_comparison;
@group(0) @binding(6) var sky_tex: texture_2d<f32>;
@group(0) @binding(7) var lin_samp: sampler;

// solo en el pase de transparentes: copia de la escena (rgb = color, a = distancia a la cámara)
@group(1) @binding(0) var scene_tex: texture_2d<f32>;

// ---------------------------------------------------------------- cielo
fn sky_lut(d: vec3<f32>) -> vec3<f32> {
  let az = atan2(d.z, d.x);
  let e = asin(clamp(d.y, -1.0, 1.0));
  let k = sign(e) * sqrt(abs(e) / (PI * 0.5));
  let uv = vec2<f32>(az / (2.0 * PI) + 0.5, k * 0.5 + 0.5);
  return textureSampleLevel(sky_tex, lin_samp, uv, 0.0).rgb;
}

// nubes: capa a 900 m con fbm, iluminadas mirando hacia el sol
fn clouds(d: vec3<f32>) -> vec4<f32> {
  if (d.y < 0.015) { return vec4<f32>(0.0); }
  let t = (900.0 - u.cam.y) / d.y;
  let p = (u.cam.xz + d.xz * t) * 0.0009 + vec2<f32>(u.cam.w * 0.004, u.cam.w * 0.0015);
  let oct = select(4, 6, u.amb_down.w > 0.5);
  let n = fbm(p, oct);
  let cov = smoothstep(0.48, 0.78, n);
  if (cov <= 0.0) { return vec4<f32>(0.0); }
  let n2 = fbm(p + u.sun.xz * 0.06, 4);
  let shade = exp(-max(n2 - 0.45, 0.0) * 6.0);
  let silver = pow(max(dot(d, u.sun.xyz), 0.0), 8.0) * 0.6;
  let col = u.sun_col.rgb * (0.05 + 0.1 * shade + silver * 0.15) + u.amb_up.rgb * (0.9 + 0.3 * shade);
  let fade = exp(-t * 0.00008);
  return vec4<f32>(col, cov * fade * 0.95);
}

// ---- nubes volumétricas: capa entre 700 y 1500 m, se avanza por el rayo
// acumulando densidad; la luz se calcula mirando hacia el sol (ley de Beer)
const CLOUD_LO: f32 = 700.0;
const CLOUD_HI: f32 = 1500.0;

fn cloud_cov(q: vec2<f32>, oct: i32) -> f32 {
  return fbm(q, oct);
}

fn cloud_density(p: vec3<f32>, oct: i32) -> f32 {
  let h = (p.y - CLOUD_LO) / (CLOUD_HI - CLOUD_LO);
  if (h <= 0.0 || h >= 1.0) { return 0.0; }
  let q = p.xz * 0.00042 + vec2<f32>(u.cam.w * 0.0035, u.cam.w * 0.0012);
  let base = cloud_cov(q, oct);
  let shape = smoothstep(0.0, 0.12, h) * smoothstep(1.0, 0.35, h);
  var d = (base - 0.5) * 3.2 - (1.0 - shape) * 0.9;
  if (d <= 0.0) { return 0.0; }
  d -= vnoise(p.xz * 0.006 + vec2<f32>(p.y * 0.01, u.cam.w * 0.02)) * 0.25 * (1.0 - h * 0.5);
  return clamp(d, 0.0, 1.0);
}

fn clouds_vol(d: vec3<f32>, dither: f32) -> vec4<f32> {
  if (d.y < 0.01) { return vec4<f32>(0.0, 0.0, 0.0, 1.0); }
  let ro = u.cam.xyz;
  let t0 = (CLOUD_LO - ro.y) / d.y;
  let t1 = (CLOUD_HI - ro.y) / d.y;
  if (t0 > 30000.0) { return vec4<f32>(0.0, 0.0, 0.0, 1.0); }
  let high = u.amb_down.w > 0.5;
  let n = select(10, 18, high);
  let dt = (t1 - t0) / f32(n);
  let mu = dot(d, u.sun.xyz);
  let phase = mix(hg(mu, 0.65), hg(mu, -0.15), 0.35) * 4.0 * PI;
  var T = 1.0;
  var L = vec3<f32>(0.0);
  var t = t0 + dt * dither;
  for (var i = 0; i < n; i++) {
    let p = ro + d * t;
    let den = cloud_density(p, select(4, 5, high));
    if (den > 0.002) {
      var ld = 0.0;
      for (var j = 1; j <= 3; j++) { ld += cloud_density(p + u.sun.xyz * (90.0 * f32(j)), 3); }
      let beer = exp(-ld * 90.0 * 0.03);
      let powder = 1.0 - exp(-den * 4.0);
      let hgt = (p.y - CLOUD_LO) / (CLOUD_HI - CLOUD_LO);
      let lum = u.sun_col.rgb * beer * phase * powder * 0.2 + u.amb_up.rgb * (0.55 + 0.6 * hgt);
      let dT = exp(-den * 0.03 * dt);
      L += T * (1.0 - dT) * lum;
      T *= dT;
      if (T < 0.03) { break; }
    }
    t += dt;
  }
  // las nubes lejanas se funden con la atmósfera
  let fade = exp(-t0 * 0.000045);
  return vec4<f32>(L * fade, mix(1.0, T, fade));
}

// sombra de las nubes sobre el suelo (cobertura 2D proyectada hacia el sol)
fn cloud_shadow(world: vec3<f32>) -> f32 {
  let p = world + u.sun.xyz * ((CLOUD_LO + 250.0 - world.y) / max(u.sun.y, 0.1));
  let q = p.xz * 0.00042 + vec2<f32>(u.cam.w * 0.0035, u.cam.w * 0.0012);
  let c = smoothstep(0.5, 0.7, cloud_cov(q, 3));
  return 1.0 - c * 0.75;
}

fn sky_full(d: vec3<f32>, sun_disk: bool) -> vec3<f32> {
  var c = sky_lut(d);
  let mu = dot(d, u.sun.xyz);
  if (sun_disk) {
    c += u.sun_col.rgb * 45.0 * smoothstep(0.99982, 0.99992, mu);
  }
  let cl = clouds(d);
  return mix(c, cl.rgb, cl.a);
}

// el alfa guarda la distancia a la cámara (para agua, reflejos y rayos de sol);
// en el modo sin float se codifica en 0..1
fn enc_dist(d: f32) -> f32 {
  if (u.params.z < 1.0) { return sqrt(clamp(d / 2000.0, 0.0, 1.0)); }
  return min(d, 60000.0);
}
fn dec_dist(a: f32) -> f32 {
  if (u.params.z < 1.0) { return a * a * 2000.0 + select(0.0, 60000.0, a >= 0.999); }
  return a;
}
fn hdr_out(c: vec3<f32>, dist: f32) -> vec4<f32> { return vec4<f32>(max(c, vec3<f32>(0.0)) * u.params.z, enc_dist(dist)); }

// ---------------------------------------------------------------- sombras (2 cascadas, PCF rotado)
const POISSON = array<vec2<f32>, 8>(
  vec2<f32>(-0.613, 0.617), vec2<f32>(0.170, -0.040), vec2<f32>(-0.299, -0.792), vec2<f32>(0.645, 0.493),
  vec2<f32>(-0.651, -0.106), vec2<f32>(0.421, -0.616), vec2<f32>(-0.084, 0.988), vec2<f32>(0.962, -0.101));

fn pcf(uv: vec2<f32>, z: f32, layer: i32, radius: f32, rot: f32) -> f32 {
  let cs = vec2<f32>(cos(rot), sin(rot));
  var pts = POISSON;
  var s = 0.0;
  for (var i = 0; i < 8; i++) {
    let o = pts[i];
    let r = vec2<f32>(o.x * cs.x - o.y * cs.y, o.x * cs.y + o.y * cs.x) * radius * u.params.w;
    s += textureSampleCompareLevel(shadow_tex, shadow_samp, uv + r, layer, z);
  }
  return s / 8.0;
}

fn shadow(world: vec3<f32>, n: vec3<f32>, frag: vec2<f32>) -> f32 {
  let rot = ign(frag) * 6.283;
  let p0 = u.sun_vp0 * vec4<f32>(world + n * 0.03, 1.0);
  let uv0 = vec2<f32>(p0.x * 0.5 + 0.5, 0.5 - p0.y * 0.5);
  if (all(uv0 > vec2<f32>(0.03)) && all(uv0 < vec2<f32>(0.97)) && p0.z < 1.0) {
    return pcf(uv0, p0.z, 0, 1.6, rot);
  }
  let p1 = u.sun_vp1 * vec4<f32>(world + n * 0.12, 1.0);
  let uv1 = vec2<f32>(p1.x * 0.5 + 0.5, 0.5 - p1.y * 0.5);
  if (all(uv1 > vec2<f32>(0.0)) && all(uv1 < vec2<f32>(1.0)) && p1.z < 1.0) {
    return pcf(uv1, p1.z, 1, 1.2, rot);
  }
  return 1.0;
}

// ---------------------------------------------------------------- luz
fn ambient(n: vec3<f32>) -> vec3<f32> {
  if (n.y >= 0.0) { return mix(u.amb_side.rgb, u.amb_up.rgb, n.y); }
  return mix(u.amb_side.rgb, u.amb_down.rgb, -n.y);
}

fn ggx(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, rough: f32) -> f32 {
  let h = normalize(l + v);
  let ndl = max(dot(n, l), 0.0);
  let ndv = max(dot(n, v), 1e-3);
  let ndh = max(dot(n, h), 0.0);
  let vdh = max(dot(v, h), 0.0);
  let a = max(rough * rough, 0.002);
  let a2 = a * a;
  let dd = ndh * ndh * (a2 - 1.0) + 1.0;
  let D = a2 / (PI * dd * dd);
  let k = (rough + 1.0) * (rough + 1.0) / 8.0;
  let G = ndv / (ndv * (1.0 - k) + k) * ndl / (ndl * (1.0 - k) + k);
  let F = 0.04 + 0.96 * pow(1.0 - vdh, 5.0);
  return D * G * F / (4.0 * ndv * max(ndl, 1e-3));
}

fn fog(c: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
  let dv = world - u.cam.xyz;
  let dist = length(dv);
  let dir = dv / max(dist, 1e-3);
  if (u.params.x > 0.5) {
    let wc = vec3<f32>(0.01, 0.05, 0.065) * (u.amb_up.rgb + u.sun_col.rgb * 0.05);
    return mix(c * exp(-dist * vec3<f32>(0.28, 0.07, 0.05)), wc, clamp(1.0 - exp(-dist * 0.09), 0.0, 1.0));
  }
  let hf = exp(-max(world.y - u.amb_up.w, 0.0) / 40.0);
  var f = 1.0 - exp(-dist * 0.0011 * (0.3 + 0.7 * hf));
  // fundido al final de la distancia de visión, solo dentro de la isla (el océano llega al horizonte)
  let inside = world.x > 0.0 && world.z > 0.0 && world.x < 256.0 && world.z < 256.0;
  if (inside) { f = max(f, smoothstep(u.sun.w * 0.75, u.sun.w, dist)); }
  let ins = sky_lut(vec3<f32>(dir.x, max(dir.y, 0.0) * 0.5 + 0.04, dir.z)) * 0.85;
  return mix(c, ins, f);
}

// ---------------------------------------------------------------- terreno
struct VOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) world: vec3<f32>,
  @location(1) uv: vec2<f32>,
  @location(2) ao: f32,
  @location(3) @interpolate(flat) layer: u32,
  @location(4) @interpolate(flat) normal: u32,
  @location(5) n: vec3<f32>,
  @location(6) @interpolate(flat) layer2: u32,
  @location(7) @interpolate(flat) flags: u32,
};

// textura triplanar para el terreno suave (proyección desde los tres ejes)
struct TS { alb: vec3<f32>, pert: vec3<f32>, rough: f32, alpha: f32 };
fn tri(p: vec3<f32>, w: vec3<f32>, layer: u32, gx: vec3<f32>, gy: vec3<f32>) -> TS {
  var o: TS;
  o.alb = vec3<f32>(0.0);
  o.pert = vec3<f32>(0.0);
  o.rough = 0.0;
  o.alpha = 0.0;
  if (w.x > 0.01) {
    let a = textureSampleGrad(albedo_tex, samp, vec2<f32>(p.z, -p.y), layer, vec2<f32>(gx.z, -gx.y), vec2<f32>(gy.z, -gy.y));
    let m = textureSampleGrad(normal_tex, samp, vec2<f32>(p.z, -p.y), layer, vec2<f32>(gx.z, -gx.y), vec2<f32>(gy.z, -gy.y));
    let t = m.xy * 2.0 - 1.0;
    o.alb += a.rgb * w.x;
    o.alpha += a.a * w.x;
    o.pert += vec3<f32>(0.0, -t.y, t.x) * w.x;
    o.rough += m.a * w.x;
  }
  if (w.y > 0.01) {
    let a = textureSampleGrad(albedo_tex, samp, p.xz, layer, gx.xz, gy.xz);
    let m = textureSampleGrad(normal_tex, samp, p.xz, layer, gx.xz, gy.xz);
    let t = m.xy * 2.0 - 1.0;
    o.alb += a.rgb * w.y;
    o.alpha += a.a * w.y;
    o.pert += vec3<f32>(t.x, 0.0, t.y) * w.y;
    o.rough += m.a * w.y;
  }
  if (w.z > 0.01) {
    let a = textureSampleGrad(albedo_tex, samp, vec2<f32>(p.x, -p.y), layer, vec2<f32>(gx.x, -gx.y), vec2<f32>(gy.x, -gy.y));
    let m = textureSampleGrad(normal_tex, samp, vec2<f32>(p.x, -p.y), layer, vec2<f32>(gx.x, -gx.y), vec2<f32>(gy.x, -gy.y));
    let t = m.xy * 2.0 - 1.0;
    o.alb += a.rgb * w.z;
    o.alpha += a.a * w.z;
    o.pert += vec3<f32>(t.x, -t.y, 0.0) * w.z;
    o.rough += m.a * w.z;
  }
  return o;
}

@vertex fn vs_terrain(@location(0) v: vec3<u32>) -> VOut {
  let d = decode(v);
  var o: VOut;
  o.pos = u.view_proj * vec4<f32>(d.world, 1.0);
  o.world = d.world;
  o.uv = d.uv;
  o.ao = d.ao;
  o.layer = d.layer;
  o.normal = d.normal;
  o.n = d.n;
  o.layer2 = d.layer2;
  o.flags = d.flags;
  return o;
}

@fragment fn fs_terrain(v: VOut) -> @location(0) vec4<f32> {
  let dx = dpdx(v.uv);
  let dy = dpdy(v.uv);
  let gx = dpdx(v.world);
  let gy = dpdy(v.world);
  let plant = v.normal == 6u;
  let is_smooth = v.normal == 7u;
  let leaves = v.layer >= LEAVES_L0 && v.layer < LEAVES_L0 + 3u;
  var face_n = normal_of(v.normal);
  if (is_smooth) { face_n = normalize(v.n); }
  let tng = tangent_of(v.normal);
  let btg = bitangent_of(v.normal);
  let to_cam = u.cam.xyz - v.world;
  let cam_dist = length(to_cam);
  // relieve parallax (POM): se busca dónde corta la vista al mapa de alturas
  var uv = v.uv;
  if (!plant && !leaves && !is_smooth && cam_dist < 14.0 && u.amb_down.w > 0.5) {
    let vt = vec3<f32>(dot(to_cam, tng), dot(to_cam, btg), dot(to_cam, face_n)) / cam_dist;
    let fade = 1.0 - smoothstep(9.0, 14.0, cam_dist);
    let scale = 0.045 * fade;
    let steps = 12.0;
    let delta = -vt.xy / max(vt.z, 0.15) * scale / steps;
    var cur = uv;
    var layer_d = 0.0;
    var hgt = 1.0 - textureSampleGrad(normal_tex, samp, cur, v.layer, dx, dy).b;
    var prev_h = hgt;
    var prev_d = 0.0;
    for (var i = 0; i < 12; i++) {
      if (layer_d >= hgt) { break; }
      prev_h = hgt;
      prev_d = layer_d;
      cur += delta;
      layer_d += 1.0 / steps;
      hgt = 1.0 - textureSampleGrad(normal_tex, samp, cur, v.layer, dx, dy).b;
    }
    // interpolar entre los dos últimos pasos
    let a = hgt - layer_d;
    let b = prev_h - prev_d;
    let w = a / min(a - b, -1e-4);
    uv = mix(cur, cur - delta, clamp(w, 0.0, 1.0));
  }
  var n = face_n;
  var rough = 1.0;
  var albedo = vec3<f32>(0.0);
  var grassy = v.layer <= 5u;
  if (is_smooth) {
    // terreno suave: lados con la textura de los lados, y la de arriba (hierba)
    // donde la pendiente es suave, con un borde irregular
    // los pesos de la proyección salen de la normal geométrica real (la de
    // iluminación está suavizada y estiraría la textura en las paredes)
    let geo = abs(normalize(cross(gx, gy)));
    var w = pow(geo, vec3<f32>(4.0));
    w /= w.x + w.y + w.z;
    if (leaves) {
      // hojas: una sola proyección (la dominante) para poder recortar por alfa
      let an = geo;
      w = select(select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(0.0, 1.0, 0.0), an.y >= an.z), vec3<f32>(1.0, 0.0, 0.0), an.x >= an.y && an.x >= an.z);
    }
    let side = tri(v.world, w, v.layer2, gx, gy);
    if (leaves && v.flags == 0u && side.alpha < 0.5) { discard; }
    var g = smoothstep(0.5, 0.72, face_n.y + (vnoise(v.world.xz * 0.9) - 0.5) * 0.35);
    var top = side;
    if (leaves) { g = 0.0; }
    if (g > 0.0) { top = tri(v.world, vec3<f32>(0.0, 1.0, 0.0), v.layer, gx, gy); }
    albedo = mix(side.alb, top.alb, g);
    rough = mix(side.rough, top.rough, g);
    n = normalize(face_n + mix(side.pert, top.pert, g));
    grassy = v.layer <= 5u && g > 0.5;
    if (leaves) {
      albedo = side.alb;
      rough = side.rough;
      n = normalize(face_n + side.pert);
      if (v.flags == 1u) { albedo *= 0.45; }   // núcleo de la copa: hojas a la sombra
    }
  } else {
    let alb = textureSampleGrad(albedo_tex, samp, uv, v.layer, dx, dy);
    if (alb.a < 0.5) { discard; }
    let nm = textureSampleGrad(normal_tex, samp, uv, v.layer, dx, dy);
    if (!plant) {
      let xy = nm.xy * 2.0 - 1.0;
      let ts = vec3<f32>(xy, sqrt(max(1.0 - dot(xy, xy), 0.0)));
      n = normalize(tng * ts.x + btg * ts.y + face_n * ts.z);
    }
    rough = nm.a;
    albedo = alb.rgb;
  }
  // variación de color a gran escala para que no se note la repetición
  let macro_v = fbm(v.world.xz * 0.045, 3);
  albedo *= 0.82 + 0.36 * macro_v;
  if (grassy || leaves || plant) {   // hierba, hojas y plantas: algo más amarillas o verdes según la zona
    albedo = mix(albedo, albedo * vec3<f32>(1.1, 1.0, 0.75), smoothstep(0.6, 0.85, fbm(v.world.xz * 0.012 + 3.0, 3)) * 0.35);
  }
  let view = to_cam / cam_dist;
  let L = u.sun.xyz;
  var sh = shadow(v.world, face_n, v.pos.xy) * cloud_shadow(v.world);
  var sun = u.sun_col.rgb;
  // bajo el mar: menos sol y cáusticas
  let sea = u.amb_up.w + 0.88;
  if (v.world.y < sea) {
    let depth = sea - v.world.y;
    sun *= exp(-depth * vec3<f32>(0.35, 0.09, 0.06));
    let cp = v.world.xz * 1.7 + vec2<f32>(u.cam.w * 0.6, u.cam.w * 0.4);
    let c1 = abs(sin(fbm(cp, 2) * 9.0));
    let caus = pow(1.0 - c1, 5.0) * 1.1 * exp(-depth * 0.25);
    sun *= 0.7 + caus;
  }
  let ndl = max(dot(n, L), 0.0) * select(1.0, 0.0, dot(face_n, L) < -0.02 && !plant);
  let a = v.ao / 3.0;
  let ao = 0.3 + 0.7 * a * sqrt(a);
  var c = albedo * ambient(n) * ao;
  if (plant) {
    c += albedo / PI * sun * sh * (0.55 + 0.45 * max(L.y, 0.0));
  } else {
    c += (albedo / PI + ggx(n, view, L, rough) * 0.9) * sun * ndl * sh;
  }
  // hojas y plantas a contraluz
  if (leaves || plant) {
    c += albedo * sun * sh * pow(max(dot(-view, L), 0.0), 3.0) * 0.25;
  }
  // reflejo especular del cielo en superficies lisas
  let F = 0.04 + 0.96 * pow(1.0 - max(dot(n, view), 0.0), 5.0);
  c += sky_lut(reflect(-view, n)) * F * (1.0 - rough) * (1.0 - rough) * ao * 0.6;
  // contorno del bloque apuntado
  if (u.aim.w > 0.5 && is_smooth) {
    let rel = v.world - u.aim.xyz;
    if (all(rel > vec3<f32>(-0.25)) && all(rel < vec3<f32>(1.25))) {
      let e = min(rel, 1.0 - rel);
      let edge = min(min(abs(e.x), abs(e.y)), abs(e.z));
      c = c * 1.3 + vec3<f32>(0.015);
      if (edge < 0.03) { c = c * 0.15 + vec3<f32>(0.02); }
    }
  } else if (u.aim.w > 0.5) {
    let rel = v.world - u.aim.xyz;
    if (all(rel > vec3<f32>(-0.002)) && all(rel < vec3<f32>(1.002))) {
      let e = min(rel, 1.0 - rel);
      var m = 1.0;
      if (abs(face_n.x) < 0.5) { m = min(m, e.x); }
      if (abs(face_n.y) < 0.5) { m = min(m, e.y); }
      if (abs(face_n.z) < 0.5) { m = min(m, e.z); }
      if (m < 0.015) { c = c * 0.1 + vec3<f32>(0.02); }
    }
  }
  return hdr_out(fog(c, v.world), cam_dist);
}

// ---------------------------------------------------------------- cielo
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
  if (u.params.x > 0.5) {
    return hdr_out(vec3<f32>(0.01, 0.05, 0.065) * (u.amb_up.rgb + u.sun_col.rgb * 0.05), 60000.0);
  }
  var c = sky_lut(d);
  c += u.sun_col.rgb * 45.0 * smoothstep(0.99982, 0.99992, dot(d, u.sun.xyz));
  let cl = clouds_vol(d, ign(v.pos.xy));
  c = c * cl.a + cl.rgb;
  return hdr_out(c, 60000.0);
}

// ---------------------------------------------------------------- agua y cristal
fn scene_at(uv: vec2<f32>) -> vec3<f32> {
  return textureSampleLevel(scene_tex, lin_samp, uv, 0.0).rgb / u.params.z;
}

// distancia a la cámara de lo que hay en ese punto de la pantalla (antes del agua)
fn dist_at(uv: vec2<f32>) -> f32 {
  let px = vec2<i32>(clamp(uv, vec2<f32>(0.0), vec2<f32>(0.9999)) * u.screen.xy);
  return dec_dist(textureLoad(scene_tex, px, 0).a);
}

// reflejos en pantalla: se avanza por el rayo reflejado y se compara con el depth buffer
fn ssr(p: vec3<f32>, r: vec3<f32>) -> vec4<f32> {
  let steps = i32(u.amb_side.w);
  var t = 0.0;
  var stp = 0.35;
  for (var i = 0; i < steps; i++) {
    let prev_t = t;
    t += stp;
    stp *= 1.17;
    let c = u.view_proj * vec4<f32>(p + r * t, 1.0);
    if (c.w <= 0.0) { break; }
    let ndc = c.xyz / c.w;
    if (abs(ndc.x) > 1.0 || abs(ndc.y) > 1.0) { break; }
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let q = p + r * t;
    let diff = length(q - u.cam.xyz) - dist_at(uv);
    if (diff > 0.02 && diff < stp * 2.0 + 0.4) {
      // refinar por bisección
      var a = prev_t;
      var b = t;
      var huv = uv;
      for (var j = 0; j < 5; j++) {
        let m = (a + b) * 0.5;
        let cm = u.view_proj * vec4<f32>(p + r * m, 1.0);
        let nm = cm.xyz / cm.w;
        let muv = vec2<f32>(nm.x * 0.5 + 0.5, 0.5 - nm.y * 0.5);
        if (length(p + r * m - u.cam.xyz) > dist_at(muv)) { b = m; huv = muv; } else { a = m; }
      }
      let edge = smoothstep(0.0, 0.12, min(min(huv.x, 1.0 - huv.x), min(huv.y, 1.0 - huv.y)));
      return vec4<f32>(scene_at(huv), edge);
    }
  }
  return vec4<f32>(0.0);
}

fn water_normal(p: vec3<f32>) -> vec3<f32> {
  let t = u.cam.w;
  var dx = 0.0;
  var dz = 0.0;
  // olas largas (suma de senos) + rizos (ruido que se desplaza)
  var dirs = array<vec2<f32>, 4>(vec2<f32>(0.8, 0.6), vec2<f32>(-0.4, 0.9), vec2<f32>(0.95, -0.3), vec2<f32>(-0.7, -0.7));
  var freq = array<f32, 4>(0.55, 0.9, 1.6, 2.7);
  var amp = array<f32, 4>(0.06, 0.04, 0.025, 0.015);
  for (var i = 0; i < 4; i++) {
    let ph = dot(dirs[i], p.xz) * freq[i] + t * (1.2 + f32(i) * 0.35);
    let g = cos(ph) * amp[i] * freq[i];
    dx += dirs[i].x * g;
    dz += dirs[i].y * g;
  }
  let q = p.xz * 2.2 + vec2<f32>(t * 0.35, t * 0.22);
  let e = 0.05;
  let h0 = fbm(q, 3);
  dx += (fbm(q + vec2<f32>(e, 0.0), 3) - h0) / e * 0.05;
  dz += (fbm(q + vec2<f32>(0.0, e), 3) - h0) / e * 0.05;
  return normalize(vec3<f32>(-dx, 1.0, -dz));
}

@fragment fn fs_trans(v: VOut) -> @location(0) vec4<f32> {
  let duv_dx = dpdx(v.uv);
  let duv_dy = dpdy(v.uv);
  // prueba de profundidad a mano contra el terreno ya dibujado
  let suv = v.pos.xy * u.screen.zw;
  let wdist = length(v.world - u.cam.xyz);
  if (wdist > dist_at(suv) + 0.01 + wdist * 0.002) { discard; }
  let view = normalize(u.cam.xyz - v.world);
  let face_n = normal_of(v.normal);
  let below = u.params.x > 0.5;

  if (v.layer >= GLASS_L0 && v.layer < GLASS_L0 + 3u) {
    let alb = textureSampleGrad(albedo_tex, samp, v.uv, v.layer, duv_dx, duv_dy);
    let sh = shadow(v.world, face_n, v.pos.xy);
    if (alb.a > 0.5) {   // marco
      let c = alb.rgb * (ambient(face_n) + u.sun_col.rgb / PI * max(dot(face_n, u.sun.xyz), 0.0) * sh);
      return hdr_out(fog(c, v.world), wdist);
    }
    var n = face_n;
    if (dot(n, view) < 0.0) { n = -n; }
    let refr = scene_at(suv + n.xz * 0.004) * vec3<f32>(0.9, 0.96, 0.95);
    let r = reflect(-view, n);
    var refl = sky_full(r, false);
    let s = ssr(v.world + n * 0.01, r);
    refl = mix(refl, s.rgb, s.a);
    let F = 0.04 + 0.96 * pow(1.0 - max(dot(n, view), 0.0), 5.0);
    var c = mix(refr, refl, F) + u.sun_col.rgb * ggx(n, view, u.sun.xyz, 0.05) * max(dot(n, u.sun.xyz), 0.0) * sh;
    return hdr_out(fog(c, v.world), wdist);
  }

  // ---- agua
  var n = face_n;
  if (v.normal == 2u) { n = water_normal(v.world); }
  if (below) { n = -n; }
  let ndv = max(dot(n, view), 0.0);
  // refracción: desplazar la muestra según la normal (salvo si lo de delante tapa)
  var ruv = suv + n.xz * 0.035 / max(1.0, wdist * 0.1);
  if (dist_at(ruv) < wdist) { ruv = suv; }
  let refr_scene = scene_at(ruv);
  let thick = max(dist_at(ruv) - wdist, 0.0);
  let sh = shadow(v.world, vec3<f32>(0.0, 1.0, 0.0), v.pos.xy) * cloud_shadow(v.world);
  let absorb = exp(-thick * vec3<f32>(0.42, 0.1, 0.07));
  let scatter = vec3<f32>(0.012, 0.05, 0.06) * (u.amb_up.rgb + u.sun_col.rgb * 0.04 * sh);
  var refr = refr_scene * absorb + scatter * (1.0 - absorb);
  if (below) { refr = refr_scene; }
  // reflejo: SSR y, si no hay, cielo
  let r = reflect(-view, n);
  var refl = sky_full(vec3<f32>(r.x, abs(r.y), r.z), false);
  if (!below) {
    let s = ssr(v.world + vec3<f32>(0.0, 0.02, 0.0), r);
    refl = mix(refl, s.rgb, s.a);
  } else {
    refl = vec3<f32>(0.01, 0.04, 0.05);
  }
  let F = 0.02 + 0.98 * pow(1.0 - ndv, 5.0);
  var c = mix(refr, refl, F);
  // destellos del sol
  c += u.sun_col.rgb * ggx(n, view, u.sun.xyz, 0.07) * max(dot(n, u.sun.xyz), 0.0) * sh * 0.8;
  // espuma en la orilla
  if (!below && thick < 0.7) {
    let fp = v.world.xz * 3.0 + vec2<f32>(u.cam.w * 0.3, -u.cam.w * 0.2);
    let foam_n = fbm(fp, 3);
    let edge = 1.0 - thick / 0.7;
    let foam = smoothstep(0.35, 0.65, foam_n * edge * 1.6 + edge * 0.3 * sin(u.cam.w * 1.5 + thick * 12.0));
    c = mix(c, (u.amb_up.rgb + u.sun_col.rgb / PI * sh * u.sun.y) * 0.85, foam * 0.8);
  }
  return hdr_out(fog(c, v.world), wdist);
}
