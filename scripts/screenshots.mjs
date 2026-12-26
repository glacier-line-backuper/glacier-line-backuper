// Takes the screenshots of the README and the website from the demo build.
//
//   cd web && npm run build:demo && cd ..
//   CHROME="/path/to/chrome" node scripts/screenshots.mjs
//
// Needs Node 22 or later and any Chromium-based browser. The demo build is served from a
// local port for the time it takes; nothing leaves this computer.

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const DEMO = path.join(ROOT, 'web', 'dist-demo');
const OUT = path.join(ROOT, 'docs', 'screenshots');
const CHROME = process.env.CHROME;
if (!CHROME) throw new Error('Set CHROME to the path of a Chromium-based browser.');
if (!fs.existsSync(path.join(DEMO, 'index.html'))) {
  throw new Error('Build the demo first: cd web && npm run build:demo');
}

const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml', '.png': 'image/png', '.json': 'application/json', '.webmanifest': 'application/manifest+json', '.ico': 'image/x-icon' };
const server = http.createServer((req, res) => {
  const name = decodeURIComponent(new URL(req.url, 'http://x').pathname).replace(/^\/+/, '') || 'index.html';
  const file = path.join(DEMO, name);
  if (!file.startsWith(DEMO) || !fs.existsSync(file) || fs.statSync(file).isDirectory()) {
    res.writeHead(404).end();
    return;
  }
  res.writeHead(200, { 'content-type': TYPES[path.extname(file)] ?? 'application/octet-stream' });
  fs.createReadStream(file).pipe(res);
});
await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
const base = `http://127.0.0.1:${server.address().port}/`;

const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'glb-shots-'));
const chrome = spawn(CHROME, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${profile}`, '--hide-scrollbars', '--no-first-run', 'about:blank'], { stdio: ['ignore', 'ignore', 'pipe'] });
const wsUrl = await new Promise((resolve, reject) => {
  let seen = '';
  chrome.stderr.on('data', (chunk) => {
    seen += chunk;
    const found = seen.match(/DevTools listening on (ws:\/\/\S+)/);
    if (found) resolve(found[1]);
  });
  chrome.on('exit', () => reject(new Error(`The browser exited early:\n${seen}`)));
});
const port = new URL(wsUrl).port;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function openPage() {
  const target = await (await fetch(`http://127.0.0.1:${port}/json/new?about:blank`, { method: 'PUT' })).json();
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve) => (ws.onopen = resolve));
  let next = 0;
  const waiting = new Map();
  ws.onmessage = (event) => {
    const message = JSON.parse(event.data);
    const done = waiting.get(message.id);
    if (!done) return;
    waiting.delete(message.id);
    if (message.error) done.reject(new Error(message.error.message));
    else done.resolve(message.result);
  };
  const send = (method, params = {}) =>
    new Promise((resolve, reject) => {
      const id = ++next;
      waiting.set(id, { resolve, reject });
      ws.send(JSON.stringify({ id, method, params }));
    });
  const run = async (expression) => {
    const { result, exceptionDetails } = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  };
  return { send, run, close: () => ws.close() };
}

/** Click the first button, tab or list entry whose text contains `text`. */
const click = (text) => `(() => {
  const wanted = ${JSON.stringify(text)};
  const hit = [...document.querySelectorAll('button, [role=button], a, summary')]
    .find((el) => el.textContent.replace(/\\s+/g, ' ').includes(wanted));
  if (!hit) throw new Error('Nothing to click says: ' + wanted);
  hit.scrollIntoView({ block: 'center' });
  hit.click();
})()`;

async function shoot(name, { lang, width = 1280, height = 800, mobile = false, theme = 'dark', steps = [] }) {
  const page = await openPage();
  await page.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 2, mobile });
  await page.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: theme }] });
  await page.send('Page.enable');
  // The first load only stores what makes the second one show the app as a returning visitor.
  await page.send('Page.navigate', { url: `${base}?lang=${lang}` });
  await sleep(900);
  await page.run(`localStorage.setItem('glb.onboarded', '1'); localStorage.setItem('glb.theme', ${JSON.stringify(theme)});`);
  await page.send('Page.navigate', { url: `${base}?lang=${lang}` });
  await sleep(1200);
  for (const step of steps) {
    await page.run(typeof step === 'string' ? click(step) : step.run);
    await sleep(step.wait ?? 700);
  }
  // Pictures below the fold are loaded lazily; a screenshot should not catch them half-way.
  await page.run(`(async () => {
    const images = [...document.querySelectorAll('img')];
    images.forEach((img) => (img.loading = 'eager'));
    await Promise.all(images.map((img) => (img.complete ? null : new Promise((done) => {
      img.onload = img.onerror = done;
      setTimeout(done, 3000);
    }))));
    document.querySelectorAll('.chat-messages-scroll').forEach((el) => (el.scrollTop = el.scrollHeight));
  })()`);
  await sleep(400);
  const { data } = await page.send('Page.captureScreenshot', { format: 'png' });
  fs.writeFileSync(path.join(OUT, `${name}.png`), Buffer.from(data, 'base64'));
  console.log(`${name}.png`);
  page.close();
}

const type = (selector, value) => ({
  run: `(() => {
    const input = document.querySelector(${JSON.stringify(selector)});
    if (!input) throw new Error('No field: ' + ${JSON.stringify(selector)});
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, ${JSON.stringify(value)});
    input.dispatchEvent(new Event('input', { bubbles: true }));
  })()`,
  wait: 900,
});
const scrollTo = (text) => ({
  run: `(() => {
    const hit = [...document.querySelectorAll('h1, h2, h3, .card-title, .archive-remote-title')]
      .find((el) => el.textContent.includes(${JSON.stringify(text)}));
    if (!hit) throw new Error('No heading says: ' + ${JSON.stringify(text)});
    hit.scrollIntoView({ block: 'start' });
  })()`,
  wait: 500,
});

const WORDS = {
  'zh-TW': { chats: '聊天室', family: '家族群組', media: '媒體檔案', search: '搜尋', settings: '設定', cold: '冷儲存', query: '照片' },
  en: { chats: 'Chats', family: 'Family', media: 'Media', search: 'Search', settings: 'Settings', cold: 'Cold storage', query: 'photos' },
};

fs.mkdirSync(OUT, { recursive: true });
try {
  for (const [lang, w] of Object.entries(WORDS)) {
    const tag = lang === 'zh-TW' ? 'zh' : lang;
    await shoot(`overview-${tag}`, { lang });
    await shoot(`chat-${tag}`, { lang, steps: [w.chats, w.family] });
    await shoot(`media-${tag}`, { lang, steps: [w.media] });
    await shoot(`search-${tag}`, { lang, steps: [w.search, type('main input', w.query), { run: `document.querySelector('main input').form?.requestSubmit(); [...document.querySelectorAll('main button')].find((b) => b.classList.contains('btn-primary'))?.click();`, wait: 900 }] });
    await shoot(`cold-storage-${tag}`, { lang, steps: [w.settings, scrollTo(w.cold)] });
    await shoot(`chat-light-${tag}`, { lang, theme: 'light', steps: [w.chats, w.family] });
    await shoot(`mobile-${tag}`, { lang, width: 390, height: 844, mobile: true, steps: [w.chats, w.family] });
  }
} finally {
  chrome.kill();
  server.close();
  await sleep(300);
  fs.rmSync(profile, { recursive: true, force: true });
}
