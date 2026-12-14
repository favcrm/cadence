import { useState, type FormEvent } from "react";
import { api, type WriteResp } from "../../lib/api";
import { useLocale } from "../../lib/locale";
import type { IssueDetail } from "../../lib/types";
import Button from "../../ui/Button";
import { formatTicketOwner } from "./ownerFormat";

export interface ParsedLegacyAgentResult {
  summary: string;
  verdict?: string;
  artifact?: string;
  details?: string;
  attachments?: IssueDetail["artifacts"];
  outcome?: "output" | "blocked";
}

const LEGACY_PREFIX = /^Agent result(?:\s*\([^)]*\))?:\s*/i;

/**
 * Parse legacy `Agent result (not approval or delivery): {...json...}` comments
 * into a human-readable deliverable summary so raw JSON is never dumped on users.
 */
export function parseLegacyAgentResult(body: string | null | undefined): ParsedLegacyAgentResult | null {
  if (!body) return null;
  const trimmed = body.trim();
  if (!LEGACY_PREFIX.test(trimmed)) return null;
  const rest = trimmed.replace(LEGACY_PREFIX, "").trim();
  if (!rest.startsWith("{")) {
    return rest ? { summary: rest } : null;
  }
  try {
    const parsed = JSON.parse(rest) as Record<string, unknown>;
    const summary =
      (typeof parsed.summary === "string" && parsed.summary.trim()) ||
      (typeof parsed.body === "string" && parsed.body.trim()) ||
      (typeof parsed.result === "string" && parsed.result.trim()) ||
      (typeof parsed.text === "string" && parsed.text.trim()) ||
      (typeof parsed.message === "string" && parsed.message.trim()) ||
      "Agent submitted a result.";
    const verdict = typeof parsed.verdict === "string" ? parsed.verdict : undefined;
    const artifact =
      typeof parsed.artifact === "string"
        ? parsed.artifact
        : typeof parsed.deliverable === "string"
          ? parsed.deliverable
          : undefined;
    const details = typeof parsed.details === "string" ? parsed.details : undefined;
    const attachments = Array.isArray(parsed.attachments)
      ? parsed.attachments
      : typeof parsed.attachment === "string" && typeof parsed.size === "number"
        ? [{ name: parsed.attachment, size: parsed.size }]
        : undefined;
    const outcome = parsed.outcome === "output" || parsed.outcome === "blocked" ? parsed.outcome : undefined;
    return { summary, verdict, artifact, details, attachments, outcome };
  } catch {
    return { summary: rest.slice(0, 400) };
  }
}

/** A review request, old assignment or same-author note is not a result receipt. */
export function reportedAgentResult(issue: Pick<IssueDetail, "agent_run" | "comments" | "artifacts">) {
  const run = issue.agent_run;
  if (!run?.result_comment_id || !run.agent) return null;
  const receipt = issue.comments.find((c) => c.id === run.result_comment_id && c.author === run.agent);
  const result = parseLegacyAgentResult(receipt?.body);
  if (!result?.outcome) return null;
  const files = result.outcome === "blocked" ? [] : issue.artifacts.filter((file) =>
    result.attachments?.some((pin) => pin?.name === file.name && pin.size === file.size),
  );
  return { outcome: result.outcome, summary: result.summary, files, artifact: files[0]?.name };
}

export default function DeliverableCard({
  issue,
  readOnly,
  embedded = false,
  onUpdated,
  onToast,
}: {
  issue: IssueDetail;
  readOnly: boolean;
  embedded?: boolean;
  onUpdated: (resp: WriteResp) => void;
  onToast?: (msg: string) => void;
}) {
  const { t } = useLocale();
  const [busy, setBusy] = useState(false);
  const [requesting, setRequesting] = useState(false);
  const [note, setNote] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [shareUrl, setShareUrl] = useState<{ id: string; url: string } | null>(null);

  const deliverable = issue.deliverable;
  const legacyComment = deliverable ? null : issue.agent_run
    ? reportedAgentResult(issue)
    : (issue.comments ?? [])
        .slice()
        .reverse()
        .map((c) => parseLegacyAgentResult(c.body))
        .find((r): r is ParsedLegacyAgentResult => r !== null) ?? null;

  if (!deliverable && !legacyComment) return null;

  const decide = async (decision: "approved" | "changes_requested") => {
    if (!deliverable || busy || readOnly) return;
    if (decision === "changes_requested" && !note.trim()) {
      setError(t("Add a short revision note before requesting changes."));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const resp = await api.decideDeliverable(issue.id, {
        decision,
        version: deliverable.version,
        source: "board-inline",
        ...(note.trim() ? { note: note.trim() } : {}),
      });
      setRequesting(false);
      setNote("");
      onUpdated(resp);
      onToast?.(decision === "approved" ? t("Deliverable approved") : t("Changes requested"));
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const createShare = async () => {
    if (!deliverable || busy || readOnly) return;
    setBusy(true);
    setError(null);
    try {
      const created = await api.createShareLink(issue.project, {
        task_id: issue.id,
        kind: "client_signoff",
        version: deliverable.version,
      });
      setShareUrl({ id: created.id, url: created.url });
      onToast?.(t("External sign-off link created (copy now — shown once)"));
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const revokeShare = async () => {
    if (!shareUrl || busy) return;
    setBusy(true);
    try {
      await api.revokeShareLink(issue.project, shareUrl.id);
      setShareUrl(null);
      onToast?.(t("Share link revoked"));
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const handleRequestSubmit = (e: FormEvent) => {
    e.preventDefault();
    void decide("changes_requested");
  };

  return (
    <section className={embedded ? "space-y-3" : "fin-card space-y-3"} aria-label={t("Deliverable")}>
      {!embedded && (
        <>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <span className="slabel text-accent">{t("Deliverable")}</span>
              {deliverable && (
                <>
                  <span className="pill num">v{deliverable.version}</span>
                  <span className={`pill ${deliverable.status === "approved" ? "text-ok" : deliverable.status === "changes_requested" ? "text-warn" : "text-ink-200"}`}>
                    {deliverable.status.replace("_", " ")}
                  </span>
                </>
              )}
            </div>
            {deliverable && (
              <span className="text-micro text-ink-400">
                {t("Submitted by")} {formatTicketOwner(deliverable.submitted_by) ?? deliverable.submitted_by}
              </span>
            )}
          </div>

          <p className="text-secondary text-ink-100 whitespace-pre-wrap">
            {deliverable ? deliverable.summary : legacyComment?.summary}
          </p>

          {(deliverable?.artifact || legacyComment?.artifact) && (
            <div className="text-micro text-ink-300">
              {t("Attachment:")} <span className="num font-medium">{deliverable?.artifact ?? legacyComment?.artifact}</span>
            </div>
          )}
        </>
      )}

      {deliverable?.decision_note && (
        <div className="fin-callout text-label text-ink-300">
          <span className="font-medium text-ink-200">{t("Review note:")}</span> {deliverable.decision_note}
        </div>
      )}

      {error && (
        <p className="text-label text-fail" role="alert">
          {error}
        </p>
      )}

      {deliverable && !readOnly && (
        <div className={embedded ? "grid gap-2 pt-1" : "flex flex-wrap items-center gap-2 pt-1"}>
          {deliverable.status !== "approved" && (
            <Button
              size="sm"
              variant="primary"
              className={embedded ? "w-full justify-center" : undefined}
              loading={busy}
              onClick={() => void decide("approved")}
            >
              {t("Approve")} v{deliverable.version}
            </Button>
          )}
          <div className="flex flex-wrap items-center gap-2">
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => setRequesting((v) => !v)}>
              {requesting ? t("Cancel") : t("Request changes")}
            </Button>
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => void createShare()}>
              {t("Share sign-off link")}
            </Button>
          </div>
        </div>
      )}

      {requesting && (
        <form noValidate onSubmit={handleRequestSubmit} className="flex flex-wrap gap-2 pt-1">
          <input
            className="field flex-1 min-w-[14rem]"
            placeholder={t("What should be revised?")}
            value={note}
            onChange={(e) => setNote(e.target.value)}
            required
          />
          <Button type="submit" size="sm" variant="primary" loading={busy}>
            {t("Send revision note")}
          </Button>
        </form>
      )}

      {shareUrl && (
        <div className="fin-callout-accent text-micro space-y-1">
          <div className="font-medium text-ink-200">{t("One-time external sign-off link:")}</div>
          <code className="block break-all text-ink-300">{shareUrl.url}</code>
          <div className="flex gap-2 pt-1">
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                void navigator.clipboard?.writeText(shareUrl.url);
                onToast?.(t("Link copied"));
              }}
            >
              {t("Copy")}
            </Button>
            <Button size="sm" variant="ghost" onClick={() => void revokeShare()}>
              {t("Revoke")}
            </Button>
          </div>
        </div>
      )}
    </section>
  );
}
