const PREPARE_KEY = "sandbox-embedded-api-prepare";
const result = document.querySelector("#result");
const stored = sessionStorage.getItem(PREPARE_KEY);
const prepare = stored ? JSON.parse(stored) : null;
const mode = new URLSearchParams(window.location.search).get("mode");
const focused = mode === "opfs" || mode === "quota" || mode === "core";
const phase = focused ? mode : (prepare ? "verify" : "prepare");
const progress = [];
const worker = new Worker(new URL("./worker.js", import.meta.url), {
  type: "module",
});

function successful(message) {
  return (
    message?.ok === true &&
    Array.isArray(message.report?.results) &&
    message.report.results.every((scenario) => scenario.passed === true)
  );
}

worker.onmessage = (event) => {
  const message = event.data;
  if (message.scenario) {
    progress.push(message.scenario);
    return;
  }
  message.progress = [...progress];
  if (phase === "prepare") {
    sessionStorage.setItem(PREPARE_KEY, JSON.stringify(message));
    window.location.reload();
    return;
  }

  worker.terminate();
  sessionStorage.removeItem(PREPARE_KEY);
  result.textContent = JSON.stringify(
    focused ? { [mode]: message } : { prepare, verify: message },
    null,
    2,
  );
  const passed = focused ? successful(message) : (successful(prepare) && successful(message));
  document.title = passed ? "SANDBOX_API_DONE_PASS" : "SANDBOX_API_DONE_FAIL";
};

worker.onerror = (event) => {
  worker.terminate();
  result.textContent = JSON.stringify({
    prepare,
    verify: {
      ok: false,
      phase,
      error: event.message,
      filename: event.filename,
      line: event.lineno,
      column: event.colno,
      stack: event.error?.stack || null,
      progress,
    },
  });
  document.title = "SANDBOX_API_DONE_FAIL";
};

worker.postMessage({ phase });
