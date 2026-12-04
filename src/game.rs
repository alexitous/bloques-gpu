//! Interfaz con JS: el juego completo (mundo + jugador + render) para wasm-bindgen.

use crate::render;
use crate::world::*;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct Game {
    world: World,
    player: Player,
    r: render::Renderer,
    time: f32,
    target: Option<([i32; 3], [i32; 3])>,
    dirty: Vec<(i32, i32)>, // chunks pendientes de rehacer su malla
}

#[wasm_bindgen]
impl Game {
    /// crea el juego sobre un canvas (asíncrono: hay que pedir la GPU)
    /// high: calidad alta (sombras de 2048, más pasos de reflejos y nubes con más detalle)
    pub async fn create(canvas: web_sys::HtmlCanvasElement, seed: i32, high: bool) -> Result<Game, JsValue> {
        console_error_panic_hook::set_once();
        let r = render::Renderer::new(canvas, high).await.map_err(|e| JsValue::from_str(&e))?;
        let world = World::new(seed);
        let player = Player::spawn(&world);
        let mut g = Game { world, player, r, time: 0.0, target: None, dirty: Vec::new() };
        g.r.mesh_all(&g.world);
        Ok(g)
    }

    /// un fotograma: entrada -> física -> acciones -> render.
    /// act: 1 romper, 2 poner el bloque sel (1..9)
    #[allow(clippy::too_many_arguments)]
    pub fn frame(&mut self, dt: f32, mx: f32, mz: f32, jump: bool, ldx: f32, ldy: f32, act: u32, sel: u32) {
        self.update(dt, mx, mz, jump, ldx, ldy, act, sel);
        self.draw();
    }

    /// solo la lógica (sin dibujar): para las pruebas automáticas
    #[allow(clippy::too_many_arguments)]
    pub fn update(&mut self, dt: f32, mx: f32, mz: f32, jump: bool, ldx: f32, ldy: f32, act: u32, sel: u32) {
        let p = &mut self.player;
        p.yaw -= ldx * 0.0035;
        p.pitch = (p.pitch - ldy * 0.0035).clamp(-1.55, 1.55);
        p.update(&self.world, dt, mx, mz, jump);
        self.time += dt.clamp(0.0, 0.1);
        self.pick();
        if let Some((t, q)) = self.target {
            if act == 1 {
                self.edit(t, AIR);
                // una planta encima se cae con el bloque
                if plant(self.world.get(t[0], t[1] + 1, t[2])) {
                    self.edit([t[0], t[1] + 1, t[2]], AIR);
                }
            } else if act == 2 && (1..=9).contains(&sel) {
                let old = self.world.get(q[0], q[1], q[2]);
                if old == AIR || old == WATER || plant(old) {
                    self.world.set(q[0], q[1], q[2], sel as u8);
                    let [x, y, z] = self.player.p;
                    if Player::collide(&self.world, x, y, z) {
                        self.world.set(q[0], q[1], q[2], old);
                    } else {
                        self.edit(q, sel as u8);
                    }
                }
            }
            self.pick();
        }
    }

    pub fn draw(&mut self) {
        for (x, z) in std::mem::take(&mut self.dirty) {
            self.r.mesh_chunk(&self.world, x, z);
        }
        let eye = self.player.eye();
        let uw = self.world.get(ifloor(eye[0]), ifloor(eye[1] + 0.1), ifloor(eye[2])) == WATER;
        self.r.render(eye, self.player.forward(), self.time, self.target.map(|t| t.0), uw);
    }

    fn pick(&mut self) {
        self.target = self.world.pick(self.player.eye(), self.player.forward(), 5.0);
    }

    /// cambia un bloque y rehace las mallas afectadas (también las vecinas si está en un borde)
    fn edit(&mut self, c: [i32; 3], b: u8) {
        self.world.set(c[0], c[1], c[2], b);
        let (cx, cz) = (c[0] >> 4, c[2] >> 4);
        let mut todo = vec![(cx, cz)];
        if c[0] & 15 == 0 {
            todo.push((cx - 1, cz));
        }
        if c[0] & 15 == 15 {
            todo.push((cx + 1, cz));
        }
        if c[2] & 15 == 0 {
            todo.push((cx, cz - 1));
        }
        if c[2] & 15 == 15 {
            todo.push((cx, cz + 1));
        }
        for (x, z) in todo {
            if (0..render::NCX).contains(&x) && (0..render::NCZ).contains(&z) && !self.dirty.contains(&(x, z)) {
                self.dirty.push((x, z));
            }
        }
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        self.r.resize(w, h);
    }

    pub fn set_render_distance(&mut self, d: f32) {
        self.r.render_dist = d.clamp(32.0, 400.0);
    }

    pub fn new_world(&mut self, seed: i32) {
        self.world = World::new(seed);
        self.player = Player::spawn(&self.world);
        self.dirty.clear();
        self.r.mesh_all(&self.world);
    }

    /// textura RGBA (128x128) de una cara (0 arriba, 1 abajo, 2 lado), para los iconos
    pub fn texture(&self, block: u32, face: u32) -> Vec<u8> {
        self.r.icons[layer(block as u8, face as usize) as usize].clone()
    }

    /// resolución interna respecto al canvas (0.4 .. 1)
    pub fn set_scale(&mut self, s: f32) {
        self.r.scale = s.clamp(0.4, 1.0);
    }

    pub fn scale(&self) -> f32 {
        self.r.scale
    }

    /// antialiasing temporal (TAA) activado o no
    pub fn set_taa(&mut self, on: bool) {
        self.r.taa = on;
    }

    pub fn set_exposure(&mut self, e: f32) {
        self.r.exposure = e.clamp(0.1, 8.0);
    }

    /// "WebGPU" o "WebGL2", más el formato HDR
    pub fn info(&self) -> String {
        format!("{} · {}", self.r.backend, if self.r.settings.high { "alta" } else { "media" })
    }

    pub fn backend(&self) -> String {
        self.r.backend.clone()
    }

    /// [x, y, z, en_suelo, en_agua, apunta, tx, ty, tz, llamadas_de_dibujo]
    pub fn state(&self) -> Vec<f32> {
        let p = &self.player;
        let t = self.target.map(|t| t.0).unwrap_or([0; 3]);
        vec![
            p.p[0],
            p.p[1],
            p.p[2],
            p.ground as u8 as f32,
            p.inwater as u8 as f32,
            self.target.is_some() as u8 as f32,
            t[0] as f32,
            t[1] as f32,
            t[2] as f32,
            self.r.last_draws as f32,
        ]
    }

    pub fn get(&self, x: i32, y: i32, z: i32) -> u32 {
        self.world.get(x, y, z) as u32
    }

    pub fn set(&mut self, x: i32, y: i32, z: i32, b: u32) {
        self.edit([x, y, z], b as u8);
    }

    pub fn teleport(&mut self, x: f32, y: f32, z: f32, yaw: f32, pitch: f32) {
        self.player.p = [x, y, z];
        self.player.vy = 0.0;
        self.player.yaw = yaw;
        self.player.pitch = pitch;
        self.pick();
    }

    /// ¿choca el jugador si estuviera en (x, y, z)?
    pub fn collide(&self, x: f32, y: f32, z: f32) -> bool {
        Player::collide(&self.world, x, y, z)
    }
}

