// Shared headless Chrome / CDP pipe lifecycle for the app and Fetch-reader smoke tests.
import { spawn } from "node:child_process";

export function startChrome(chrome, profile, limit) {
  const browser = spawn(chrome, [
    "--headless", "--remote-debugging-pipe", `--user-data-dir=${profile}`, "--no-first-run",
    "--no-default-browser-check", "--no-sandbox", "--window-size=1400,900", "--use-angle=swiftshader",
    "--enable-unsafe-swiftshader", "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1", "about:blank",
  ], { stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"] });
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
      close(`Chrome process error: ${e.message}`);
      if (!browser.pid) ok();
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
      const timer = setTimeout(() => settle(id, new Error(`${method}: no answer within ${limit / 1000} s`)), limit);
      calls.set(id, { ok, fail, method, timer });
      browser.stdio[3].write(JSON.stringify({ id, method, params, sessionId }) + "\0");
    });

  const stop = async () => {
    try {
      await stopChrome(browser, exited);
    } finally {
      close("Chrome cleanup finished");
    }
  };
  // True once Chrome has stopped or its pipe broke: nothing more will answer.
  const isStopped = () => closed;
  return { browser, send, listeners, exited, stop, isStopped };
}

// A stuck or suspended browser must not defeat a smoke test's request deadline. Wait briefly
// after SIGTERM, then SIGKILL; even a child the OS will not reap cannot hold cleanup forever.
export async function stopChrome(browser, exited, deadline = 1000) {
  const wait = async () => {
    let timer;
    try {
      return await Promise.race([
        exited.then(() => true),
        new Promise(ok => { timer = setTimeout(() => ok(false), deadline); }),
      ]);
    } finally {
      clearTimeout(timer);
    }
  };
  try {
    if (!browser.pid || browser.exitCode !== null || browser.signalCode !== null) return;
    browser.kill();
    if (await wait()) return;
    browser.kill("SIGKILL");
    if (!await wait()) throw new Error("Chrome did not exit after SIGTERM and SIGKILL");
  } finally {
    browser.stdio[3].destroy();
    browser.stdio[4].destroy();
    browser.unref();
  }
}
