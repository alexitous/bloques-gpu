// Posproceso:
//   fs_vol     (media resolución) haces de luz en el aire + oclusión ambiental en pantalla
//   fs_bright  brillo + rayos hacia el sol -> bloom (fs_down / fs_up)
//   fs_final   compone todo, exposición, ACES y gradación -> imagen LDR
//   fs_taa     antialiasing temporal: mezcla con el fotograma anterior reproyectado
//   fs_present escala a la pantalla, enfoque, viñeta y grano

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var tex_a: texture_2d<f32>;
@group(0) @binding(2) var tex_b: texture_2d<f32>;
@group(0) @binding(3) var lin_samp: sampler;
@group(0) @binding(4) var tex_c: texture_2d<f32>;
@group(0) @binding(5) var shadow_tex: texture_depth_2d_array;
@group(0) @binding(6) var shadow_samp: sampler_comparison;

struct FsIn { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };

@vertex fn vs_full(@builtin(vertex_index) i: u32) -> FsIn {
  let xy = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
  var o: FsIn;
  o.pos = vec4<f32>(xy, 0.0, 1.0);
  o.uv = vec2<f32>(xy.x * 0.5 + 0.5, 0.5 - xy.y * 0.5);
  return o;
}

fn rd(t: texture_2d<f32>, uv: vec2<f32>) -> vec3<f32> {
  return textureSampleLevel(t, lin_samp, uv, 0.0).rgb / u.params.z;
}

fn wr(c: vec3<f32>) -> vec4<f32> { return vec4<f32>(max(c, vec3<f32>(0.0)) * u.params.z, 1.0); }

// distancia a la cámara guardada en el alfa de la imagen HDR de la escena
fn dist_of(t: texture_2d<f32>, uv: vec2<f32>) -> f32 {
  let px = vec2<i32>(clamp(uv, vec2<f32>(0.0), vec2<f32>(0.9999)) * u.screen.xy);
  let a = textureLoad(t, px, 0).a;
  if (u.params.z < 1.0) { return a * a * 2000.0 + select(0.0, 60000.0, a >= 0.999); }
  return a;
}

fn sun_vis_at(p: vec3<f32>) -> f32 {
  let s1 = u.sun_vp1 * vec4<f32>(p, 1.0);
  let uv1 = vec2<f32>(s1.x * 0.5 + 0.5, 0.5 - s1.y * 0.5);
  if (any(uv1 <= vec2<f32>(0.0)) || any(uv1 >= vec2<f32>(1.0)) || s1.z >= 1.0) { return 1.0; }
  return textureSampleCompareLevel(shadow_tex, shadow_samp, uv1, 1, s1.z);
}

// ---------------------------------------------------------------- haces de luz + AO
@fragment fn fs_vol(v: FsIn) -> @location(0) vec4<f32> {
  let dist = dist_of(tex_a, v.uv);
  let ray = view_ray(v.uv);
  let high = u.amb_down.w > 0.5;
  let noise = ign(v.pos.xy);
  var ins = vec3<f32>(0.0);
  if (u.params.x < 0.5) {
    // niebla iluminada por el sol, con las sombras del mapa de sombras
    let n = select(10, 18, high);
    let maxd = min(dist, 150.0);
    let dt = maxd / f32(n);
    var acc = 0.0;
    for (var i = 0; i < n; i++) {
      let t = (f32(i) + noise) * dt;
      let p = u.cam.xyz + ray * t;
      let dens = 0.0013 * exp(-max(p.y - u.amb_up.w, 0.0) / 22.0);
      acc += sun_vis_at(p) * dens * dt;
    }
    let mu = dot(ray, u.sun.xyz);
    ins = u.sun_col.rgb * acc * (hg(mu, 0.6) * 0.7 + hg(mu, 0.0) * 0.3) * 1.6;
  }
  // oclusión ambiental en pantalla (a partir de las distancias)
  var ao = 1.0;
  if (dist < 60.0) {
    let p = u.cam.xyz + ray * dist;
    let px = u.screen.zw * 2.0;
    let pr = u.cam.xyz + view_ray(v.uv + vec2<f32>(px.x, 0.0)) * dist_of(tex_a, v.uv + vec2<f32>(px.x, 0.0));
    let pd = u.cam.xyz + view_ray(v.uv + vec2<f32>(0.0, px.y)) * dist_of(tex_a, v.uv + vec2<f32>(0.0, px.y));
    var nrm = normalize(cross(pr - p, pd - p));
    if (dot(nrm, -ray) < 0.0) { nrm = -nrm; }
    let R = 0.6;
    let ruv = R / (2.0 * 0.7265 * dist);
    let rot = noise * 6.2831;
    var occ = 0.0;
    let ns = select(6, 10, high);
    for (var k = 0; k < ns; k++) {
      let a = rot + f32(k) * 2.39996;
      let r = sqrt((f32(k) + 0.5) / f32(ns)) * ruv;
      let off = vec2<f32>(cos(a) * r * u.screen.y * u.screen.z, sin(a) * r);
      let suv = v.uv + off;
      let q = u.cam.xyz + view_ray(suv) * dist_of(tex_a, suv);
      let dv = q - p;
      let l = length(dv);
      occ += max(dot(nrm, dv / max(l, 1e-3)) - 0.15, 0.0) * (1.0 - smoothstep(R, R * 2.5, l));
    }
    ao = clamp(1.0 - occ / f32(ns) * 1.8, 0.0, 1.0);
    ao = mix(ao, 1.0, smoothstep(40.0, 60.0, dist));
  }
  return vec4<f32>(ins * u.params.z, ao);
}

// ---------------------------------------------------------------- bloom
@fragment fn fs_bright(v: FsIn) -> @location(0) vec4<f32> {
  let c = rd(tex_a, v.uv);
  let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
  var o = c * smoothstep(2.0, 6.0, l) * 0.5;
  let vis = u.extra.x;
  if (vis > 0.0) {
    let s = u.near_far.zw;
    let n = select(16, 28, u.amb_down.w > 0.5);
    let off = ign(v.pos.xy);
    var acc = 0.0;
    for (var i = 0; i < n; i++) {
      let k = (f32(i) + off) / f32(n);
      let p = mix(v.uv, s, k * 0.95);
      if (all(p > vec2<f32>(0.0)) && all(p < vec2<f32>(1.0))) {
        if (dist_of(tex_a, p) > 50000.0) { acc += 1.0 - k * 0.5; }
      }
    }
    let dist = length((v.uv - s) * vec2<f32>(u.screen.x * u.screen.w, 1.0));
    o += u.sun_col.rgb * (acc / f32(n)) * exp(-dist * 2.2) * vis * 0.03;
  }
  return wr(o);
}

@fragment fn fs_down(v: FsIn) -> @location(0) vec4<f32> {
  let ts = 1.0 / vec2<f32>(textureDimensions(tex_a));
  var c = rd(tex_a, v.uv) * 4.0;
  c += rd(tex_a, v.uv + vec2<f32>(-ts.x, -ts.y));
  c += rd(tex_a, v.uv + vec2<f32>(ts.x, -ts.y));
  c += rd(tex_a, v.uv + vec2<f32>(-ts.x, ts.y));
  c += rd(tex_a, v.uv + vec2<f32>(ts.x, ts.y));
  return wr(c / 8.0);
}

@fragment fn fs_up(v: FsIn) -> @location(0) vec4<f32> {
  let ts = 1.0 / vec2<f32>(textureDimensions(tex_a));
  var c = rd(tex_a, v.uv + vec2<f32>(-ts.x * 2.0, 0.0));
  c += rd(tex_a, v.uv + vec2<f32>(ts.x * 2.0, 0.0));
  c += rd(tex_a, v.uv + vec2<f32>(0.0, -ts.y * 2.0));
  c += rd(tex_a, v.uv + vec2<f32>(0.0, ts.y * 2.0));
  c += rd(tex_a, v.uv + vec2<f32>(-ts.x, -ts.y)) * 2.0;
  c += rd(tex_a, v.uv + vec2<f32>(ts.x, -ts.y)) * 2.0;
  c += rd(tex_a, v.uv + vec2<f32>(-ts.x, ts.y)) * 2.0;
  c += rd(tex_a, v.uv + vec2<f32>(ts.x, ts.y)) * 2.0;
  return wr(c / 12.0);
}

// ---------------------------------------------------------------- composición y tonemapping
// tex_a = escena HDR, tex_b = bloom, tex_c = haces de luz + AO
fn graded(uv: vec2<f32>) -> vec3<f32> {
  let vol = textureSampleLevel(tex_c, lin_samp, uv, 0.0);
  let hdr = rd(tex_a, uv) * mix(1.0, vol.a, 0.85) + vol.rgb / u.params.z + rd(tex_b, uv) * 0.07;
  var c = aces(hdr * u.sun_col.w);
  let l = dot(c, vec3<f32>(0.299, 0.587, 0.114));
  c = mix(vec3<f32>(l), c, 1.1);
  c = c * c * (3.0 - 2.0 * c) * 0.2 + c * 0.8;
  return pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));   // salida en espacio de pantalla (gamma)
}

fn luma(c: vec3<f32>) -> f32 { return dot(c, vec3<f32>(0.299, 0.587, 0.114)); }

@fragment fn fs_final(v: FsIn) -> @location(0) vec4<f32> {
  let cM = graded(v.uv);
  if (u.taa.z > 0.5) { return vec4<f32>(cM, 1.0); }
  // sin TAA: FXAA simplificado
  let ts = 1.0 / vec2<f32>(textureDimensions(tex_a));
  let lM = luma(cM);
  let lN = luma(graded(v.uv + vec2<f32>(0.0, -ts.y)));
  let lS = luma(graded(v.uv + vec2<f32>(0.0, ts.y)));
  let lW = luma(graded(v.uv + vec2<f32>(-ts.x, 0.0)));
  let lE = luma(graded(v.uv + vec2<f32>(ts.x, 0.0)));
  let lmin = min(lM, min(min(lN, lS), min(lW, lE)));
  let lmax = max(lM, max(max(lN, lS), max(lW, lE)));
  var c = cM;
  if (lmax - lmin > max(0.04, lmax * 0.12)) {
    var dir = vec2<f32>(-(lN - lS), lW - lE);
    let dmin = 1.0 / (min(abs(dir.x), abs(dir.y)) + 1e-4 + (lN + lS + lW + lE) * 0.03);
    dir = clamp(dir * dmin, vec2<f32>(-3.0), vec2<f32>(3.0)) * ts;
    let a = (graded(v.uv + dir * (-1.0 / 6.0)) + graded(v.uv + dir * (1.0 / 6.0))) * 0.5;
    let b = a * 0.5 + (graded(v.uv + dir * -0.5) + graded(v.uv + dir * 0.5)) * 0.25;
    let lb = luma(b);
    c = select(b, a, lb < lmin || lb > lmax);
  }
  return vec4<f32>(c, 1.0);
}

// ---------------------------------------------------------------- TAA
// tex_a = imagen actual (LDR), tex_b = historial, tex_c = escena HDR (distancias)
fn rgb2ycocg(c: vec3<f32>) -> vec3<f32> {
  return vec3<f32>(0.25 * c.r + 0.5 * c.g + 0.25 * c.b, 0.5 * c.r - 0.5 * c.b, -0.25 * c.r + 0.5 * c.g - 0.25 * c.b);
}
fn ycocg2rgb(c: vec3<f32>) -> vec3<f32> {
  return vec3<f32>(c.x + c.y - c.z, c.x + c.z, c.x - c.y - c.z);
}

@fragment fn fs_taa(v: FsIn) -> @location(0) vec4<f32> {
  let ts = 1.0 / vec2<f32>(textureDimensions(tex_a));
  let cur = textureSampleLevel(tex_a, lin_samp, v.uv, 0.0).rgb;
  if (u.extra.y < 0.5) { return vec4<f32>(cur, 1.0); }
  // vecindario 3x3 para limitar el historial (evita estelas)
  var mn = vec3<f32>(1e9);
  var mx = vec3<f32>(-1e9);
  var m1 = vec3<f32>(0.0);
  var m2 = vec3<f32>(0.0);
  for (var y = -1; y <= 1; y++) {
    for (var x = -1; x <= 1; x++) {
      let s = rgb2ycocg(textureSampleLevel(tex_a, lin_samp, v.uv + vec2<f32>(f32(x), f32(y)) * ts, 0.0).rgb);
      mn = min(mn, s);
      mx = max(mx, s);
      m1 += s;
      m2 += s * s;
    }
  }
  let mean = m1 / 9.0;
  let sd = sqrt(max(m2 / 9.0 - mean * mean, vec3<f32>(0.0)));
  mn = max(mn, mean - sd * 1.25);
  mx = min(mx, mean + sd * 1.25);
  // reproyección: dónde estaba este punto del mundo en el fotograma anterior
  let dist = min(dist_of(tex_c, v.uv), 20000.0);
  let world = u.cam.xyz + view_ray(v.uv) * dist;
  let pc = u.prev_vp * vec4<f32>(world, 1.0);
  let puv = vec2<f32>(pc.x / pc.w * 0.5 + 0.5, 0.5 - pc.y / pc.w * 0.5);
  if (pc.w <= 0.0 || any(puv < vec2<f32>(0.0)) || any(puv > vec2<f32>(1.0))) { return vec4<f32>(cur, 1.0); }
  var hist = rgb2ycocg(textureSampleLevel(tex_b, lin_samp, puv, 0.0).rgb);
  hist = clamp(hist, mn, mx);
  // más peso a lo actual si hay mucho movimiento
  let motion = length((puv - v.uv) * u.screen.xy);
  let k = mix(0.08, 0.3, clamp(motion / 12.0, 0.0, 1.0));
  return vec4<f32>(ycocg2rgb(mix(hist, rgb2ycocg(cur), k)), 1.0);
}

// ---------------------------------------------------------------- a la pantalla
@fragment fn fs_present(v: FsIn) -> @location(0) vec4<f32> {
  let ts = 1.0 / vec2<f32>(textureDimensions(tex_a));
  let c0 = textureSampleLevel(tex_a, lin_samp, v.uv, 0.0).rgb;
  // enfoque suave (compensa el ligero desenfoque del TAA y del escalado)
  let nb = textureSampleLevel(tex_a, lin_samp, v.uv + vec2<f32>(ts.x, 0.0), 0.0).rgb
         + textureSampleLevel(tex_a, lin_samp, v.uv - vec2<f32>(ts.x, 0.0), 0.0).rgb
         + textureSampleLevel(tex_a, lin_samp, v.uv + vec2<f32>(0.0, ts.y), 0.0).rgb
         + textureSampleLevel(tex_a, lin_samp, v.uv - vec2<f32>(0.0, ts.y), 0.0).rgb;
  var c = clamp(c0 + (c0 * 4.0 - nb) * 0.12, vec3<f32>(0.0), vec3<f32>(1.0));
  let q = v.uv - 0.5;
  c *= 1.0 - dot(q, q) * 0.45;
  c += (ign(v.pos.xy) - 0.5) / 200.0;
  if (u.params.y > 0.5) { c = pow(max(c, vec3<f32>(0.0)), vec3<f32>(2.2)); }   // la superficie hace la gamma
  return vec4<f32>(c, 1.0);
}
