// Run the production Rust Fetch reader in Chrome. Build with:
// trunk build smoke/ranges.html --locked --example range-body --cargo-profile dev --dist /tmp/rustgis-ranges
// node smoke/ranges.mjs --dist /tmp/rustgis-ranges --chrome /path/to/chrome
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { readFileSync, mkdtempSync, rmSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { tmpdir } from 'node:os';
import { gzipSync } from 'node:zlib';
const args = process.argv.slice(2);
const opt = (name, fallback) => args.includes('--' + name) ? args[args.indexOf('--' + name) + 1] : fallback;
const dist = resolve(opt('dist', '../../../dist/ranges'));
const LIMIT_MS = 30000;
const work = mkdtempSync(join(tmpdir(), 'rustgis-ranges-'));
const server = createServer((req, res) => {
  if (req.url === '/gzip') {
    const compressed = gzipSync(Buffer.from('fits'));
    res.writeHead(200, {'Content-Encoding': 'gzip', 'Content-Length': compressed.length});
    res.end(compressed);
    return;
  }
  const file = new URL(req.url, 'http://localhost').pathname.slice(1) || 'index.html';
  if (!file.split('/').every(part => /^[\w.-]+$/.test(part) && part !== '..')) { res.writeHead(404).end(); return; }
  try {
    const bytes = readFileSync(join(dist, file));
    res.writeHead(200, {'Content-Type': file.endsWith('.wasm') ? 'application/wasm' : file.endsWith('.js') ? 'text/javascript' : 'text/html'});
    res.end(bytes);
  } catch { res.writeHead(404).end(); }
});
await new Promise(ok => server.listen(0, '127.0.0.1', ok));
const chrome = opt('chrome', process.env.CHROME || 'google-chrome');
const browser = spawn(chrome, [
  '--headless', '--remote-debugging-pipe', '--no-sandbox', '--no-first-run',
  `--user-data-dir=${work}`, 'about:blank',
], {stdio: ['ignore', 'ignore', 'ignore', 'pipe', 'pipe']});
// The DevTools protocol: JSON messages, each ended by a NUL byte, on file descriptors 3 and 4.
let next = 0, buffer = "";
const calls = new Map();
const listeners = new Set();
// Fails a request still waiting for its answer, so the run reaches its clean-up rather than hang.
const settle = (id, error) => {
  const call = calls.get(id);
  if (!call) return;
  calls.delete(id);
  clearTimeout(call.timer);
  call.fail(error);
};
// Once Chrome stops or its pipe breaks, nothing more will answer: every waiting request fails, and
// so does each new one.
let closed = false;
const close = (why) => {
  closed = true;
  for (const id of [...calls.keys()]) settle(id, new Error(why));
};
const exited = new Promise((ok) => {
  browser.on("error", (e) => {
    close(`could not start ${chrome}: ${e.message}`);
    ok();
  });
  browser.on("exit", (code, signal) => {
    close(`Chrome stopped (${signal ?? code}) before answering`);
    ok();
  });
});
for (const pipe of [browser.stdio[3], browser.stdio[4]]) pipe.on("error", (e) => close(`the pipe to Chrome failed: ${e.message}`));
// Decoded across reads: a read can end inside a character.
browser.stdio[4].setEncoding("utf8");
browser.stdio[4].on("data", (chunk) => {
  buffer += chunk;
  let end;
  while ((end = buffer.indexOf("\0")) >= 0) {
    const msg = JSON.parse(buffer.slice(0, end));
    buffer = buffer.slice(end + 1);
    if (msg.id !== undefined) {
      const call = calls.get(msg.id);
      if (!call) continue;
      calls.delete(msg.id);
      clearTimeout(call.timer);
      if (msg.error) call.fail(new Error(`${call.method}: ${msg.error.message}`));
      else call.ok(msg.result);
    } else for (const l of [...listeners]) l(msg);
  }
});
const send = (method, params = {}, sessionId) =>
  new Promise((ok, fail) => {
    if (closed) return fail(new Error(`${method}: Chrome has stopped`));
    const id = ++next;
    const timer = setTimeout(() => settle(id, new Error(`${method}: no answer within ${LIMIT_MS / 1000} s`)), LIMIT_MS);
    calls.set(id, { ok, fail, method, timer });
    browser.stdio[3].write(JSON.stringify({ id, method, params, sessionId }) + "\0");
  });

try {
  const {targetId} = await send('Target.createTarget', {url: 'about:blank'});
  const {sessionId} = await send('Target.attachToTarget', {targetId, flatten: true});
  await send('Page.enable', {}, sessionId);
  const exceptions = [];
  listeners.add(msg => {
    if (msg.method === 'Runtime.exceptionThrown') exceptions.push(msg.params.exceptionDetails.text);
  });
  await send('Runtime.enable', {}, sessionId);
  const loaded = new Promise((ok, fail) => {
    const timer = setTimeout(() => { listeners.delete(onLoad); fail(new Error('page load timed out')); }, LIMIT_MS);
    const onLoad = msg => {
      if (msg.method === 'Page.loadEventFired') { clearTimeout(timer); listeners.delete(onLoad); ok(); }
    };
    listeners.add(onLoad);
  });
  loaded.catch(() => {});
  await send('Page.navigate', {url: `http://127.0.0.1:${server.address().port}/index.html`}, sessionId);
  await loaded;
  const result = await send('Runtime.evaluate', {expression: `new Promise(resolve => {
    const check = () => {
      const text = document.body?.textContent || '';
      if (/^(PASSED|FAILED):/.test(text)) resolve(text);
      else requestAnimationFrame(check);
    }; check();
  })`, awaitPromise: true, returnByValue: true}, sessionId);
  const text = result.result.value;
  if (!text?.startsWith('PASSED:') || exceptions.length) throw new Error(JSON.stringify({text, exceptions}));
  console.log(text);
} catch (e) {
  console.error(`ranges: FAILED: ${e.message}`);
  process.exitCode = 1;
} finally {
  browser.kill();
  await exited;
  await new Promise(ok => server.close(ok));
  rmSync(work, {recursive: true, force: true});
}
