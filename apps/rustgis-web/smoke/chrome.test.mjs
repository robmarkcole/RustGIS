// Regression checks for refusing invalid options and bounding browser teardown.
// node --test apps/rustgis-web/smoke/chrome.test.mjs
import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { mkdtempSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { startChrome, stopChrome } from './chrome.mjs';

const runner = fileURLToPath(new URL('./ranges.mjs', import.meta.url));
for (const args of [['--chrome'], ['--chrome', ''], ['--chrome', '--dist', '/tmp'], ['--chrome', '   ']]) {
  test(`invalid option ${JSON.stringify(args)} creates no resources`, () => {
    const work = mkdtempSync(join(tmpdir(), 'rustgis-invalid-option-'));
    try {
      const result = spawnSync(process.execPath, [runner, ...args], {
        env: { ...process.env, TMPDIR: work, TMP: work, TEMP: work }, encoding: 'utf8', timeout: 5000,
      });
      assert.equal(result.error, undefined);
      assert.equal(result.status, 2);
      assert.match(result.stderr, /ranges: FAILED: --chrome needs a value/);
      assert.deepEqual(readdirSync(work), []);
    } finally {
      rmSync(work, { recursive: true, force: true });
    }
  });
}

test('absent --chrome keeps the CHROME environment fallback and cleans up', () => {
  const work = mkdtempSync(join(tmpdir(), 'rustgis-default-chrome-'));
  const missing = join(work, 'missing');
  try {
    const result = spawnSync(process.execPath, [runner], {
      env: { ...process.env, CHROME: missing, TMPDIR: work, TMP: work, TEMP: work },
      encoding: 'utf8', timeout: 5000,
    });
    assert.equal(result.error, undefined);
    assert.equal(result.status, 1);
    assert.ok(result.stderr.includes(missing));
    assert.deepEqual(readdirSync(work), []);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test('missing Chrome refuses the request and still cleans up', { timeout: 5000 }, async () => {
  const work = mkdtempSync(join(tmpdir(), 'rustgis-missing-chrome-'));
  const { send, stop } = startChrome(join(work, 'missing'), work, 1000);
  try {
    await assert.rejects(send('Browser.getVersion'), /Chrome process error/);
  } finally {
    await stop();
    rmSync(work, { recursive: true, force: true });
  }
});

test('a suspended child is killed rather than hanging cleanup', { skip: process.platform === 'win32' && 'SIGSTOP needs POSIX', timeout: 5000 }, async () => {
  const child = spawn(process.execPath, ['-e', 'process.kill(process.pid, "SIGSTOP"); setInterval(() => {}, 1000)'], {
    stdio: ['ignore', 'ignore', 'ignore', 'pipe', 'pipe'],
  });
  const exited = once(child, 'exit');
  try {
    await once(child, 'spawn');
    const deadline = Date.now() + 2000;
    // Wait for the OS's stopped state, rather than assume the child has handled SIGSTOP.
    for (;;) {
      await new Promise(ok => setTimeout(ok, 10)); // test-wait: polling the child's stopped state
      const state = spawnSync('ps', ['-o', 'state=', '-p', String(child.pid)], { encoding: 'utf8' });
      if (state.stdout.trim().startsWith('T')) break;
      assert.ok(Date.now() < deadline, 'child did not enter the stopped state');
    }
    await stopChrome(child, exited, 500);
    assert.equal(child.signalCode, 'SIGKILL');
  } finally {
    if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
    await exited;
  }
});

test('unreapable child reports a bounded failure and releases handles', { timeout: 2000 }, async () => {
  const signals = [];
  let destroyed = 0, unreferenced = 0;
  const child = {
    pid: 42, exitCode: null, signalCode: null,
    kill: signal => { signals.push(signal ?? 'SIGTERM'); return true; },
    stdio: [null, null, null, { destroy: () => destroyed++ }, { destroy: () => destroyed++ }],
    unref: () => unreferenced++,
  };
  await assert.rejects(stopChrome(child, new Promise(() => {}), 10), /did not exit after SIGTERM and SIGKILL/);
  assert.deepEqual(signals, ['SIGTERM', 'SIGKILL']);
  assert.equal(destroyed, 2);
  assert.equal(unreferenced, 1);
});
