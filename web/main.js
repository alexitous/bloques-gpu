// Anfitrión: carga el módulo de Rust (wasm-bindgen), lee los controles y
// llama a game.frame() en cada fotograma. El mundo, la física y el render en
// la GPU están en src/*.rs.
import init, { Game } from './pkg/bloques_gpu.js';

const qs = new URLSearchParams(location.search);
const mobile = matchMedia('(pointer: coarse)').matches || qs.has('touch');
if (mobile) document.body.classList.add('mobile');
const capture = qs.has('capture');

const cvs = document.getElementById('c');
const hud = document.getElementById('hud');
const help = document.getElementById('help');
const loadEl = document.getElementById('load');

// --- resolución: píxeles reales de la pantalla (limitado), se ajusta si va lento
let scale = Math.min(devicePixelRatio || 1, mobile ? 1.5 : 2) * (+qs.get('scale') || 1);
function canvasSize() {
  return [Math.max(1, Math.round(innerWidth * scale)), Math.max(1, Math.round(innerHeight * scale))];
}
[cvs.width, cvs.height] = canvasSize();

// ?webgl fuerza el modo de compatibilidad (oculta WebGPU)
if (qs.has('webgl')) delete Navigator.prototype.gpu;

await init();
let seed = +qs.get('seed') || (Math.random() * 1e9) | 0;
let game;
try {
  game = await Game.create(cvs, seed);
} catch (e) {
  const err = document.getElementById('err');
  err.style.display = 'flex';
  err.textContent = 'Tu navegador no tiene WebGPU ni WebGL2 disponible: ' + e;
  throw e;
}
const backend = game.backend();
loadEl.textContent = `Render en la GPU con ${backend}`;
if (mobile) game.set_render_distance(+qs.get('rd') || 80);
else if (qs.get('rd')) game.set_render_distance(+qs.get('rd'));

function fit() {
  const [w, h] = canvasSize();
  cvs.width = w; cvs.height = h;
  game.resize(w, h);
}
addEventListener('resize', fit);

// --- barra de bloques con iconos 3D hechos con las texturas de Rust
const NAMES = ['Hierba', 'Tierra', 'Piedra', 'Tronco', 'Hojas', 'Arena', 'Tablas', 'Ladrillo', 'Cristal'];
let sel = 1;
const bar = document.getElementById('bar');
const texCanvas = (b, f) => {
  const c = document.createElement('canvas'); c.width = c.height = 16;
  c.getContext('2d').putImageData(new ImageData(new Uint8ClampedArray(game.texture(b, f)), 16, 16), 0, 0);
  return c;
};
function icon(b) {
  const c = document.createElement('canvas'); c.width = c.height = 36;
  const g = c.getContext('2d'); g.imageSmoothingEnabled = false;
  const top = texCanvas(b, 0), side = texCanvas(b, 2);
  g.setTransform(1, 0.5, -1, 0.5, 18, 2); g.drawImage(top, 0, 0);
  g.setTransform(1, 0.5, 0, 1, 2, 10); g.drawImage(side, 0, 0); g.fillStyle = 'rgba(0,0,0,.22)'; g.fillRect(0, 0, 16, 16);
  g.setTransform(1, -0.5, 0, 1, 18, 18); g.drawImage(side, 0, 0); g.fillStyle = 'rgba(0,0,0,.4)'; g.fillRect(0, 0, 16, 16);
  return c;
}
NAMES.forEach((name, i) => {
  const d = document.createElement('div');
  d.title = name;
  d.appendChild(icon(i + 1));
  d.insertAdjacentHTML('beforeend', `<span>${i + 1}</span>`);
  d.addEventListener('pointerdown', (e) => { e.stopPropagation(); setSel(i + 1); });
  bar.appendChild(d);
});
const nameEl = document.getElementById('name');
let nameT;
function setSel(n) {
  sel = ((n - 1 + 9) % 9) + 1;
  [...bar.children].forEach((d, i) => d.classList.toggle('on', i + 1 === sel));
  nameEl.textContent = NAMES[sel - 1]; nameEl.style.opacity = 1;
  clearTimeout(nameT); nameT = setTimeout(() => { nameEl.style.opacity = 0; }, 1200);
}
setSel(1);

// --- entrada
const keys = new Set();
let ldx = 0, ldy = 0, act = 0, jumpBtn = false, joy = [0, 0];
addEventListener('keydown', (e) => {
  keys.add(e.code);
  if (e.code.startsWith('Digit')) { const n = +e.code.slice(5); if (n >= 1 && n <= 9) setSel(n); }
  if (e.code === 'KeyN') newWorld();
});
addEventListener('keyup', (e) => keys.delete(e.code));
addEventListener('blur', () => keys.clear());

if (!mobile) {
  help.addEventListener('click', () => cvs.requestPointerLock());
  cvs.addEventListener('click', () => { if (document.pointerLockElement !== cvs) cvs.requestPointerLock(); });
  document.addEventListener('pointerlockchange', () => { help.style.display = document.pointerLockElement === cvs ? 'none' : 'flex'; });
  addEventListener('mousemove', (e) => { if (document.pointerLockElement === cvs) { ldx += e.movementX; ldy += e.movementY; } });
  cvs.addEventListener('mousedown', (e) => { if (document.pointerLockElement === cvs) act = e.button === 2 ? 2 : e.button === 0 ? 1 : act; });
  cvs.addEventListener('contextmenu', (e) => e.preventDefault());
  addEventListener('wheel', (e) => setSel(sel + Math.sign(e.deltaY)));
} else {
  help.addEventListener('pointerdown', () => { help.style.display = 'none'; document.documentElement.requestFullscreen?.().catch(() => {}); });
  const stick = document.getElementById('stick'), knob = document.getElementById('knob');
  let stickId = null, lookId = null, lx = 0, ly = 0;
  const center = () => { const r = stick.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; };
  const moveStick = (t) => {
    const [cx, cy] = center();
    let dx = t.clientX - cx, dy = t.clientY - cy;
    const m = Math.hypot(dx, dy), R = 50;
    if (m > R) { dx *= R / m; dy *= R / m; }
    knob.style.transform = `translate(${dx}px,${dy}px)`;
    joy = [dx / R, -dy / R];
  };
  addEventListener('touchstart', (e) => {
    for (const t of e.changedTouches) {
      if (t.target.closest('.btn, #bar, #new')) continue;
      if (t.clientX < innerWidth * 0.4 && stickId === null) { stickId = t.identifier; moveStick(t); }
      else if (lookId === null) { lookId = t.identifier; lx = t.clientX; ly = t.clientY; }
    }
  }, { passive: false });
  addEventListener('touchmove', (e) => {
    e.preventDefault();
    for (const t of e.changedTouches) {
      if (t.identifier === stickId) moveStick(t);
      if (t.identifier === lookId) { ldx += (t.clientX - lx) * 1.3; ldy += (t.clientY - ly) * 1.3; lx = t.clientX; ly = t.clientY; }
    }
  }, { passive: false });
  const end = (e) => {
    for (const t of e.changedTouches) {
      if (t.identifier === stickId) { stickId = null; joy = [0, 0]; knob.style.transform = ''; }
      if (t.identifier === lookId) lookId = null;
    }
  };
  addEventListener('touchend', end); addEventListener('touchcancel', end);
  const hold = (id, fn) => {
    const el = document.getElementById(id); let iv;
    el.addEventListener('pointerdown', (e) => { e.stopPropagation(); fn(true); iv = setInterval(() => fn(true, true), 280); });
    const up = () => { clearInterval(iv); fn(false); };
    el.addEventListener('pointerup', up); el.addEventListener('pointercancel', up); el.addEventListener('pointerleave', up);
  };
  hold('bJump', (d) => { jumpBtn = d; });
  hold('bBreak', (d) => { if (d) act = 1; });
  hold('bPlace', (d, rep) => { if (d && !rep) act = 2; });
}

function newWorld() { seed = (Math.random() * 1e9) | 0; game.new_world(seed); }
document.getElementById('new').addEventListener('click', (e) => { e.stopPropagation(); newWorld(); });

function input() {
  const k = (...c) => c.some((x) => keys.has(x));
  let mx = (k('KeyD', 'ArrowRight') ? 1 : 0) - (k('KeyA', 'ArrowLeft') ? 1 : 0) + joy[0];
  let mz = (k('KeyW', 'ArrowUp') ? 1 : 0) - (k('KeyS', 'ArrowDown') ? 1 : 0) + joy[1];
  const m = Math.hypot(mx, mz); if (m > 1) { mx /= m; mz /= m; }
  return [mx, mz, k('Space') || jumpBtn];
}

// --- bucle
let last = performance.now(), fpsT = 0, fpsN = 0, fps = 0, slow = 0, frames = 0;
function step(dt, inp, a) {
  game.frame(dt, inp[0], inp[1], inp[2], ldx, ldy, a, sel);
  ldx = ldy = 0; frames++;
}
function tick(now) {
  const dt = (now - last) / 1000; last = now;
  step(dt, input(), act); act = 0;
  fpsN++; fpsT += dt;
  if (fpsT > 1) {
    fps = Math.round(fpsN / fpsT); fpsN = 0; fpsT = 0;
    // si va lento, bajar la resolución (hasta la mitad)
    if (fps < 40 && scale > 0.5 * (devicePixelRatio || 1) && ++slow >= 2) { scale *= 0.8; fit(); slow = 0; } else if (fps >= 40) slow = 0;
  }
  const s = game.state();
  hud.textContent = `${fps} fps · ${cvs.width}×${cvs.height} · ${backend} · x${s[0].toFixed(0)} y${s[1].toFixed(0)} z${s[2].toFixed(0)}`;
  requestAnimationFrame(tick);
}

// API para pruebas automáticas (?capture: sin bucle, se avanza a mano)
window.lab = {
  game,
  step(n = 1, inp = {}) {
    for (let i = 0; i < n; i++) step(1 / 30, [inp.mx || 0, inp.mz || 0, !!inp.jump], i === 0 ? (inp.act || 0) : 0);
    return this.state();
  },
  look(dx, dy) { ldx += dx; ldy += dy; },
  sel: setSel,
  state() {
    const s = game.state();
    return { p: [s[0], s[1], s[2]], ground: s[3], water: s[4], tgt: s[5], t: [s[6], s[7], s[8]], draws: s[9],
      W: cvs.width, H: cvs.height, backend, fps, frames };
  },
  ready: true,
};
if (capture) help.style.display = 'none';
else requestAnimationFrame(tick);
