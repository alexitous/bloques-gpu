// Mapa de sombras: profundidad vista desde el sol (una cascada por pase).

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var albedo_tex: texture_2d_array<f32>;
@group(0) @binding(2) var samp: sampler;
@group(1) @binding(0) var<uniform> cascade: mat4x4<f32>;

struct ShOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32>, @location(1) @interpolate(flat) layer: u32, @location(2) @interpolate(flat) solid: u32 };

@vertex fn vs_shadow(@location(0) v: vec3<u32>) -> ShOut {
  let d = decode(v);
  var o: ShOut;
  o.pos = cascade * vec4<f32>(d.world, 1.0);
  o.uv = d.uv;
  o.layer = d.layer;
  o.solid = select(0u, 1u, d.flags == 1u && d.normal == 7u);
  return o;
}

@fragment fn fs_shadow(v: ShOut) {
  // hojas y plantas: la luz pasa por los huecos
  let a = textureSampleLevel(albedo_tex, samp, v.uv, v.layer, 0.0).a;
  if (v.solid == 0u && a < 0.5) { discard; }
}
