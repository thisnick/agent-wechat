import { control } from "./connection.ts";
import { t } from "./i18n.ts";
import type { SessionState } from "./session.ts";

/** The simulator's test controls above a conversation: synthetic incoming messages and send faults. */
export function SimulatorTools({
  state,
  simBody,
  setSimBody,
  simStatus,
  setSimStatus,
}: {
  state: SessionState;
  simBody: string;
  setSimBody: (body: string) => void;
  simStatus: string;
  setSimStatus: (status: string) => void;
}) {
  async function simulate(op: Record<string, unknown>) {
    try {
      await control({ account: state.account, ...op });
      setSimStatus(t("main.scenarioApplied"));
    } catch {
      setSimStatus(t("main.scenarioControlFailed"));
    }
  }
  return (
    <details className="simulator-tools">
      <summary>{t("main.simulatorControls")}</summary>
      <div className="sim-controls">
        <input aria-label={t("main.syntheticIncomingText")} value={simBody} onChange={(e) => setSimBody(e.target.value)} />
        <button
          onClick={() =>
            void simulate({
              op: "inbound",
              peer: state.selected || "sim_mei",
              body: simBody,
            })
          }
        >
          {t("main.receiveMessage")}
        </button>
        <button
          onClick={() =>
            void simulate({
              op: "inbound",
              peer: state.selected || "sim_mei",
              body: simBody,
              self_sent: true,
            })
          }
        >
          {t("main.sendPhone")}
        </button>
        <button
          onClick={() =>
            void simulate({
              op: "advertise_image",
              peer: state.selected || "sim_mei",
            })
          }
        >
          {t("main.unavailableImage")}
        </button>
        {["image", "file", "video", "voice", "sticker", "chat_history"].map((kind) => (
          <button
            key={kind}
            disabled={
              !["sticker", "chat_history"].includes(kind) && (!Array.isArray(state.capabilities.mediaKinds) || !state.capabilities.mediaKinds.includes(kind))
            }
            onClick={() =>
              void simulate({
                op: "receive_media",
                peer: state.selected || "sim_mei",
                kind,
              })
            }
          >
            {t("main.receive", {
              kind: kind === "chat_history" ? t("chatHistory.kindChatHistory") : kind,
            })}
          </button>
        ))}
        <button
          type="button"
          disabled={!Array.isArray(state.capabilities.mediaKinds) || !state.capabilities.mediaKinds.includes("image")}
          onClick={() =>
            void simulate({
              op: "receive_media_group",
              peer: state.selected || "sim_mei",
              items: [
                { kind: "image", art: "sunset" },
                { kind: "video", art: "forest" },
                { kind: "image", art: "coffee" },
                { kind: "image", art: "harbor" },
                { kind: "image", art: "autumn" },
              ],
            })
          }
        >
          {t("main.receiveMediaSet")}
        </button>
        <button onClick={() => void simulate({ op: "send_fault", fault: "reject" })}>{t("main.rejectNextSend")}</button>
        <button
          onClick={() =>
            void simulate({
              op: "send_fault",
              fault: "lost_acknowledgment",
            })
          }
        >
          {t("main.loseNextAcknowledgment")}
        </button>
      </div>
      <p role="status">{simStatus || t("main.syntheticUpstreamOnlyNoOfficial")}</p>
    </details>
  );
}
