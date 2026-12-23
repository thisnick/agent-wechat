import assert from "node:assert/strict";

/**
 * Splits the turn a provider request asks about into OpenClaw's runtime context, which names the
 * source message, and the user's own input. OpenClaw 2026.12.17 sends the context directly before
 * the input; 2026.12.11 sent it after. Any other layout fails here, so that a check that some ID is
 * absent from the context can't pass only because the context moved.
 */
export function currentTurn(messages) {
  const [context, input] = messages.slice(-2);
  const isContext = (message) => message?.role === "user" && typeof message.content === "string" && message.content.startsWith("OpenClaw runtime context:");
  assert.ok(isContext(context), "The provider request's current turn must start with OpenClaw's runtime context");
  assert.ok(input?.role === "user" && !isContext(input), "The provider request must end with the current user input");
  return { context: JSON.stringify(context), input };
}
