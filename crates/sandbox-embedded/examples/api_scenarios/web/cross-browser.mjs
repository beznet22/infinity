import { chromium, firefox, webkit } from "playwright";

const [base] = process.argv.slice(2);
if (!base) {
  throw new Error("usage: cross-browser.mjs <web-base-url>");
}
const origin = new URL(base).origin;

function successful(message) {
  return (
    message?.ok === true &&
    Array.isArray(message.report?.results) &&
    message.report.results.every((scenario) => scenario.passed === true)
  );
}

async function runScenarios(browser, label) {
  const context = await browser.newContext();
  const page = await context.newPage();
  try {
    await page.goto(`${base}lock.html`);
    const hasOpfs = await page.evaluate(
      () => typeof navigator.storage?.getDirectory === "function",
    );
    await page.goto(`${base}index.html${hasOpfs ? "" : "?mode=core"}`);
    await page.waitForFunction(
      () =>
        document.title === "SANDBOX_API_DONE_PASS" ||
        document.title === "SANDBOX_API_DONE_FAIL",
      null,
      { timeout: 90_000 },
    );
    const title = await page.title();
    const result = await page.locator("#result").textContent();
    if (title !== "SANDBOX_API_DONE_PASS") {
      throw new Error(`${label} scenarios failed: ${result}`);
    }
    const parsed = JSON.parse(result);
    if (hasOpfs) {
      if (!successful(parsed.prepare) || !successful(parsed.verify)) {
        throw new Error(`${label} returned an incomplete scenario report`);
      }
    } else if (!successful(parsed.core)) {
      throw new Error(`${label} returned an incomplete core scenario report`);
    }
    return { opfs: hasOpfs };
  } finally {
    await context.close();
  }
}

async function runContention(browser, label) {
  const context = await browser.newContext();
  const first = await context.newPage();
  const second = await context.newPage();
  try {
    await Promise.all([first.goto(`${base}lock.html`), second.goto(`${base}lock.html`)]);
    await Promise.all([
      first.waitForFunction(() => document.title === "SANDBOX_LOCK_READY", null, {
        timeout: 60_000,
      }),
      second.waitForFunction(() => document.title === "SANDBOX_LOCK_READY", null, {
        timeout: 60_000,
      }),
    ]);
    await first.evaluate(() => window.probeLock());
    await second.evaluate(() => window.probeLock());

    await first.evaluate(() => {
      window.holdPromise = window.holdLock(1500);
    });
    await first.waitForTimeout(250);
    const started = Date.now();
    await second.evaluate(() => window.probeLock());
    const waited = Date.now() - started;
    await first.evaluate(() => window.holdPromise);
    if (waited < 800) {
      throw new Error(`${label} second page did not wait for the workspace lock: ${waited}ms`);
    }

    await first.evaluate(() => {
      window.holdPromise = window.holdLock(10000);
    });
    await first.waitForTimeout(250);
    await first.evaluate(() => window.terminateLockWorker());
    await first.waitForTimeout(50);
    const recoveryStarted = Date.now();
    const recovery = await second.evaluate(() =>
      Promise.race([
        window.probeLock().then(() => "acquired"),
        new Promise((resolve) => setTimeout(() => resolve("timeout"), 3000)),
      ]),
    );
    const recoveryMs = Date.now() - recoveryStarted;
    if (recovery !== "acquired") {
      throw new Error(`${label} lock stayed held after worker termination: ${recovery}`);
    }
    return { waited, recoveryMs };
  } finally {
    await context.close();
  }
}

async function runQuota(browser, label) {
  const context = await browser.newContext();
  const page = await context.newPage();
  try {
    const cdp = await context.newCDPSession(page);
    await cdp.send("Storage.overrideQuotaForOrigin", {
      origin,
      quotaSize: 1024 * 1024,
    });
    await page.goto(`${base}index.html?mode=quota`);
    await page.waitForFunction(
      () =>
        document.title === "SANDBOX_API_DONE_PASS" ||
        document.title === "SANDBOX_API_DONE_FAIL",
      null,
      { timeout: 60_000 },
    );
    const title = await page.title();
    const result = await page.locator("#result").textContent();
    if (title !== "SANDBOX_API_DONE_PASS") {
      throw new Error(`${label} quota scenario failed: ${result}`);
    }
    const parsed = JSON.parse(result);
    if (!successful(parsed.quota)) {
      throw new Error(`${label} quota report was incomplete`);
    }
  } finally {
    await context.close();
  }
}

const engines = [
  ["chromium", chromium],
  ["firefox", firefox],
  ["webkit", webkit],
];
const results = {};
let failed = false;
for (const [label, engine] of engines) {
  let browser;
  try {
    browser = await engine.launch({ headless: true });
    const scenarios = await runScenarios(browser, label);
    const contention = await runContention(browser, label);
    const entry = { scenarios, contention };
    if (label === "chromium") {
      await runQuota(browser, label);
      entry.quota = true;
    }
    results[label] = entry;
  } catch (error) {
    failed = true;
    results[label] = { error: error.stack || String(error) };
  } finally {
    if (browser) await browser.close();
  }
}
console.log(JSON.stringify({ passed: !failed, engines: results }));
if (failed) process.exitCode = 1;
