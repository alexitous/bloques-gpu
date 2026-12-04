// Prueba en Chromium headless (WebGPU por SwiftShader y WebGL2): juega con window.lab,
// comprueba la lógica y guarda capturas en shots/. Uso: node tools/shot.mjs [url]
import { chromium } from 'playwright-core';
import http from 'http';
import fs from 'fs';
import path from 'path';

const ROOT = path.resolve('web');
const REMOTE = process.argv.find((a) => a.startsWith('http'));
const OUT = path.resolve('shots');
fs.mkdirSync(OUT, { recursive: true });
const mime = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm' };
const srv = http.createServer((q, r) => {
  let f = path.join(ROOT, decodeURIComponent(q.url.split('?')[0]));
  if (f.endsWith(path.sep)) f = path.join(f, 'index.html');
  fs.readFile(f, (e, d) => {
    if (e) { r.writeHead(404); r.end(); return; }
    r.writeHead(200, { 'Content-Type': mime[path.extname(f)] || 'application/octet-stream' }); r.end(d);
  });
}).listen(8790);
const URL0 = REMOTE || 'http://localhost:8790/';

const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM || '/root/.hermes/tools/chromium-1248/chrome-linux64/chrome',
  args: process.env.GL_ONLY ? ['--no-sandbox', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'] : ['--no-sandbox', '--enable-unsafe-webgpu', '--enable-features=Vulkan,SkiaGraphite', '--use-vulkan=swiftshader', '--use-angle=vulkan', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
});
const errors = [];
let failed = 0;
const check = (name, ok, extra = '') => { console.log(`${ok ? 'OK  ' : 'FAIL'} ${name} ${extra}`); if (!ok) failed++; };

async function open(viewport, extra = '') {
  const page = await browser.newPage({ viewport, deviceScaleFactor: 1 });
  page.on('console', (m) => { if (m.type() === 'error' || m.type() === 'warning') errors.push(`[${m.type()}] ${m.text()}`); });
  page.on('pageerror', (e) => errors.push(String(e)));
  await page.goto(`${URL0}?capture&seed=777${extra}`, { waitUntil: 'load' });
  await page.waitForFunction('window.lab && window.lab.ready', null, { timeout: 120000 });
  return page;
}
const shot = async (page, name) => { await page.evaluate(() => lab.settle(4)); return page.screenshot({ path: path.join(OUT, name + '.png'), timeout: 120000 }); };
const ev = (page, fn, arg) => page.evaluate(fn, arg);

for (const mode of process.env.MODES ? process.env.MODES.split(',') : ['webgpu', 'webgl']) {
  console.log(`--- ${mode}`);
  const page = await open({ width: 960, height: 540 }, (mode === 'webgl' ? '&webgl' : '') + '&scale=1');
  let s = await ev(page, () => lab.step(60));
  check('backend', mode === 'webgl' ? s.backend === 'WebGL2' : true, s.backend);
  check('arranca y cae al suelo', s.ground === 1, JSON.stringify(s.p.map((n) => +n.toFixed(2))));
  check('dibuja chunks', s.draws > 10, `${s.draws} llamadas`);
  await shot(page, `${mode}_0_inicio`);
  if (mode !== 'webgl') {
    const p0 = s.p;
    s = await ev(page, () => lab.step(60, { mz: 1 }));
    check('camina', Math.hypot(s.p[0] - p0[0], s.p[2] - p0[2]) > 2);
    s = await ev(page, () => { lab.step(30); lab.look(0, 300); return lab.step(2); });
    check('apunta a un bloque', s.tgt === 1, JSON.stringify(s.t));
    const t1 = s.t;
    const before = await ev(page, (t) => lab.game.get(...t), t1);
    await ev(page, () => lab.step(1, { act: 1 }));
    const after = await ev(page, (t) => lab.game.get(...t), t1);
    check('rompe', before !== 0 && after === 0, `${before} -> ${after}`);
    await ev(page, () => { lab.sel(8); lab.step(2); });
    const cnt = () => ev(page, () => { const [px, , pz] = lab.state().p.map(Math.floor); let n = 0; for (let x = px - 6; x <= px + 6; x++) for (let z = pz - 6; z <= pz + 6; z++) for (let y = 0; y < 64; y++) if (lab.game.get(x, y, z) === 8) n++; return n; });
    const n0 = await cnt();
    await ev(page, () => lab.step(1, { act: 2 }));
    check('pone ladrillo', (await cnt()) === n0 + 1);
    // muro con todos los bloques
    await ev(page, () => {
      const [x, y, z] = lab.state().p.map(Math.floor);
      for (let dx = -1; dx < 8; dx++) for (let dz = -5; dz < 6; dz++) for (let dy = 0; dy < 10; dy++) lab.game.set(x + dx, y + dy, z + dz, 0);
      for (let dx = -1; dx < 8; dx++) for (let dz = -5; dz < 6; dz++) lab.game.set(x + dx, y - 1, z + dz, 1);
      for (let i = 0; i < 5; i++) for (let b = 1; b <= 9; b++) lab.game.set(x + 6, y + i, z + b - 5, b);
      lab.game.set(x + 3, y, z - 3, 12); lab.game.set(x + 3, y, z + 3, 13); lab.game.set(x + 2, y, z, 11);
      lab.game.teleport(x + 0.5, y, z + 0.5, Math.PI / 2, 0.15);
      lab.step(2);
    });
    await shot(page, `${mode}_1_bloques`);
    await ev(page, () => { lab.game.teleport(60, 58, 60, 0.8, -0.45); lab.step(2); });
    await shot(page, `${mode}_2_panoramica`);
    await ev(page, () => {
      let z; for (z = 60; z > 0; z--) if (lab.game.get(128, 20, z) === 10) break;
      let y = 63; while (y > 0 && !lab.game.collide(128.5, y - 1, z + 4.5)) y--;
      lab.game.teleport(128.5, y + 1.5, z + 4.5, Math.PI, -0.22); lab.step(2);
    });
    await shot(page, `${mode}_3_costa`);
    await ev(page, () => { lab.game.teleport(128.5, 23, 3, 0.4, -0.3); lab.step(2); });
    await shot(page, `${mode}_4_agua`);
    // rendimiento (SwiftShader: render por CPU, solo orientativo)
    const ms = await ev(page, () => { const t = performance.now(); lab.step(10); return (performance.now() - t) / 10; });
    console.log(`     ${ms.toFixed(0)} ms/fotograma con SwiftShader (CPU)`);
  }
  await page.close();
}
const real = errors.filter((e) => !/powerPreference|GPU stall|swiftshader|Automatic fallback/i.test(e));
check('sin errores', real.length === 0, real.slice(0, 5).join(' | '));
await browser.close(); srv.close();
process.exit(failed ? 1 : 0);
