// Builds the UI once before the scenes run; each worker serves this build (server.mjs).
import { buildUi } from "./server.mjs";
import { uiBundle } from "./shared.mjs";

export default async function globalSetup() {
  await buildUi(uiBundle);
}
