import { Film, Image, Link2, Newspaper } from "lucide-react";
import { HubAvatar } from "../avatars.tsx";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import type { Account } from "../session.ts";
import type { MomentComposerKind } from "./moment-composer-state.ts";

/** Calm lightweight inline prompt card at the top of the Moments Feed. */
export function MomentComposerPrompt({
  connection,
  accountId,
  account,
  onOpen,
}: {
  connection: Connection;
  accountId: string;
  account: Account | undefined;
  onOpen: (kind?: MomentComposerKind) => void;
}) {
  const ownName = account?.alias || accountId;
  return (
    <section className="moments-prompt-card" aria-label={t("moments.composerTitle")}>
      <span className="moments-prompt-avatar" aria-hidden="true">
        <HubAvatar connection={connection} account={accountId} username={account?.ownUsername} name={ownName} />
      </span>
      <button type="button" className="moments-prompt-trigger" onClick={() => onOpen("text")}>
        {t("moments.promptPlaceholder")}
      </button>
      <div className="moments-prompt-icons">
        <button
          type="button"
          className="moments-prompt-icon-btn"
          aria-label={t("moments.composerKindImages")}
          title={t("moments.composerKindImages")}
          onClick={() => onOpen("images")}
        >
          <Image size={17} strokeWidth={1.8} />
        </button>
        <button
          type="button"
          className="moments-prompt-icon-btn"
          aria-label={t("moments.composerKindVideo")}
          title={t("moments.composerKindVideo")}
          onClick={() => onOpen("video")}
        >
          <Film size={17} strokeWidth={1.8} />
        </button>
        <button
          type="button"
          className="moments-prompt-icon-btn"
          aria-label={t("moments.composerKindLink")}
          title={t("moments.composerKindLink")}
          onClick={() => onOpen("link")}
        >
          <Link2 size={17} strokeWidth={1.8} />
        </button>
        <button
          type="button"
          className="moments-prompt-icon-btn"
          aria-label={t("moments.composerKindArticle")}
          title={t("moments.composerKindArticle")}
          onClick={() => onOpen("article")}
        >
          <Newspaper size={17} strokeWidth={1.8} />
        </button>
      </div>
    </section>
  );
}
