//! Render con wgpu: WebGPU si el navegador lo tiene, si no WebGL2.
//! Pases por fotograma: mapa de sombras del sol -> cielo -> terreno (opaco y
//! recortado por alfa) -> agua (transparente), todo con MSAA 4x.

use crate::mesh::{self, Vertex, CHUNK};
use crate::world::*;
use glam::camera::rh::{proj::directx, view::look_to_mat4};
use glam::{Mat4, Vec3, Vec4};
use wgpu::util::DeviceExt;

const SAMPLES: u32 = 4;
const SHADOW_SIZE: u32 = 2048;
const SHADOW_R: f32 = 72.0; // medio lado del área con sombras
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
pub const NCX: i32 = SX / CHUNK;
pub const NCZ: i32 = SZ / CHUNK;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],
    sun_vp: [[f32; 4]; 4],
    inv_vp: [[f32; 4]; 4],
    cam: [f32; 4],
    sun: [f32; 4],
    aim: [f32; 4],
    params: [f32; 4],
}

struct ChunkGpu {
    solid: Option<wgpu::Buffer>,
    n_solid: u32,
    water: Option<wgpu::Buffer>,
    n_water: u32,
}

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    view_format: wgpu::TextureFormat,
    pub backend: String,
    msaa: wgpu::TextureView,
    depth: wgpu::TextureView,
    shadow_view: wgpu::TextureView,
    uniforms: wgpu::Buffer,
    bg_main: wgpu::BindGroup,
    bg_shadow: wgpu::BindGroup,
    p_sky: wgpu::RenderPipeline,
    p_terrain: wgpu::RenderPipeline,
    p_water: wgpu::RenderPipeline,
    p_shadow: wgpu::RenderPipeline,
    index: wgpu::Buffer,
    index_quads: u32,
    chunks: Vec<ChunkGpu>,
    ring: ChunkGpu,
    pub atlas_rgba: Vec<Vec<u8>>, // nivel 0 de cada capa, para los iconos
    pub render_dist: f32,
    pub last_draws: u32,
}

/// texturas de todos los bloques con sus mipmaps (promediando en espacio lineal)
fn build_atlas() -> Vec<Vec<Vec<u8>>> {
    // en WebGL2 una textura con capas múltiplo de 6 se toma por cubemap: se añade relleno
    let mut layers = NBLOCKS * 3;
    if layers % 6 == 0 {
        layers += 1;
    }
    let mut out = Vec::with_capacity(layers);
    for l in 0..layers {
        let (b, f) = ((l / 3) as u8, l % 3);
        let b = if (b as usize) < NBLOCKS { b } else { AIR };
        let mut lvl0 = vec![0u8; TEX * TEX * 4];
        if b != AIR {
            for v in 0..TEX {
                for u in 0..TEX {
                    let c = gentex(b, f, u as i32, v as i32);
                    lvl0[(v * TEX + u) * 4..][..4].copy_from_slice(&c);
                }
            }
        }
        let mut mips = vec![lvl0];
        let mut size = TEX;
        while size > 1 {
            let prev = mips.last().unwrap();
            let ns = size / 2;
            let mut next = vec![0u8; ns * ns * 4];
            for y in 0..ns {
                for x in 0..ns {
                    let (mut acc, mut alpha, mut n) = ([0f32; 3], 0f32, 0f32);
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let i = ((y * 2 + dy) * size + x * 2 + dx) * 4;
                        let a = prev[i + 3] as f32 / 255.0;
                        alpha += a;
                        if a > 0.0 {
                            for c in 0..3 {
                                acc[c] += (prev[i + c] as f32 / 255.0).powf(2.2);
                            }
                            n += 1.0;
                        }
                    }
                    let o = (y * ns + x) * 4;
                    for c in 0..3 {
                        next[o + c] = if n > 0.0 { ((acc[c] / n).powf(1.0 / 2.2) * 255.0) as u8 } else { 0 };
                    }
                    // conservar la cobertura de hojas y plantas al alejarse
                    next[o + 3] = ((alpha / 4.0 * 1.35).min(1.0) * 255.0) as u8;
                }
            }
            mips.push(next);
            size = ns;
        }
        out.push(mips);
    }
    out
}

fn quad_indices(quads: u32) -> Vec<u32> {
    (0..quads).flat_map(|q| { let b = q * 4; [b, b + 1, b + 2, b, b + 2, b + 3] }).collect()
}

impl Renderer {
    pub async fn new(canvas: web_sys::HtmlCanvasElement) -> Result<Self, String> {
        let (w, h) = (canvas.width().max(1), canvas.height().max(1));
        // 1) WebGPU
        let mut chosen = None;
        let has_webgpu = web_sys::window()
            .map(|w| js_sys::Reflect::has(&w.navigator(), &"gpu".into()).unwrap_or(false))
            .unwrap_or(false);
        if has_webgpu {
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
            desc.backends = wgpu::Backends::BROWSER_WEBGPU;
            let inst = wgpu::Instance::new(desc);
            if let Ok(adapter) = inst
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface: None,
                    ..Default::default()
                })
                .await
            {
                let surface = inst
                    .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
                    .map_err(|e| e.to_string())?;
                chosen = Some((surface, adapter, "WebGPU"));
            }
        }
        // 2) WebGL2
        let (surface, adapter, backend) = match chosen {
            Some(c) => c,
            None => {
                let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
                desc.backends = wgpu::Backends::GL;
                let inst = wgpu::Instance::new(desc);
                let surface = inst
                    .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
                    .map_err(|e| format!("sin WebGPU ni WebGL2: {e}"))?;
                let adapter = inst
                    .request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference: wgpu::PowerPreference::HighPerformance,
                        compatible_surface: Some(&surface),
                        ..Default::default()
                    })
                    .await
                    .map_err(|e| format!("sin adaptador gráfico: {e}"))?;
                (surface, adapter, "WebGL2")
            }
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("bloques"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
                ..Default::default()
            })
            .await
            .map_err(|e| e.to_string())?;

        let config = surface.get_default_config(&adapter, w, h).ok_or("superficie no compatible")?;
        // se pinta en el formato nativo; si no es sRGB, el shader aplica la gamma
        let view_format = config.format;
        surface.configure(&device, &config);

        // ---------------- texturas
        let atlas_data = build_atlas();
        let mips = atlas_data[0].len() as u32;
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("atlas"),
            size: wgpu::Extent3d { width: TEX as u32, height: TEX as u32, depth_or_array_layers: atlas_data.len() as u32 },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (l, levels) in atlas_data.iter().enumerate() {
            for (m, data) in levels.iter().enumerate() {
                let s = (TEX >> m) as u32;
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &atlas,
                        mip_level: m as u32,
                        origin: wgpu::Origin3d { x: 0, y: 0, z: l as u32 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    data,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * s), rows_per_image: Some(s) },
                    wgpu::Extent3d { width: s, height: s, depth_or_array_layers: 1 },
                );
            }
        }
        let atlas_view = atlas.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let shadow_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sombras"),
            size: wgpu::Extent3d { width: SHADOW_SIZE, height: SHADOW_SIZE, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_view = shadow_tex.create_view(&Default::default());
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });

        // ---------------- uniformes y grupos
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniformes"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let vis = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
        let e_uniform = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: vis,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let e_atlas = wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        };
        let e_samp = wgpu::BindGroupLayoutEntry {
            binding: 2,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let bgl_main = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("principal"),
            entries: &[
                e_uniform,
                e_atlas,
                e_samp,
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
            ],
        });
        let bgl_shadow = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sombras"),
            entries: &[e_uniform, e_atlas, e_samp],
        });
        let bg_main = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("principal"),
            layout: &bgl_main,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&atlas_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&shadow_view) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&shadow_sampler) },
            ],
        });
        let bg_shadow = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sombras"),
            layout: &bgl_shadow,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&atlas_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        });

        // ---------------- pipelines
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let layout_main = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("principal"),
            bind_group_layouts: &[Some(&bgl_main)],
            immediate_size: 0,
        });
        let layout_shadow = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sombras"),
            bind_group_layouts: &[Some(&bgl_shadow)],
            immediate_size: 0,
        });
        let vlayout = wgpu::VertexBufferLayout {
            array_stride: 8,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32x2, offset: 0, shader_location: 0 }],
        };
        let ms = wgpu::MultisampleState { count: SAMPLES, mask: !0, alpha_to_coverage_enabled: false };
        let depth_state = |write: bool, cmp: wgpu::CompareFunction, bias: wgpu::DepthBiasState| wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(write),
            depth_compare: Some(cmp),
            stencil: Default::default(),
            bias,
        };
        let color = |blend: Option<wgpu::BlendState>| {
            [Some(wgpu::ColorTargetState { format: view_format, blend, write_mask: wgpu::ColorWrites::ALL })]
        };
        let opaque_target = color(None);
        let blend_target = color(Some(wgpu::BlendState::ALPHA_BLENDING));
        let pipeline = |label: &str,
                        layout: &wgpu::PipelineLayout,
                        vs: &str,
                        fs: &str,
                        buffers: &[Option<wgpu::VertexBufferLayout>],
                        targets: &[Option<wgpu::ColorTargetState>],
                        cull: Option<wgpu::Face>,
                        depth: wgpu::DepthStencilState,
                        ms: wgpu::MultisampleState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState { cull_mode: cull, ..Default::default() },
                depth_stencil: Some(depth),
                multisample: ms,
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let nobias = wgpu::DepthBiasState::default();
        let vb = [Some(vlayout)];
        let p_sky = pipeline("cielo", &layout_main, "vs_sky", "fs_sky", &[], &opaque_target, None,
            depth_state(false, wgpu::CompareFunction::Always, nobias), ms);
        let p_terrain = pipeline("terreno", &layout_main, "vs_terrain", "fs_terrain", &vb, &opaque_target,
            Some(wgpu::Face::Back), depth_state(true, wgpu::CompareFunction::Less, nobias), ms);
        let p_water = pipeline("agua", &layout_main, "vs_terrain", "fs_water", &vb, &blend_target, None,
            depth_state(false, wgpu::CompareFunction::Less, nobias), ms);
        let p_shadow = pipeline("sombra", &layout_shadow, "vs_shadow", "fs_shadow", &vb, &[], None,
            depth_state(true, wgpu::CompareFunction::Less, wgpu::DepthBiasState { constant: 2, slope_scale: 2.5, clamp: 0.0 }),
            wgpu::MultisampleState::default());

        let index_quads = 1 << 16;
        let index = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("índices"),
            contents: bytemuck::cast_slice(&quad_indices(index_quads)),
            usage: wgpu::BufferUsages::INDEX,
        });
        let (msaa, depth) = Self::targets(&device, view_format, w, h);
        let atlas_rgba = atlas_data.iter().map(|l| l[0].clone()).collect();
        let mut r = Renderer {
            surface, device, queue, config, view_format,
            backend: backend.to_string(),
            msaa, depth, shadow_view, uniforms, bg_main, bg_shadow,
            p_sky, p_terrain, p_water, p_shadow,
            index, index_quads,
            chunks: Vec::new(),
            ring: ChunkGpu { solid: None, n_solid: 0, water: None, n_water: 0 },
            atlas_rgba,
            render_dist: 112.0,
            last_draws: 0,
        };
        let (floor, water) = mesh::ocean_ring();
        r.ring = r.upload(&floor, &water);
        Ok(r)
    }

    fn targets(device: &wgpu::Device, format: wgpu::TextureFormat, w: u32, h: u32) -> (wgpu::TextureView, wgpu::TextureView) {
        let mk = |format, label| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: SAMPLES,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        (mk(format, "msaa"), mk(DEPTH, "profundidad"))
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        let max = self.device.limits().max_texture_dimension_2d;
        let (w, h) = (w.clamp(1, max), h.clamp(1, max));
        if w == self.config.width && h == self.config.height {
            return;
        }
        self.config.width = w;
        self.config.height = h;
        self.surface.configure(&self.device, &self.config);
        (self.msaa, self.depth) = Self::targets(&self.device, self.view_format, w, h);
    }

    fn upload(&mut self, solid: &[Vertex], water: &[Vertex]) -> ChunkGpu {
        let quads = (solid.len().max(water.len()) / 4) as u32;
        if quads > self.index_quads {
            self.index_quads = quads.next_power_of_two();
            self.index = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("índices"),
                contents: bytemuck::cast_slice(&quad_indices(self.index_quads)),
                usage: wgpu::BufferUsages::INDEX,
            });
        }
        let buf = |v: &[Vertex]| {
            (!v.is_empty()).then(|| {
                self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("chunk"),
                    contents: bytemuck::cast_slice(v),
                    usage: wgpu::BufferUsages::VERTEX,
                })
            })
        };
        ChunkGpu {
            solid: buf(solid),
            n_solid: (solid.len() / 4 * 6) as u32,
            water: buf(water),
            n_water: (water.len() / 4 * 6) as u32,
        }
    }

    /// (re)construye la malla de un chunk
    pub fn mesh_chunk(&mut self, w: &World, cx: i32, cz: i32) {
        let (s, wt) = mesh::build_chunk(w, cx, cz);
        let c = self.upload(&s, &wt);
        let i = (cz * NCX + cx) as usize;
        if self.chunks.len() < (NCX * NCZ) as usize {
            self.chunks.resize_with((NCX * NCZ) as usize, || ChunkGpu { solid: None, n_solid: 0, water: None, n_water: 0 });
        }
        self.chunks[i] = c;
    }

    pub fn mesh_all(&mut self, w: &World) {
        for cz in 0..NCZ {
            for cx in 0..NCX {
                self.mesh_chunk(w, cx, cz);
            }
        }
    }

    pub fn render(&mut self, eye: [f32; 3], fwd: [f32; 3], time: f32, target: Option<[i32; 3]>, underwater: bool) {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            _ => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.view_format),
            ..Default::default()
        });
        let (w, h) = (self.config.width as f32, self.config.height as f32);

        // ---------------- cámara
        let eye_v = Vec3::from(eye);
        let proj = directx::perspective(70f32.to_radians(), w / h, 0.08, 2000.0);
        let view_m = look_to_mat4(eye_v, Vec3::from(fwd), Vec3::Y);
        let vp = proj * view_m;
        // ---------------- sol: proyección ortográfica alrededor del jugador, ajustada a texels
        let sun = Vec3::new(0.42, 0.78, 0.46).normalize();
        let rot = look_to_mat4(Vec3::ZERO, -sun, Vec3::Y);
        let center = eye_v + Vec3::from(fwd) * (SHADOW_R * 0.45) * Vec3::new(1.0, 0.0, 1.0);
        let mut c = rot.transform_point3(center);
        let texel = 2.0 * SHADOW_R / SHADOW_SIZE as f32;
        c.x = (c.x / texel).floor() * texel;
        c.y = (c.y / texel).floor() * texel;
        let sun_view = Mat4::from_translation(-Vec3::new(c.x, c.y, c.z + 160.0)) * rot;
        let sun_vp = directx::orthographic(-SHADOW_R, SHADOW_R, -SHADOW_R, SHADOW_R, 1.0, 340.0) * sun_view;

        let u = Uniforms {
            view_proj: vp.to_cols_array_2d(),
            sun_vp: sun_vp.to_cols_array_2d(),
            inv_vp: vp.inverse().to_cols_array_2d(),
            cam: [eye[0], eye[1], eye[2], time],
            sun: [sun.x, sun.y, sun.z, self.render_dist],
            aim: match target {
                Some(t) => [t[0] as f32, t[1] as f32, t[2] as f32, 1.0],
                None => [0.0; 4],
            },
            params: [underwater as u32 as f32, self.view_format.is_srgb() as u32 as f32, 1.0 / SHADOW_SIZE as f32, 0.0],
        };
        self.queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&u));

        // ---------------- chunks visibles (frustum + distancia)
        let planes = frustum_planes(&vp);
        let rd = self.render_dist + CHUNK as f32;
        let mut visible = Vec::new();
        let mut shadowed = Vec::new();
        for cz in 0..NCZ {
            for cx in 0..NCX {
                let (x0, z0) = ((cx * CHUNK) as f32, (cz * CHUNK) as f32);
                let mid = Vec3::new(x0 + 8.0, 32.0, z0 + 8.0);
                let i = (cz * NCX + cx) as usize;
                let dx = (mid.x - eye[0]).abs() - 8.0;
                let dz = (mid.z - eye[2]).abs() - 8.0;
                if dx.max(0.0).hypot(dz.max(0.0)) > rd {
                    continue;
                }
                let lo = Vec3::new(x0, 0.0, z0);
                let hi = Vec3::new(x0 + 16.0, SY as f32, z0 + 16.0);
                if aabb_visible(&planes, lo, hi) {
                    visible.push(i);
                }
                // sombras: chunks cerca del centro de la proyección del sol
                if (mid.x - center.x).abs() < SHADOW_R + 40.0 && (mid.z - center.z).abs() < SHADOW_R + 40.0 {
                    shadowed.push(i);
                }
            }
        }

        let mut enc = self.device.create_command_encoder(&Default::default());
        // ---------------- 1. mapa de sombras
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sombras"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.p_shadow);
            pass.set_bind_group(0, &self.bg_shadow, &[]);
            pass.set_index_buffer(self.index.slice(..), wgpu::IndexFormat::Uint32);
            for &i in &shadowed {
                let c = &self.chunks[i];
                if let Some(b) = &c.solid {
                    pass.set_vertex_buffer(0, b.slice(..));
                    pass.draw_indexed(0..c.n_solid, 0, 0..1);
                }
            }
        }
        // ---------------- 2. escena
        let mut draws = 0;
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("escena"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.msaa,
                    depth_slice: None,
                    resolve_target: Some(&view),
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Discard },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.bg_main, &[]);
            pass.set_pipeline(&self.p_sky);
            pass.draw(0..3, 0..1);
            pass.set_index_buffer(self.index.slice(..), wgpu::IndexFormat::Uint32);
            pass.set_pipeline(&self.p_terrain);
            for c in visible.iter().map(|&i| &self.chunks[i]).chain(std::iter::once(&self.ring)) {
                if let Some(b) = &c.solid {
                    pass.set_vertex_buffer(0, b.slice(..));
                    pass.draw_indexed(0..c.n_solid, 0, 0..1);
                    draws += 1;
                }
            }
            pass.set_pipeline(&self.p_water);
            for c in visible.iter().map(|&i| &self.chunks[i]).chain(std::iter::once(&self.ring)) {
                if let Some(b) = &c.water {
                    pass.set_vertex_buffer(0, b.slice(..));
                    pass.draw_indexed(0..c.n_water, 0, 0..1);
                    draws += 1;
                }
            }
        }
        self.queue.submit([enc.finish()]);
        self.queue.present(frame);
        self.last_draws = draws;
    }
}

/// planos del frustum (profundidad 0..1 de wgpu)
fn frustum_planes(m: &Mat4) -> [Vec4; 6] {
    let (r0, r1, r2, r3) = (m.row(0), m.row(1), m.row(2), m.row(3));
    [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r2, r3 - r2]
}

fn aabb_visible(planes: &[Vec4; 6], lo: Vec3, hi: Vec3) -> bool {
    planes.iter().all(|p| {
        let v = Vec3::new(
            if p.x >= 0.0 { hi.x } else { lo.x },
            if p.y >= 0.0 { hi.y } else { lo.y },
            if p.z >= 0.0 { hi.z } else { lo.z },
        );
        p.x * v.x + p.y * v.y + p.z * v.z + p.w >= 0.0
    })
}
