import { spawn } from "node:child_process";
import { readFile } from "node:fs/promises";

const [url, profile] = process.argv.slice(2);
if (!url || !profile) {
  throw new Error("usage: browser-driver.mjs <url> <chrome-profile>");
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
let pageSession;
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
      if (message.method === "Target.attachedToTarget" && message.sessionId) {
        const session = message.sessionId;
        call("Runtime.enable", {}, session)
          .then(() => call("Debugger.enable", {}, session))
          .then(() => call("Debugger.setPauseOnExceptions", { state: "all" }, session))
          .catch((error) => console.error(error));
      }
      if (message.method === "Runtime.consoleAPICalled" || message.method === "Runtime.exceptionThrown") {
        console.error(JSON.stringify(message));
      }
      if (message.method === "Debugger.paused") {
        console.error(JSON.stringify(message));
        call("Debugger.resume", {}, message.sessionId).catch((error) => console.error(error));
      }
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

async function evaluate(expression) {
  const response = await call("Runtime.evaluate", {
    expression,
    returnByValue: true,
    awaitPromise: true,
  }, pageSession);
  if (response.exceptionDetails) throw new Error(JSON.stringify(response.exceptionDetails));
  return response.result.value;
}

try {
  const devtools = await devtoolsPort();
  const targets = await (await fetch(`http://127.0.0.1:${devtools.port}/json/list`)).json();
  const page = targets.find((target) => target.type === "page");
  if (!page) throw new Error("no Chrome page target");
  await connect(devtools.endpoint);
  await call("Target.setAutoAttach", { autoAttach: true, waitForDebuggerOnStart: false, flatten: true });
  ({ sessionId: pageSession } = await call("Target.attachToTarget", { targetId: page.id, flatten: true }));
  await call("Runtime.enable", {}, pageSession);
  await call("Page.enable", {}, pageSession);
  const quota = Number(process.env.SANDBOX_API_QUOTA_BYTES || 0);
  if (quota > 0) {
    await call("Storage.overrideQuotaForOrigin", {
      origin: new URL(url).origin,
      quotaSize: quota,
    }, pageSession);
  }
  await call("Page.navigate", { url }, pageSession);

  const deadline = Date.now() + 45_000;
  let state;
  while (Date.now() < deadline) {
    state = await evaluate(`({
      title: document.title,
      result: document.querySelector('#result')?.textContent || ''
    })`);
    if (state?.title === "SANDBOX_API_DONE_PASS" || state?.title === "SANDBOX_API_DONE_FAIL") break;
    await sleep(250);
  }
  console.log(JSON.stringify(state));
  if (browserLog.trim()) console.error(browserLog.trim());
  if (state?.title !== "SANDBOX_API_DONE_PASS") process.exitCode = 1;
} catch (error) {
  console.error(error.stack || String(error));
  if (browserLog.trim()) console.error(browserLog.trim());
  process.exitCode = 1;
} finally {
  if (socket) socket.close();
  browser.kill("SIGTERM");
}
