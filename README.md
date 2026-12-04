# Bloques GPU

Clon de Minecraft en **Rust** con render en la **tarjeta gráfica**, usando [wgpu](https://wgpu.rs). En el navegador usa **WebGPU**, y si no está disponible, **WebGL2**.

▶ **Jugar:** https://alexitous.github.io/bloques-gpu/

Es la tercera versión del proyecto: [bloques-asm](https://github.com/alexitous/bloques-asm) era ensamblador wasm escrito a mano y [bloques-rust](https://github.com/alexitous/bloques-rust) Rust con trazado de rayos en la CPU. Esta pinta con la GPU a la resolución real de la pantalla.

## Qué hace

- **Mundo** (`src/world.rs`): isla de 256×256×64 con océano, colinas, montañas, playas, árboles, hierba alta y flores. Física con gravedad, salto, auto‑salto y natación. Se rompen y ponen 9 tipos de bloque.
- **Mallas** (`src/mesh.rs`): chunks de 16×16 en los que solo se generan las caras visibles. Llevan oclusión ambiental por vértice (la "iluminación suave" de Minecraft) y cada vértice ocupa 8 bytes. Las plantas son quads cruzados que se mueven con el viento, y el océano hasta el horizonte es un anillo de quads gigantes.
- **Render** (`src/render.rs`, `src/shader.wgsl`):
  - sombras del sol con shadow map de 2048² y filtrado PCF
  - texturas 16×16 generadas por código, con mipmaps
  - antialiasing MSAA 4×
  - agua transparente con olas, fresnel, reflejo del cielo y destellos del sol
  - cielo con sol, halo y nubes cúbicas que se mueven, y niebla
  - descarte de chunks fuera de la cámara (frustum culling)
- **Interfaz con JS** (`src/game.rs`): `wasm-bindgen`. `web/main.js` solo lee el teclado, el ratón o la pantalla táctil, llama a `game.frame()` y dibuja la barra de bloques.

## Controles

- **PC:** clic para capturar el ratón, WASD para moverse, espacio para saltar, clic izquierdo rompe, clic derecho pone, 1‑9 o la rueda eligen bloque, N crea un mundo nuevo
- **Móvil:** joystick a la izquierda, arrastra en la derecha para mirar, ⛏ rompe, ▣ pone y ⤒ salta
- `?webgl` fuerza el modo WebGL2, `?rd=80` cambia la distancia de visión y `?scale=0.75` la resolución

## Compilar y probar

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130   # o el binario de su GitHub
./build.sh                    # -> web/pkg
cargo test --release          # test nativo: mundo, física y mallas
npm i && node tools/shot.mjs  # prueba en Chromium headless (WebGPU y WebGL2) con capturas en shots/
```

GitHub Actions compila y publica la web en cada push.
