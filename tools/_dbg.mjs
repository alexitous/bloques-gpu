import { chromium } from 'playwright-core';
import http from 'http'; import fs from 'fs'; import path from 'path';
const ROOT = path.resolve('web');
const mime = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm' };
const srv = http.createServer((q, r) => { let f = path.join(ROOT, q.url.split('?')[0]); if (f.endsWith('/')) f += 'index.html';
  fs.readFile(f, (e, d) => { if (e) { r.writeHead(404); r.end(); return; } r.writeHead(200, { 'Content-Type': mime[path.extname(f)] || 'x' }); r.end(d); }); }).listen(8791);
const b = await chromium.launch({ headless: !process.env.HEADED, executablePath: '/root/.hermes/tools/chromium-1248/chrome-linux64/chrome',
  args: process.env.GL_ONLY ? ['--no-sandbox', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'] : ['--no-sandbox', '--enable-unsafe-webgpu', '--enable-features=Vulkan,SkiaGraphite', '--use-vulkan=swiftshader', '--use-angle=vulkan', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'] });
const p = await b.newPage({ viewport: { width: 640, height: 360 } });
p.on('console', (m) => console.log('[' + m.type() + ']', m.text().slice(0, 400)));
p.on('pageerror', (e) => console.log('PAGEERROR', String(e).slice(0, 400)));
await p.goto('http://localhost:8791/?capture&seed=777' + (process.argv[2] || ''));
try { await p.waitForFunction('window.lab', null, { timeout: 40000 }); console.log(await p.evaluate(() => JSON.stringify(lab.step(5))));
  console.log('pixeles', await p.evaluate(() => { lab.step(1); const c = document.getElementById('c'); const o = document.createElement('canvas'); o.width = c.width; o.height = c.height; const g = o.getContext('2d'); g.drawImage(c, 0, 0); const px = (x, y) => Array.from(g.getImageData(x, y, 1, 1).data).join(','); return [px(10, 10), px(c.width / 2, c.height / 2), px(c.width / 2, c.height - 60)].join(' | '); })); } catch (e) { console.log('TIMEOUT'); }
await new Promise(r => setTimeout(r, 1500));
await p.screenshot({ path: 'shots/dbg.png' });
await b.close(); srv.close();
