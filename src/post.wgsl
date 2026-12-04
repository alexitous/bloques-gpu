// Posproceso: rayos de sol + brillo -> bloom (bajar y subir resolución) ->
// tonemapping ACES, FXAA y viñeta.

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var tex_a: texture_2d<f32>;
@group(0) @binding(2) var tex_b: texture_2d<f32>;
@group(0) @binding(3) var lin_samp: sampler;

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

// brillo por encima del umbral + rayos de sol (a media resolución)
@fragment fn fs_bright(v: FsIn) -> @location(0) vec4<f32> {
  let c = rd(tex_a, v.uv);
  let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
  var o = c * smoothstep(2.0, 6.0, l) * 0.5;
  // rayos: muestras hacia el sol; cuentan las que ven cielo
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
        // el alfa de la imagen HDR es la distancia: el cielo está "en el infinito"
        let a = textureLoad(tex_a, vec2<i32>(p * u.screen.xy), 0).a;
        if (a >= select(50000.0, 0.999, u.params.z < 1.0)) { acc += 1.0 - k * 0.5; }
      }
    }
    let dist = length((v.uv - s) * vec2<f32>(u.screen.x * u.screen.w, 1.0));
    let fall = exp(-dist * 2.2);
    o += u.sun_col.rgb * (acc / f32(n)) * fall * vis * 0.035;
  }
  return wr(o);
}

// bajar resolución (filtro doble de Kawase)
@fragment fn fs_down(v: FsIn) -> @location(0) vec4<f32> {
  let ts = 1.0 / vec2<f32>(textureDimensions(tex_a));
  var c = rd(tex_a, v.uv) * 4.0;
  c += rd(tex_a, v.uv + vec2<f32>(-ts.x, -ts.y));
  c += rd(tex_a, v.uv + vec2<f32>(ts.x, -ts.y));
  c += rd(tex_a, v.uv + vec2<f32>(-ts.x, ts.y));
  c += rd(tex_a, v.uv + vec2<f32>(ts.x, ts.y));
  return wr(c / 8.0);
}

// subir resolución y sumar (tienda de 8 muestras)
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

// color final de un punto: HDR + bloom -> exposición -> ACES -> gradación
fn graded(uv: vec2<f32>) -> vec3<f32> {
  let hdr = rd(tex_a, uv) + rd(tex_b, uv) * 0.07;
  var c = aces(hdr * u.sun_col.w);
  let l = dot(c, vec3<f32>(0.299, 0.587, 0.114));
  c = mix(vec3<f32>(l), c, 1.12);                       // algo más de saturación
  c = c * c * (3.0 - 2.0 * c) * 0.25 + c * 0.75;        // curva suave de contraste
  return c;
}

fn luma(c: vec3<f32>) -> f32 { return dot(c, vec3<f32>(0.299, 0.587, 0.114)); }

@fragment fn fs_final(v: FsIn) -> @location(0) vec4<f32> {
  // FXAA simplificado sobre la imagen ya tonemapeada
  let ts = 1.0 / vec2<f32>(textureDimensions(tex_a));
  let cM = graded(v.uv);
  let lM = luma(cM);
  let lN = luma(graded(v.uv + vec2<f32>(0.0, -ts.y)));
  let lS = luma(graded(v.uv + vec2<f32>(0.0, ts.y)));
  let lW = luma(graded(v.uv + vec2<f32>(-ts.x, 0.0)));
  let lE = luma(graded(v.uv + vec2<f32>(ts.x, 0.0)));
  let lmin = min(lM, min(min(lN, lS), min(lW, lE)));
  let lmax = max(lM, max(max(lN, lS), max(lW, lE)));
  var c = cM;
  if (lmax - lmin > max(0.04, lmax * 0.12)) {
    var dir = vec2<f32>(-((lN + lS) - (lW + lE)), (lN + lS) - (lW + lE));
    dir = vec2<f32>(-(lN - lS), lW - lE);
    let dmin = 1.0 / (min(abs(dir.x), abs(dir.y)) + 1e-4 + (lN + lS + lW + lE) * 0.03);
    dir = clamp(dir * dmin, vec2<f32>(-3.0), vec2<f32>(3.0)) * ts;
    let a = (graded(v.uv + dir * (-1.0 / 6.0)) + graded(v.uv + dir * (1.0 / 6.0))) * 0.5;
    let b = a * 0.5 + (graded(v.uv + dir * -0.5) + graded(v.uv + dir * 0.5)) * 0.25;
    let lb = luma(b);
    c = select(b, a, lb < lmin || lb > lmax);
  }
  // viñeta
  let q = v.uv - 0.5;
  c *= 1.0 - dot(q, q) * 0.45;
  // ruido muy leve para evitar bandas
  c += (ign(v.pos.xy) - 0.5) / 255.0;
  if (u.params.y < 0.5) { c = pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2)); }
  return vec4<f32>(c, 1.0);
}
