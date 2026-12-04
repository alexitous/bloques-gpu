//! Bloques GPU: clon de Minecraft en Rust con render en la tarjeta gráfica
//! (wgpu sobre WebGPU o WebGL2). El JS solo lee los controles y llama a
//! `Game::frame` en cada fotograma.

pub mod atmosphere;
pub mod mesh;
pub mod textures;
pub mod world;
#[cfg(target_arch = "wasm32")]
mod render;
#[cfg(target_arch = "wasm32")]
mod game;

#[cfg(test)]
mod tests {
    use super::world::*;

    #[test]
    fn mundo_y_mallas() {
        let w = World::new(777);
        let mut p = Player::spawn(&w);
        for _ in 0..60 {
            p.update(&w, 1.0 / 30.0, 0.0, 0.0, false);
        }
        assert!(p.ground, "acaba en el suelo");
        let mut total = 0;
        for cz in 0..16 {
            for cx in 0..16 {
                let (s, _) = crate::mesh::build_chunk(&w, cx, cz);
                total += s.len() / 4;
            }
        }
        assert!(total > 50_000 && total < 1_500_000, "caras: {total}");
        println!("caras visibles: {total}");
    }
}
