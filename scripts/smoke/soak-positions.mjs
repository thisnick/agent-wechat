// Checks what the hub's saves of sync positions to the official profile cost, from
// its work counts (soak-counts.mjs). Each save replaces a whole store file and
// keeps a journal with a copy of it until the save is finished, so a store that
// grows with every save makes every later save larger, until none fits.
import { countOf, named, POSITION_COUNTERS } from "./soak-counts.mjs";

/**
 * Whether `report` counts a save of the message sync position. The simulator
 * has no contact or WeCom sync, so nothing is saved to `rs_config`; a test in
 * `checkpoint_full_store_tests.rs` holds its saves to the same rule.
 */
export function saved(report) {
  return report.positionSaves.saves.some(({ label, count }) => label.startsWith("login_configv2 from ") && count > 0);
}

function perSave(report, name, { label, count }) {
  return Math.round(countOf(report.positionSaves[name], label) / count);
}

/** Bytes per save by store, for reading. */
export function sizes(report) {
  const lines = report.positionSaves.saves.map((save) => {
    const counters = POSITION_COUNTERS.filter((name) => name !== "saves");
    return `${save.label} ×${save.count}: ${counters.map((name) => `${name} ${perSave(report, name, save)}`).join(", ")} per save`;
  });
  return lines.length > 0 ? lines.join("; ") : "none";
}

/**
 * What went wrong with position saves in `report`, naming the counter and the
 * code:
 * - worker passes that ended in an error while push was connected, leaving the
 *   rest of their work undone, and positions that were not saved;
 * - saves that cost more than `limits` allow, in bytes per save: written to the
 *   store's files, the size of its data file, and the size of the journal. None
 *   of these may depend on how many saves came before.
 */
export function findings(report, limits, nativeRoot) {
  const found = report.sync
    .filter(({ label, count }) => count > 0 && (label.startsWith("workerPassFailed:push:") || label === "profileCheckpointFailed"))
    .map(
      ({ label, count }) =>
        `sync.${label} ×${count}: a worker pass (Core::worker_pass) or position save (Core::save_profile_checkpoint) failed; the hub's log has the reason`,
    );
  for (const [name, max] of Object.entries(limits)) {
    if (name === "saves" || !POSITION_COUNTERS.includes(name)) throw new Error(`no position counter ${name}`);
    for (const save of report.positionSaves.saves.filter(({ count }) => count > 0)) {
      const bytes = perSave(report, name, save);
      if (bytes > max)
        found.push(`positionSaves.${name}: ${bytes} bytes per save over ${save.count} saves, more than ${max}: ${named([save], nativeRoot)[0].label}`);
    }
  }
  return found;
}
