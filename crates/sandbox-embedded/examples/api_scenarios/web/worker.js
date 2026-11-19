import init, {
  run_api_scenarios,
} from "/target/sandbox-embedded-api-web/api_scenarios.js";

const ready = init();

self.onmessage = async (event) => {
  const phase = event.data.phase;
  try {
    await ready;
    const report = await run_api_scenarios(phase);
    self.postMessage({ ok: true, phase, report: JSON.parse(report) });
  } catch (error) {
    self.postMessage({
      ok: false,
      phase,
      error: error instanceof Error ? error.stack : String(error),
    });
  }
};
