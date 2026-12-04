//! Render con wgpu (WebGPU o WebGL2), en HDR y con posproceso.
//!
//! Pases por fotograma:
//!   1. sombras del sol: 2 cascadas (cerca nítida, lejos amplia)
//!   2. escena opaca en HDR: cielo físico + terreno PBR
//!   3. copia de la escena (para refracción y reflejos en pantalla)
//!   4. transparentes: agua y cristal (prueba de profundidad hecha en el shader)
//!   5. brillo + rayos de sol -> bloom (5 niveles abajo y arriba)
//!   6. final: exposición, ACES, gradación, FXAA y viñeta -> pantalla

use crate::atmosphere;
use crate::mesh::{self, CHUNK, Vertex};
use crate::textures::{self, TEX};
use crate::world::*;
use glam::camera::rh::{proj::directx, view::look_to_mat4};
use glam::{Mat4, Vec3, Vec4};
use wgpu::util::DeviceExt;

const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const NEAR: f32 = 0.08;
const FAR: f32 = 2000.0;
const BLOOM_LEVELS: usize = 5;
pub const NCX: i32 = SX / CHUNK;
pub const NCZ: i32 = SZ / CHUNK;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],
    inv_vp: [[f32; 4]; 4],
    sun_vp0: [[f32; 4]; 4],
    sun_vp1: [[f32; 4]; 4],
    prev_vp: [[f32; 4]; 4],
    cam: [f32; 4],
    sun: [f32; 4],
    sun_col: [f32; 4],
    amb_up: [f32; 4],
    amb_side: [f32; 4],
    amb_down: [f32; 4],
    screen: [f32; 4],
    params: [f32; 4],
    near_far: [f32; 4],
    aim: [f32; 4],
    extra: [f32; 4],
    taa: [f32; 4],
}

struct ChunkGpu {
    solid: Option<wgpu::Buffer>,
    n_solid: u32,
    trans: Option<wgpu::Buffer>,
    n_trans: u32,
}

impl ChunkGpu {
    fn empty() -> Self {
        ChunkGpu { solid: None, n_solid: 0, trans: None, n_trans: 0 }
    }
}

/// texturas que dependen del tamaño de la imagen (se rehacen al cambiarlo)
struct Targets {
    hdr: wgpu::Texture,
    hdr_view: wgpu::TextureView,
    copy: wgpu::Texture,
    depth_view: wgpu::TextureView,
    bloom: Vec<wgpu::TextureView>,
    vol: wgpu::TextureView,
    ldr: wgpu::TextureView,
    hist: [wgpu::TextureView; 2],
    bg_screen: wgpu::BindGroup,
    bg_vol: wgpu::BindGroup,
    bg_bright: wgpu::BindGroup,
    bg_down: Vec<wgpu::BindGroup>, // fuente: nivel i-1
    bg_up: Vec<wgpu::BindGroup>,   // fuente: nivel i
    bg_final: wgpu::BindGroup,
    bg_taa: [wgpu::BindGroup; 2],     // escribe en hist[i], lee hist[1-i]
    bg_present: [wgpu::BindGroup; 2], // muestra hist[i]
    bg_present_ldr: wgpu::BindGroup,
    w: u32,
    h: u32,
}

pub struct Settings {
    pub high: bool,
    pub shadow_size: u32,
    pub ssr_steps: f32,
}

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pub backend: String,
    pub settings: Settings,
    hdr_format: wgpu::TextureFormat,
    hdr_scale: f32,
    uniforms: wgpu::Buffer,
    cascade_bufs: [wgpu::Buffer; 2],
    bg_main: wgpu::BindGroup,
    bg_shadow: wgpu::BindGroup,
    bg_cascade: [wgpu::BindGroup; 2],
    shadow_layers: [wgpu::TextureView; 2],
    bgl_screen: wgpu::BindGroupLayout,
    bgl_post: wgpu::BindGroupLayout,
    lin_samp: wgpu::Sampler,
    shadow_array: wgpu::TextureView,
    shadow_samp: wgpu::Sampler,
    dummy_view: wgpu::TextureView,
    p_sky: wgpu::RenderPipeline,
    p_terrain: wgpu::RenderPipeline,
    p_trans: wgpu::RenderPipeline,
    p_shadow: wgpu::RenderPipeline,
    p_bright: wgpu::RenderPipeline,
    p_down: wgpu::RenderPipeline,
    p_up: wgpu::RenderPipeline,
    p_final: wgpu::RenderPipeline,
    p_vol: wgpu::RenderPipeline,
    p_taa: wgpu::RenderPipeline,
    p_present: wgpu::RenderPipeline,
    pub taa: bool,
    frame: u32,
    prev_vp: Mat4,
    history_valid: bool,
    index: wgpu::Buffer,
    index_quads: u32,
    chunks: Vec<ChunkGpu>,
    ring: ChunkGpu,
    targets: Option<Targets>,
    pub scale: f32, // resolución interna respecto al canvas
    sky: atmosphere::Sky,
    sun: Vec3,
    pub icons: Vec<Vec<u8>>, // color nivel 0 de cada capa (para la barra)
    pub render_dist: f32,
    pub exposure: f32,
    pub last_draws: u32,
}

fn quad_indices(quads: u32) -> Vec<u32> {
    (0..quads).flat_map(|q| { let b = q * 4; [b, b + 1, b + 2, b, b + 2, b + 3] }).collect()
}

fn layers() -> usize {
    // en WebGL2 una textura con capas múltiplo de 6 se toma por cubemap: relleno
    let l = NBLOCKS * 3;
    if l % 6 == 0 { l + 1 } else { l }
}

fn f16_bytes(v: &[[f32; 3]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 8);
    for c in v {
        for x in [c[0], c[1], c[2], 1.0] {
            out.extend_from_slice(&half::f16::from_f32(x).to_le_bytes());
        }
    }
    out
}

impl Renderer {
    pub async fn new(canvas: web_sys::HtmlCanvasElement, high: bool) -> Result<Self, String> {
        let (w, h) = (canvas.width().max(1), canvas.height().max(1));
        // ---------------- adaptador: WebGPU y, si no, WebGL2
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
                    ..Default::default()
                })
                .await
            {
                let surface = inst.create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone())).map_err(|e| e.to_string())?;
                chosen = Some((surface, adapter, "WebGPU"));
            }
        }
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
        surface.configure(&device, &config);

        // ---------------- formato HDR: float16 si se puede pintar y mezclar en él
        let f16 = adapter.get_texture_format_features(wgpu::TextureFormat::Rgba16Float);
        let hdr_ok = f16.allowed_usages.contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
            && f16.flags.contains(wgpu::TextureFormatFeatureFlags::BLENDABLE)
            && f16.flags.contains(wgpu::TextureFormatFeatureFlags::FILTERABLE);
        let (hdr_format, hdr_scale) = if hdr_ok {
            (wgpu::TextureFormat::Rgba16Float, 1.0)
        } else {
            (wgpu::TextureFormat::Rgba8Unorm, 0.25) // sin float: HDR comprimido en 8 bits
        };
        let max_tex = device.limits().max_texture_dimension_2d;
        let settings = Settings {
            high,
            shadow_size: if high { 2048.min(max_tex) } else { 1024 },
            ssr_steps: if high { 28.0 } else { 14.0 },
        };

        // ---------------- texturas de bloques (color y normal+rugosidad) con mipmaps
        let nl = layers();
        let mips = (TEX as f32).log2() as u32 + 1;
        let mk_array = |label, format| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: TEX as u32, height: TEX as u32, depth_or_array_layers: nl as u32 },
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let albedo = mk_array("color", wgpu::TextureFormat::Rgba8UnormSrgb);
        let normals = mk_array("normales", wgpu::TextureFormat::Rgba8Unorm);
        let mut icons = Vec::with_capacity(nl);
        for l in 0..nl {
            let (b, f) = ((l / 3) as u8, l % 3);
            let b = if (b as usize) < NBLOCKS { b } else { AIR };
            let (col, nor) = textures::layer_maps(b, f);
            icons.push(col.clone());
            for (tex, levels) in [(&albedo, textures::mips(col, false)), (&normals, textures::mips(nor, true))] {
                for (m, data) in levels.iter().enumerate() {
                    let s = (TEX >> m) as u32;
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo { texture: tex, mip_level: m as u32, origin: wgpu::Origin3d { x: 0, y: 0, z: l as u32 }, aspect: wgpu::TextureAspect::All },
                        data,
                        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * s), rows_per_image: Some(s) },
                        wgpu::Extent3d { width: s, height: s, depth_or_array_layers: 1 },
                    );
                }
            }
        }
        let array_view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        let albedo_view = array_view(&albedo);
        let normal_view = array_view(&normals);
        let aniso = adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::ANISOTROPIC_FILTERING);
        let samp = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: if aniso { 8 } else { 1 },
            ..Default::default()
        });
        let lin_samp = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        // ---------------- cielo físico (CPU, una vez)
        let (e, az) = (30f32.to_radians(), 35f32.to_radians());
        let sun = Vec3::new(e.cos() * az.cos(), e.sin(), e.cos() * az.sin());
        let sky = atmosphere::build(sun.to_array());
        let sky_tex = device.create_texture_with_data(
            &queue,
            &wgpu::TextureDescriptor {
                label: Some("cielo"),
                size: wgpu::Extent3d { width: atmosphere::LUT_W as u32, height: atmosphere::LUT_H as u32, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &f16_bytes(&sky.lut),
        );
        let sky_view = sky_tex.create_view(&Default::default());

        // ---------------- sombras: 2 capas de profundidad
        let shadow_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sombras"),
            size: wgpu::Extent3d { width: settings.shadow_size, height: settings.shadow_size, depth_or_array_layers: 2 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_array = shadow_tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        let layer_view = |i| shadow_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer: i,
            array_layer_count: Some(1),
            ..Default::default()
        });
        let shadow_layers = [layer_view(0), layer_view(1)];
        let shadow_samp = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });

        // ---------------- buffers de uniformes
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniformes"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mk_cascade = || device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cascada"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let cascade_bufs = [mk_cascade(), mk_cascade()];

        // ---------------- layouts
        use wgpu::{BindGroupLayoutEntry as E, BindingType as T, ShaderStages as S};
        let vf = S::VERTEX | S::FRAGMENT;
        let ubuf = |b, vis| E { binding: b, visibility: vis, ty: T::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let tex = |b, dim, st| E { binding: b, visibility: S::FRAGMENT, ty: T::Texture { sample_type: st, view_dimension: dim, multisampled: false }, count: None };
        let flt = wgpu::TextureSampleType::Float { filterable: true };
        let smp = |b, k| E { binding: b, visibility: S::FRAGMENT, ty: T::Sampler(k), count: None };
        use wgpu::SamplerBindingType::{Comparison, Filtering};
        use wgpu::TextureViewDimension::{D2, D2Array};
        let bgl = |label, entries: &[E]| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries });
        let bgl_main = bgl("escena", &[
            ubuf(0, vf), tex(1, D2Array, flt), tex(2, D2Array, flt), smp(3, Filtering),
            tex(4, D2Array, wgpu::TextureSampleType::Depth), smp(5, Comparison), tex(6, D2, flt), smp(7, Filtering),
        ]);
        let bgl_screen = bgl("pantalla", &[tex(0, D2, flt)]);
        let bgl_shadow = bgl("sombras", &[ubuf(0, vf), tex(1, D2Array, flt), smp(2, Filtering)]);
        let bgl_cascade = bgl("cascada", &[ubuf(0, S::VERTEX)]);
        let bgl_post = bgl("posproceso", &[
            ubuf(0, vf), tex(1, D2, flt), tex(2, D2, flt), smp(3, Filtering), tex(4, D2, flt),
            tex(5, D2Array, wgpu::TextureSampleType::Depth), smp(6, Comparison),
        ]);

        use wgpu::BindingResource as R;
        let entry = bge;
        let bg_main = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("escena"),
            layout: &bgl_main,
            entries: &[
                entry(0, uniforms.as_entire_binding()), entry(1, R::TextureView(&albedo_view)), entry(2, R::TextureView(&normal_view)),
                entry(3, R::Sampler(&samp)), entry(4, R::TextureView(&shadow_array)), entry(5, R::Sampler(&shadow_samp)),
                entry(6, R::TextureView(&sky_view)), entry(7, R::Sampler(&lin_samp)),
            ],
        });
        let bg_shadow = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sombras"),
            layout: &bgl_shadow,
            entries: &[entry(0, uniforms.as_entire_binding()), entry(1, R::TextureView(&albedo_view)), entry(2, R::Sampler(&samp))],
        });
        let mk_bgc = |b: &wgpu::Buffer| device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("cascada"), layout: &bgl_cascade, entries: &[entry(0, b.as_entire_binding())] });
        let bg_cascade = [mk_bgc(&cascade_bufs[0]), mk_bgc(&cascade_bufs[1])];

        // ---------------- shaders y pipelines
        let common = include_str!("common.wgsl");
        let module = |label, src: &str| device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(format!("{common}\n{src}").into()),
        });
        let m_scene = module("escena", include_str!("scene.wgsl"));
        let m_shadow = module("sombras", include_str!("shadow.wgsl"));
        let m_post = module("posproceso", include_str!("post.wgsl"));
        let playout = |groups: &[Option<&wgpu::BindGroupLayout>]| device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: groups, immediate_size: 0 });
        let l_scene = playout(&[Some(&bgl_main)]);
        let l_trans = playout(&[Some(&bgl_main), Some(&bgl_screen)]);
        let l_shadow = playout(&[Some(&bgl_shadow), Some(&bgl_cascade)]);
        let l_post = playout(&[Some(&bgl_post)]);
        let vlayout = [Some(wgpu::VertexBufferLayout {
            array_stride: 12,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32x3, offset: 0, shader_location: 0 }],
        })];
        let depth = |write: bool, cmp, bias| Some(wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(write),
            depth_compare: Some(cmp),
            stencil: Default::default(),
            bias,
        });
        let target = |f: wgpu::TextureFormat, blend: Option<wgpu::BlendState>| [Some(wgpu::ColorTargetState { format: f, blend, write_mask: wgpu::ColorWrites::ALL })];
        #[allow(clippy::too_many_arguments)]
        let pipe = |label: &str, layout: &wgpu::PipelineLayout, m: &wgpu::ShaderModule, vs: &str, fs: &str,
                    buffers: &[Option<wgpu::VertexBufferLayout>], targets: &[Option<wgpu::ColorTargetState>],
                    cull: Option<wgpu::Face>, depth_stencil: Option<wgpu::DepthStencilState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState { module: m, entry_point: Some(vs), compilation_options: Default::default(), buffers },
                primitive: wgpu::PrimitiveState { cull_mode: cull, ..Default::default() },
                depth_stencil,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState { module: m, entry_point: Some(fs), compilation_options: Default::default(), targets }),
                multiview_mask: None,
                cache: None,
            })
        };
        use wgpu::CompareFunction as C;
        let nob = wgpu::DepthBiasState::default();
        let hdr_t = target(hdr_format, None);
        let p_sky = pipe("cielo", &l_scene, &m_scene, "vs_sky", "fs_sky", &[], &hdr_t, None, depth(false, C::Always, nob));
        let p_terrain = pipe("terreno", &l_scene, &m_scene, "vs_terrain", "fs_terrain", &vlayout, &hdr_t, Some(wgpu::Face::Back), depth(true, C::Less, nob));
        let p_trans = pipe("transparentes", &l_trans, &m_scene, "vs_terrain", "fs_trans", &vlayout, &hdr_t, None, None);
        let p_shadow = pipe("sombra", &l_shadow, &m_shadow, "vs_shadow", "fs_shadow", &vlayout, &[], None,
            depth(true, C::Less, wgpu::DepthBiasState { constant: 2, slope_scale: 2.0, clamp: 0.0 }));
        let p_bright = pipe("brillo", &l_post, &m_post, "vs_full", "fs_bright", &[], &hdr_t, None, None);
        let p_down = pipe("bloom-", &l_post, &m_post, "vs_full", "fs_down", &[], &hdr_t, None, None);
        let add = wgpu::BlendState {
            color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
            alpha: wgpu::BlendComponent::REPLACE,
        };
        let p_up = pipe("bloom+", &l_post, &m_post, "vs_full", "fs_up", &[], &target(hdr_format, Some(add)), None, None);
        let ldr_t = target(wgpu::TextureFormat::Rgba8Unorm, None);
        let p_final = pipe("final", &l_post, &m_post, "vs_full", "fs_final", &[], &ldr_t, None, None);
        let p_vol = pipe("volumétricos", &l_post, &m_post, "vs_full", "fs_vol", &[], &hdr_t, None, None);
        let p_taa = pipe("taa", &l_post, &m_post, "vs_full", "fs_taa", &[], &ldr_t, None, None);
        let p_present = pipe("pantalla", &l_post, &m_post, "vs_full", "fs_present", &[], &target(config.format, None), None, None);

        let dummy_view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("vacía"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: hdr_format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let index_quads = 1 << 16;
        let index = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("índices"),
            contents: bytemuck::cast_slice(&quad_indices(index_quads)),
            usage: wgpu::BufferUsages::INDEX,
        });
        let mut r = Renderer {
            surface, device, queue, config,
            backend: backend.to_string(),
            settings, hdr_format, hdr_scale,
            uniforms, cascade_bufs, bg_main, bg_shadow, bg_cascade, shadow_layers,
            bgl_screen, bgl_post, lin_samp, shadow_array, shadow_samp, dummy_view,
            p_sky, p_terrain, p_trans, p_shadow, p_bright, p_down, p_up, p_final, p_vol, p_taa, p_present,
            taa: true,
            frame: 0,
            prev_vp: Mat4::IDENTITY,
            history_valid: false,
            index, index_quads,
            chunks: Vec::new(),
            ring: ChunkGpu::empty(),
            targets: None,
            scale: 1.0,
            sky, sun, icons,
            render_dist: if high { 400.0 } else { 160.0 },
            exposure: 0.62,
            last_draws: 0,
        };
        let (floor, water) = mesh::ocean_ring();
        r.ring = r.upload(&floor, &water);
        Ok(r)
    }

    fn build_targets(&self, w: u32, h: u32) -> Targets {
        let d = &self.device;
        let mk = |label, w: u32, h: u32, format, usage| d.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        });
        use wgpu::TextureUsages as TU;
        let hdr = mk("hdr", w, h, self.hdr_format, TU::RENDER_ATTACHMENT | TU::TEXTURE_BINDING | TU::COPY_SRC);
        let copy = mk("copia", w, h, self.hdr_format, TU::TEXTURE_BINDING | TU::COPY_DST);
        let depth = mk("profundidad", w, h, DEPTH, TU::RENDER_ATTACHMENT);
        let hdr_view = hdr.create_view(&Default::default());
        let copy_view = copy.create_view(&Default::default());
        let depth_view = depth.create_view(&Default::default());
        let mut bloom = Vec::new();
        let (mut bw, mut bh) = (w / 2, h / 2);
        for _ in 0..BLOOM_LEVELS {
            bloom.push(mk("bloom", bw, bh, self.hdr_format, TU::RENDER_ATTACHMENT | TU::TEXTURE_BINDING).create_view(&Default::default()));
            bw = (bw / 2).max(1);
            bh = (bh / 2).max(1);
        }
        let rt = TU::RENDER_ATTACHMENT | TU::TEXTURE_BINDING;
        let vol = mk("volumétricos", w / 2, h / 2, self.hdr_format, rt).create_view(&Default::default());
        let ldr = mk("ldr", w, h, wgpu::TextureFormat::Rgba8Unorm, rt).create_view(&Default::default());
        let hist = [
            mk("historial", w, h, wgpu::TextureFormat::Rgba8Unorm, rt).create_view(&Default::default()),
            mk("historial", w, h, wgpu::TextureFormat::Rgba8Unorm, rt).create_view(&Default::default()),
        ];
        use wgpu::BindingResource as R;
        let e = bge;
        let bg_screen = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pantalla"),
            layout: &self.bgl_screen,
            entries: &[e(0, R::TextureView(&copy_view))],
        });
        let post = |a: &wgpu::TextureView, b: &wgpu::TextureView, c: &wgpu::TextureView| d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("posproceso"),
            layout: &self.bgl_post,
            entries: &[
                e(0, self.uniforms.as_entire_binding()), e(1, R::TextureView(a)), e(2, R::TextureView(b)),
                e(3, R::Sampler(&self.lin_samp)), e(4, R::TextureView(c)),
                e(5, R::TextureView(&self.shadow_array)), e(6, R::Sampler(&self.shadow_samp)),
            ],
        });
        let dm = &self.dummy_view;
        let bg_vol = post(&hdr_view, dm, dm);
        let bg_bright = post(&hdr_view, dm, dm);
        let bg_down = (1..BLOOM_LEVELS).map(|i| post(&bloom[i - 1], dm, dm)).collect();
        let bg_up = (1..BLOOM_LEVELS).map(|i| post(&bloom[i], dm, dm)).collect();
        let bg_final = post(&hdr_view, &bloom[0], &vol);
        let bg_taa = [post(&ldr, &hist[1], &hdr_view), post(&ldr, &hist[0], &hdr_view)];
        let bg_present = [post(&hist[0], dm, dm), post(&hist[1], dm, dm)];
        let bg_present_ldr = post(&ldr, dm, dm);
        Targets {
            hdr, hdr_view, copy, depth_view, bloom, vol, ldr, hist,
            bg_screen, bg_vol, bg_bright, bg_down, bg_up, bg_final, bg_taa, bg_present, bg_present_ldr, w, h,
        }
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        let max = self.device.limits().max_texture_dimension_2d;
        let (w, h) = (w.clamp(1, max), h.clamp(1, max));
        if w != self.config.width || h != self.config.height {
            self.config.width = w;
            self.config.height = h;
            self.surface.configure(&self.device, &self.config);
        }
    }

    fn upload(&mut self, solid: &[Vertex], trans: &[Vertex]) -> ChunkGpu {
        let quads = (solid.len().max(trans.len()) / 4) as u32;
        if quads > self.index_quads {
            self.index_quads = quads.next_power_of_two();
            self.index = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("índices"),
                contents: bytemuck::cast_slice(&quad_indices(self.index_quads)),
                usage: wgpu::BufferUsages::INDEX,
            });
        }
        let buf = |v: &[Vertex]| (!v.is_empty()).then(|| self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("chunk"),
            contents: bytemuck::cast_slice(v),
            usage: wgpu::BufferUsages::VERTEX,
        }));
        ChunkGpu { solid: buf(solid), n_solid: (solid.len() / 4 * 6) as u32, trans: buf(trans), n_trans: (trans.len() / 4 * 6) as u32 }
    }

    pub fn mesh_chunk(&mut self, w: &World, cx: i32, cz: i32) {
        let (s, t) = mesh::build_chunk(w, cx, cz);
        let c = self.upload(&s, &t);
        if self.chunks.len() < (NCX * NCZ) as usize {
            self.chunks.resize_with((NCX * NCZ) as usize, ChunkGpu::empty);
        }
        self.chunks[(cz * NCX + cx) as usize] = c;
    }

    pub fn mesh_all(&mut self, w: &World) {
        for cz in 0..NCZ {
            for cx in 0..NCX {
                self.mesh_chunk(w, cx, cz);
            }
        }
    }

    /// matriz ortográfica del sol centrada en `center`, ajustada a texels para que no tiemble
    fn sun_matrix(&self, center: Vec3, radius: f32) -> Mat4 {
        let rot = look_to_mat4(Vec3::ZERO, -self.sun, Vec3::Y);
        let mut c = rot.transform_point3(center);
        let texel = 2.0 * radius / self.settings.shadow_size as f32;
        c.x = (c.x / texel).floor() * texel;
        c.y = (c.y / texel).floor() * texel;
        let view = Mat4::from_translation(-Vec3::new(c.x, c.y, c.z + 200.0)) * rot;
        directx::orthographic(-radius, radius, -radius, radius, 1.0, 420.0) * view
    }

    pub fn render(&mut self, eye: [f32; 3], fwd: [f32; 3], time: f32, target: Option<[i32; 3]>, underwater: bool) {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            _ => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
        };
        let out_view = frame.texture.create_view(&Default::default());
        // resolución interna
        let (rw, rh) = (
            ((self.config.width as f32 * self.scale) as u32).max(1),
            ((self.config.height as f32 * self.scale) as u32).max(1),
        );
        if self.targets.as_ref().is_none_or(|t| t.w != rw || t.h != rh) {
            self.targets = Some(self.build_targets(rw, rh));
            self.history_valid = false;
        }

        // ---------------- cámara y sol
        let eye_v = Vec3::from(eye);
        let fwd_v = Vec3::from(fwd);
        let proj = directx::perspective(72f32.to_radians(), rw as f32 / rh as f32, NEAR, FAR);
        let view_m = look_to_mat4(eye_v, fwd_v, Vec3::Y);
        let vp_nojit = proj * view_m;
        // TAA: desplazamiento de subpíxel distinto en cada fotograma (secuencia de Halton 2,3)
        self.frame = self.frame.wrapping_add(1);
        let (jx, jy) = if self.taa {
            let i = self.frame % 8 + 1;
            ((halton(i, 2) - 0.5) * 2.0 / rw as f32, (halton(i, 3) - 0.5) * 2.0 / rh as f32)
        } else {
            (0.0, 0.0)
        };
        let mut proj_j = proj;
        proj_j.z_axis.x -= jx;
        proj_j.z_axis.y -= jy;
        let vp = proj_j * view_m;
        let flat_fwd = Vec3::new(fwd[0], 0.0, fwd[2]).normalize_or_zero();
        let c0 = eye_v + flat_fwd * 10.0;
        let c1 = eye_v + flat_fwd * 45.0;
        let (r0, r1) = (22.0, 95.0);
        let sun_vp0 = self.sun_matrix(c0, r0);
        let sun_vp1 = self.sun_matrix(c1, r1);
        // posición del sol en pantalla (para los rayos)
        let sp = vp * (eye_v + self.sun * 1000.0).extend(1.0);
        let (mut sun_uv, mut sun_vis) = ([0.5, 0.5], 0.0);
        if sp.w > 0.0 {
            let ndc = sp.truncate() / sp.w;
            sun_uv = [ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5];
            let off = (ndc.x.abs().max(ndc.y.abs()) - 1.0).max(0.0);
            sun_vis = (1.0 - off * 1.5).clamp(0.0, 1.0) * fwd_v.dot(self.sun).max(0.0).sqrt();
        }
        let sk = &self.sky;
        let v4 = |c: [f32; 3], w: f32| [c[0], c[1], c[2], w];
        let u = Uniforms {
            view_proj: vp.to_cols_array_2d(),
            inv_vp: vp.inverse().to_cols_array_2d(),
            sun_vp0: sun_vp0.to_cols_array_2d(),
            sun_vp1: sun_vp1.to_cols_array_2d(),
            prev_vp: if self.history_valid { self.prev_vp } else { vp_nojit }.to_cols_array_2d(),
            cam: [eye[0], eye[1], eye[2], time],
            sun: [self.sun.x, self.sun.y, self.sun.z, self.render_dist],
            sun_col: v4(sk.sun, self.exposure),
            amb_up: v4(sk.amb_up, SEA as f32),
            amb_side: v4(sk.amb_side, self.settings.ssr_steps),
            amb_down: v4(sk.amb_down, self.settings.high as u32 as f32),
            screen: [rw as f32, rh as f32, 1.0 / rw as f32, 1.0 / rh as f32],
            params: [underwater as u32 as f32, self.config.format.is_srgb() as u32 as f32, self.hdr_scale, 1.0 / self.settings.shadow_size as f32],
            near_far: [NEAR, FAR, sun_uv[0], sun_uv[1]],
            aim: match target {
                Some(t) => [t[0] as f32, t[1] as f32, t[2] as f32, 1.0],
                None => [0.0; 4],
            },
            extra: [if underwater { 0.0 } else { sun_vis }, self.history_valid as u32 as f32, 0.0, 0.0],
            taa: [jx * 0.5, -jy * 0.5, self.taa as u32 as f32, self.frame as f32],
        };
        self.queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&u));
        self.queue.write_buffer(&self.cascade_bufs[0], 0, bytemuck::cast_slice(&sun_vp0.to_cols_array()));
        self.queue.write_buffer(&self.cascade_bufs[1], 0, bytemuck::cast_slice(&sun_vp1.to_cols_array()));

        // ---------------- chunks visibles
        let planes = frustum_planes(&vp);
        let rd = self.render_dist + CHUNK as f32;
        let (mut visible, mut sh0, mut sh1) = (Vec::new(), Vec::new(), Vec::new());
        for cz in 0..NCZ {
            for cx in 0..NCX {
                let (x0, z0) = ((cx * CHUNK) as f32, (cz * CHUNK) as f32);
                let (mx, mz) = (x0 + 8.0, z0 + 8.0);
                let i = (cz * NCX + cx) as usize;
                let near_xz = |c: Vec3, r: f32| (mx - c.x).abs() < r + 12.0 && (mz - c.z).abs() < r + 12.0;
                if near_xz(c0, r0 + 20.0) {
                    sh0.push(i);
                }
                if near_xz(c1, r1 + 30.0) {
                    sh1.push(i);
                }
                let dx = ((mx - eye[0]).abs() - 8.0).max(0.0);
                let dz = ((mz - eye[2]).abs() - 8.0).max(0.0);
                if dx.hypot(dz) <= rd
                    && aabb_visible(&planes, Vec3::new(x0, 0.0, z0), Vec3::new(x0 + 16.0, SY as f32, z0 + 16.0))
                {
                    visible.push(i);
                }
            }
        }

        let t = self.targets.as_ref().unwrap();
        let mut enc = self.device.create_command_encoder(&Default::default());
        let mut draws = 0;
        // ---------------- 1. sombras
        for (k, list) in [(0usize, &sh0), (1, &sh1)] {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sombras"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_layers[k],
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.p_shadow);
            pass.set_bind_group(0, &self.bg_shadow, &[]);
            pass.set_bind_group(1, &self.bg_cascade[k], &[]);
            pass.set_index_buffer(self.index.slice(..), wgpu::IndexFormat::Uint32);
            for &i in list.iter() {
                let c = &self.chunks[i];
                if let Some(b) = &c.solid {
                    pass.set_vertex_buffer(0, b.slice(..));
                    pass.draw_indexed(0..c.n_solid, 0, 0..1);
                }
            }
        }
        let chunk_iter = || visible.iter().map(|&i| &self.chunks[i]).chain(std::iter::once(&self.ring));
        // ---------------- 2. escena opaca
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("escena"),
                color_attachments: &[Some(color_pass(&t.hdr_view, wgpu::LoadOp::Clear(wgpu::Color::BLACK)))],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.depth_view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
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
            for c in chunk_iter() {
                if let Some(b) = &c.solid {
                    pass.set_vertex_buffer(0, b.slice(..));
                    pass.draw_indexed(0..c.n_solid, 0, 0..1);
                    draws += 1;
                }
            }
        }
        // ---------------- 3. copia para refracción y reflejos
        enc.copy_texture_to_texture(
            t.hdr.as_image_copy(),
            t.copy.as_image_copy(),
            wgpu::Extent3d { width: t.w, height: t.h, depth_or_array_layers: 1 },
        );
        // ---------------- 4. agua y cristal
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("transparentes"),
                color_attachments: &[Some(color_pass(&t.hdr_view, wgpu::LoadOp::Load))],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.p_trans);
            pass.set_bind_group(0, &self.bg_main, &[]);
            pass.set_bind_group(1, &t.bg_screen, &[]);
            pass.set_index_buffer(self.index.slice(..), wgpu::IndexFormat::Uint32);
            for c in chunk_iter() {
                if let Some(b) = &c.trans {
                    pass.set_vertex_buffer(0, b.slice(..));
                    pass.draw_indexed(0..c.n_trans, 0, 0..1);
                    draws += 1;
                }
            }
        }
        // ---------------- 5. posproceso
        let post = |enc: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, pipe: &wgpu::RenderPipeline, bg: &wgpu::BindGroup, load| {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("posproceso"),
                color_attachments: &[Some(color_pass(view, load))],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, bg, &[]);
            pass.draw(0..3, 0..1);
        };
        let clear = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
        post(&mut enc, &t.vol, &self.p_vol, &t.bg_vol, clear);
        post(&mut enc, &t.bloom[0], &self.p_bright, &t.bg_bright, clear);
        for i in 1..BLOOM_LEVELS {
            post(&mut enc, &t.bloom[i], &self.p_down, &t.bg_down[i - 1], clear);
        }
        for i in (1..BLOOM_LEVELS).rev() {
            post(&mut enc, &t.bloom[i - 1], &self.p_up, &t.bg_up[i - 1], wgpu::LoadOp::Load);
        }
        post(&mut enc, &t.ldr, &self.p_final, &t.bg_final, clear);
        // ---------------- 6. TAA y a la pantalla
        if self.taa {
            let cur = (self.frame & 1) as usize;
            post(&mut enc, &t.hist[cur], &self.p_taa, &t.bg_taa[cur], clear);
            post(&mut enc, &out_view, &self.p_present, &t.bg_present[cur], clear);
        } else {
            post(&mut enc, &out_view, &self.p_present, &t.bg_present_ldr, clear);
        }
        self.queue.submit([enc.finish()]);
        self.queue.present(frame);
        self.prev_vp = vp_nojit;
        self.history_valid = true;
        self.last_draws = draws;
    }
}

/// secuencia de baja discrepancia de Halton (0..1)
fn halton(mut i: u32, base: u32) -> f32 {
    let (mut f, mut r) = (1.0f32, 0.0f32);
    while i > 0 {
        f /= base as f32;
        r += f * (i % base) as f32;
        i /= base;
    }
    r
}

fn bge(binding: u32, resource: wgpu::BindingResource<'_>) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry { binding, resource }
}

fn color_pass(view: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load, store: wgpu::StoreOp::Store } }
}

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
