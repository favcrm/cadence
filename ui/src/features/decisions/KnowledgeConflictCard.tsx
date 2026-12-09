import { useTranslate } from "../../lib/localeText";
import { summarizeMemoryConflict } from "../agents/memoryConflict";
import { isolate, knowledgeConflictChange, type StagedWrite } from "./stagedWrite";

const TRASH_HREF = "/wiki/trash";

/**
 * CAD-3115: Structured comparison card for `agent_knowledge_propose_write` updates (`CAD-3103`),
 * showing Current version (Keep Old) vs Proposed update (Keep New), focused diff lines, and
 * 30-day recoverable `.trash/` archival details.
 */
export default function KnowledgeConflictCard({
  write,
  compact = false,
}: {
  write: StagedWrite;
  compact?: boolean;
}) {
  const t = useTranslate();
  const conflict = knowledgeConflictChange(write);
  if (!conflict) return null;

  const summary = summarizeMemoryConflict(conflict.before, conflict.after);
  const archivedTrash = write.result?.ok === true ? write.result.archivedTrash : undefined;
  const proposer = write.origin?.label ?? write.proposer?.label ?? t("Bot Creator");
  const targetLabel = write.target?.label ?? `@agent/${conflict.filename}`;

  if (compact) {
    return (
      <div className="dx-kconflict dx-kconflict-compact" data-knowledge-conflict-compact={write.id}>
        <div className="dx-kconflict-meta num">
          <span><bdi>{isolate(targetLabel)}</bdi></span>
          <span className="dx-kconflict-delta">+{summary.added} / -{summary.removed}</span>
        </div>
        <div className="dx-kconflict-compact-cols">
          <div className="dx-kconflict-side">
            <div className="dx-kconflict-label">{t("Current version (Keep Old)")}</div>
            <pre className="dx-kconflict-pre num"><bdi>{isolate(conflict.before) || t("(empty)")}</bdi></pre>
          </div>
          <div className="dx-kconflict-side">
            <div className="dx-kconflict-label">{t("Proposed update (Keep New)")}</div>
            <pre className="dx-kconflict-pre num"><bdi>{isolate(conflict.after) || t("(empty)")}</bdi></pre>
          </div>
        </div>
        {archivedTrash ? (
          <p className="dx-kconflict-note">
            <span>{t("Superseded version archived to Trash for 30 days:")}</span>{" "}
            <span className="num"><bdi>{isolate(archivedTrash)}</bdi></span>{" "}
            <a className="lnk" href={TRASH_HREF}>{t("Open Wiki Trash")}</a>
          </p>
        ) : (
          <p className="dx-kconflict-note">
            {t("When supported by the board, approving archives the superseded snapshot in .trash/ (30-day recovery window in Wiki Trash).")}
          </p>
        )}
      </div>
    );
  }

  return (
    <section
      className="dx-kconflict"
      data-knowledge-conflict-card={write.id}
      aria-label={t("Knowledge conflict comparison")}
    >
      <div className="dx-kconflict-head">
        <strong>{t("Knowledge conflict detected — compare versions before overwriting")}</strong>
        <div className="dx-kconflict-meta num">
          <span><bdi>{isolate(targetLabel)}</bdi></span>
          <span>{t("Asked by")}: <bdi>{isolate(proposer)}</bdi></span>
          <span className="dx-kconflict-delta">+{summary.added} / -{summary.removed}</span>
        </div>
      </div>

      <div className="dx-kconflict-grid">
        <div className="dx-kconflict-side" data-conflict-side="old">
          <div className="dx-kconflict-label">{t("Current version (Keep Old)")}</div>
          <pre className="dx-kconflict-pre num"><bdi>{isolate(conflict.before) || t("(empty)")}</bdi></pre>
        </div>
        <div className="dx-kconflict-side" data-conflict-side="new">
          <div className="dx-kconflict-label">{t("Proposed update (Keep New)")}</div>
          <pre className="dx-kconflict-pre num"><bdi>{isolate(conflict.after) || t("(empty)")}</bdi></pre>
        </div>
      </div>

      {summary.previewLines.length > 0 && (
        <ul className="ap-mem-hdiff num dx-kconflict-diff" aria-label={t("Conflict diff preview")}>
          {summary.previewLines.map((line, i) => (
            <li
              key={i}
              className={
                line.kind === "add" ? "ctx-diff-add" : line.kind === "del" ? "ctx-diff-rem" : undefined
              }
            >
              {line.kind === "add" ? "+ " : line.kind === "del" ? "− " : "  "}
              <bdi>{isolate(line.text)}</bdi>
            </li>
          ))}
        </ul>
      )}
      {summary.truncated && (
        <div className="ap-mem-conflict-trunc">{t("Preview truncated")}</div>
      )}

      {archivedTrash ? (
        <div className="dx-kconflict-trash" data-archived-trash>
          <span>{t("Superseded version archived to Trash for 30 days:")}</span>{" "}
          <span className="num"><bdi>{isolate(archivedTrash)}</bdi></span>{" "}
          <a className="lnk" href={TRASH_HREF}>{t("Open Wiki Trash")}</a>
        </div>
      ) : (
        <div className="dx-kconflict-trash">
          <span>{t("When supported by the board, approving archives the superseded snapshot in .trash/ (30-day recovery window in Wiki Trash).")}</span>{" "}
          <a className="lnk" href={TRASH_HREF}>{t("Open Wiki Trash")}</a>
        </div>
      )}
    </section>
  );
}
