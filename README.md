# Bloques GPU

Clon de Minecraft en **Rust** con gráficos realistas (al estilo de los *shader packs*) en la **tarjeta gráfica**, usando [wgpu](https://wgpu.rs). En el navegador usa **WebGPU**, y si no está disponible, **WebGL2**.

▶ **Jugar:** https://alexitous.github.io/bloques-gpu/

Es la tercera versión del proyecto: [bloques-asm](https://github.com/alexitous/bloques-asm) era ensamblador wasm escrito a mano y [bloques-rust](https://github.com/alexitous/bloques-rust) Rust con trazado de rayos en la CPU. Esta pinta con la GPU a la resolución real de la pantalla.

## Qué hace

- **Mundo** (`src/world.rs`): isla de 256×256×64 con océano, colinas, montañas, playas, árboles, hierba alta y flores. Física con gravedad, salto, auto‑salto y natación. Se rompen y ponen 9 tipos de bloque.
- **Texturas realistas** (`src/textures.rs`): 128×128 generadas por código con ruido fractal, Worley y patrones (hierba, tierra con piedrecitas, roca agrietada, corteza, anillos de madera, hojas, arena con ondas, tablones con veta y clavos, ladrillo con mortero). Cada una lleva normal map y rugosidad, y mipmaps.
- **Cielo físico** (`src/atmosphere.rs`): dispersión de Rayleigh y Mie integrada en la CPU. De ahí salen el color del cielo, el del sol, la luz ambiente y la niebla atmosférica.
- **Mallas** (`src/mesh.rs`): chunks de 16×16. El terreno natural (hierba, tierra, piedra, arena) es una **superficie suave** (*Surface Nets* sobre la ocupación suavizada de los bloques) con textura triplanar; cada vóxel sigue en su lado, así que lo plano coincide con la física. Las copas de los árboles también son suaves (capa de hojas recortada + núcleo), los troncos son prismas redondos y la orilla del agua sigue la forma del terreno. Lo construido (tablones, ladrillo, cristal) sigue siendo cubos. Cada vértice ocupa 12 bytes. Las plantas y las hojas se mueven con el viento, y el océano llega hasta el horizonte.
- **Render** (`src/render.rs` y los `.wgsl`), todo en HDR:
  - iluminación PBR: GGX, normal maps, reflejo del cielo y hojas a contraluz
  - sombras del sol en 2 cascadas, con PCF de Poisson rotado
  - agua con refracción real, absorción según la profundidad, espuma en la orilla, reflejos en pantalla (SSR), destellos del sol y cáusticas en el fondo
  - cristal con refracción y reflejos
  - nubes volumétricas de verdad (trazado de rayos con dispersión de la luz) que proyectan sombras en el suelo
  - niebla iluminada con haces de luz que pasan entre los árboles
  - oclusión ambiental en pantalla (SSAO) y relieve 3D en las texturas (parallax)
  - antialiasing temporal (TAA)
  - rayos de sol (god rays) y bloom
  - tonemapping ACES, gradación de color, FXAA y viñeta
  - resolución interna adaptativa según los fps
- **Interfaz con JS** (`src/game.rs`): `wasm-bindgen`. `web/main.js` solo lee los controles y dibuja la barra de bloques.

## Controles

- **PC:** clic para capturar el ratón, WASD para moverse, espacio para saltar, clic izquierdo rompe, clic derecho pone, 1‑9 o la rueda eligen bloque, N crea un mundo nuevo
- **Móvil:** joystick a la izquierda, arrastra en la derecha para mirar, ⛏ rompe, ▣ pone y ⤒ salta
- `?webgl` fuerza el modo WebGL2, `?low` o `?high` fijan la calidad, `?scale=0.75` la resolución interna, `?notaa` quita el TAA, `?exp=0.8` la exposición y `?rd=160` la distancia de visión

## Compilar y probar

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130   # o el binario de su GitHub
./build.sh                    # -> web/pkg
cargo test --release          # test nativo: mundo, física y mallas
npm i && node tools/shot.mjs  # prueba en Chromium headless (WebGPU y WebGL2) con capturas en shots/
```

GitHub Actions compila y publica la web en cada push.
