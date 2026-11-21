import { spawn } from "node:child_process";
import { readFile } from "node:fs/promises";

const [url, profile] = process.argv.slice(2);
if (!url || !profile) {
  throw new Error("usage: contention-driver.mjs <lock-url> <chrome-profile>");
}
const chrome = process.env.GOOGLE_CHROME || "/usr/bin/google-chrome";
const browser = spawn(chrome, [
  "--headless=new",
  "--disable-dev-shm-usage",
  "--no-first-run",
  "--no-default-browser-check",
  `--user-data-dir=${profile}`,
  "--remote-debugging-port=0",
  "about:blank",
], { stdio: ["ignore", "pipe", "pipe"] });
let browserLog = "";
browser.stdout.on("data", (chunk) => { browserLog += chunk; });
browser.stderr.on("data", (chunk) => { browserLog += chunk; });

const sleep = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
let socket;
let nextId = 0;
const pending = new Map();

async function devtoolsPort() {
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) {
    try {
      const contents = await readFile(`${profile}/DevToolsActivePort`, "utf8");
      const [port, path] = contents.trim().split("\n");
      if (Number(port) > 0) {
        return { port: Number(port), endpoint: `ws://127.0.0.1:${port}${path}` };
      }
    } catch (error) {
      if (error.code !== "ENOENT") throw error;
    }
    if (browser.exitCode !== null) throw new Error(`Chrome exited early: ${browserLog}`);
    await sleep(100);
  }
  throw new Error(`Chrome DevTools port was not created: ${browserLog}`);
}

function connect(endpoint) {
  return new Promise((resolve, reject) => {
    socket = new WebSocket(endpoint);
    socket.addEventListener("open", () => resolve());
    socket.addEventListener("error", (event) => reject(new Error(`DevTools WebSocket error: ${event.message || "unknown"}`)));
    socket.addEventListener("message", (event) => {
      const message = JSON.parse(event.data);
      if (!message.id) return;
      const request = pending.get(message.id);
      if (!request) return;
      pending.delete(message.id);
      if (message.error) request.reject(new Error(JSON.stringify(message.error)));
      else request.resolve(message.result);
    });
  });
}

function call(method, params = {}, sessionId) {
  const id = ++nextId;
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    socket.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
  });
}

async function evaluate(sessionId, expression, awaitPromise = true) {
  const response = await call("Runtime.evaluate", {
    expression,
    returnByValue: true,
    awaitPromise,
  }, sessionId);
  if (response.exceptionDetails) throw new Error(JSON.stringify(response.exceptionDetails));
  return response.result.value;
}

async function waitReady(sessionId) {
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    const ready = await evaluate(
      sessionId,
      `document.title === "SANDBOX_LOCK_READY" && typeof window.probeLock === "function"`,
    );
    if (ready) return;
    await sleep(100);
  }
  throw new Error("lock page did not become ready");
}

let firstSession;
let secondSession;
let passed = false;
const details = {};

try {
  const devtools = await devtoolsPort();
  const targets = await (await fetch(`http://127.0.0.1:${devtools.port}/json/list`)).json();
  const firstPage = targets.find((target) => target.type === "page");
  if (!firstPage) throw new Error("no Chrome page target");
  await connect(devtools.endpoint);
  const secondTarget = await call("Target.createTarget", { url });
  ({ sessionId: firstSession } = await call("Target.attachToTarget", {
    targetId: firstPage.id,
    flatten: true,
  }));
  ({ sessionId: secondSession } = await call("Target.attachToTarget", {
    targetId: secondTarget.targetId,
    flatten: true,
  }));
  await call("Runtime.enable", {}, firstSession);
  await call("Runtime.enable", {}, secondSession);
  await call("Page.enable", {}, firstSession);
  await call("Page.navigate", { url }, firstSession);
  await waitReady(firstSession);
  await waitReady(secondSession);

  // Warm both wasm instances so the contention measurement is about the lock,
  // not module compilation.
  await evaluate(firstSession, "window.probeLock().then(() => true)");
  await evaluate(secondSession, "window.probeLock().then(() => true)");

  await evaluate(firstSession, "window.holdPromise = window.holdLock(1500); true", false);
  await sleep(250);
  const waitingStarted = Date.now();
  await evaluate(secondSession, "window.probeLock().then(() => true)");
  const waited = Date.now() - waitingStarted;
  await evaluate(firstSession, "window.holdPromise.then(() => true)");
  details.contended_wait_ms = waited;
  if (waited < 800) {
    throw new Error(`second context did not wait for the lock: ${waited}ms`);
  }

  await evaluate(firstSession, "window.holdPromise = window.holdLock(10000); true", false);
  await sleep(250);
  await evaluate(firstSession, "window.terminateLockWorker(); true");
  await sleep(50);
  const recoveryStarted = Date.now();
  const recovery = await evaluate(
    secondSession,
    `Promise.race([
      window.probeLock().then(() => "acquired"),
      new Promise((resolve) => setTimeout(() => resolve("timeout"), 3000)),
    ])`,
  );
  const recoveryMs = Date.now() - recoveryStarted;
  details.recovery_ms = recoveryMs;
  if (recovery !== "acquired") {
    throw new Error(`lock stayed held after worker termination: ${recovery}`);
  }
  passed = true;
  console.log(JSON.stringify({ passed, ...details }));
} catch (error) {
  console.error(error.stack || String(error));
  console.log(JSON.stringify({ passed: false, ...details, error: String(error) }));
  if (browserLog.trim()) console.error(browserLog.trim());
  process.exitCode = 1;
} finally {
  if (socket) socket.close();
  browser.kill("SIGTERM");
}
