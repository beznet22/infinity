import init, {
  hold_workspace_lock,
  probe_workspace_lock,
} from "/target/sandbox-embedded-api-web/api_scenarios.js";

const ready = init();
const WORKSPACE = "contention-probe";

self.onmessage = async (event) => {
  const { id, action, milliseconds } = event.data;
  try {
    await ready;
    if (action === "hold") {
      await hold_workspace_lock(WORKSPACE, milliseconds);
    } else if (action === "probe") {
      await probe_workspace_lock(WORKSPACE);
    } else {
      throw new Error(`unknown lock action: ${action}`);
    }
    self.postMessage({ id, ok: true });
  } catch (error) {
    self.postMessage({
      id,
      ok: false,
      error: error instanceof Error ? error.stack : String(error),
    });
  }
};
