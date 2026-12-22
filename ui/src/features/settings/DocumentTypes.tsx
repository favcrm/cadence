import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslate } from "../../lib/locale";
import { onPrivateSessionReset } from "../../lib/privateSession";
import { readTeamMembers } from "../../lib/teamRoster";
import { useMaybeResource } from "../../lib/useResource";
import Button from "../../ui/Button";
import PageState from "../../ui/PageState";
import Toast, { type ToastMsg } from "../../ui/Toast";
import ConfirmDialog from "../app-shell/shared/ConfirmDialog";
import { EmptyState, ErrorNotice, Loading, Notice } from "../app-shell/shared/States";
import { approverMissing, canEditTypes, documentsViewer } from "../documents/documentsAccess";
import {
  confirmType,
  refusalCode,
  type DocumentBaseline,
  type DocumentsResult,
  type DocumentType,
} from "../documents/documentsClient";
import { documentsProbe } from "../documents/documentsProbe";
import type { Viewer } from "../projects/work";
import { DocumentTypeDrawer } from "./DocumentTypeDrawer";
import {
  approverText,
  confirmFailure,
  daysText,
  LIFECYCLE_GONE,
  typeKey,
  type Roster,
} from "./documentTypesModel";
import "../documents/documents.css";
import "./settings-layout.css";

export { draftInput, validateTypeDraft, type TypeDraft, type TypeDraftErrors, type TypeDraftField } from "./documentTypesModel";

/**
 * CAD-2286 Settings → Documents: the per-type preferences of the hosted
 * document lifecycle — whether a type needs approval, who approves it, the
 * note recipients see and when a delivered document is archived.
 *
 * The types come from the shared capability probe (`documentsProbe`), never a
 * second read: the page shows what the probe answered and asks it again after
 * a write. Approver names come from the hosted roster (`readTeamMembers`);
 * an unreadable roster is unknown, never "the approver has left".
 *
 * Only the workspace owner edits or confirms a type. A member, a read-only
 * board and a platform operator's session see the page without controls; the
 * hosted workspace refuses a direct write whatever this page renders.
 */

/** A type's values, or the baseline's. The note is plain text: React escapes it. */
function Values({ values, roster }: { values: DocumentBaseline | DocumentType; roster: Roster }) {
  const t = useTranslate();
  return (
    <dl className="document-type-values">
      <div>
        <dt>{t("Approval")}</dt>
        <dd>{values.requireApproval ? t("Required before sharing") : t("Not required")}</dd>
      </div>
      <div>
        <dt>{t("Approver")}</dt>
        <dd data-approver>{approverText(values.approver, roster, t)}</dd>
      </div>
      <div>
        <dt>{t("Archive after")}</dt>
        <dd>{daysText(values.archiveAfterDays, t)}</dd>
      </div>
      <div>
        <dt>{t("Recipient note")}</dt>
        <dd data-recipient-note>{values.recipientNote === "" ? t("None") : values.recipientNote}</dd>
      </div>
    </dl>
  );
}

/** One drawer at a time; the token names this opening, as `Members.tsx` does. */
type OpenDrawer = { mode: "add"; token: number } | { mode: "edit"; label: string; token: number };

export default function DocumentTypes({
  hosted,
  viewer,
  viewerSub,
  modalDrawer = false,
}: {
  /** The lifecycle is hosted only: a native board never reads the probe. */
  hosted: boolean;
  viewer: Viewer;
  /** The board session's subject (`meta.session.user.sub`). */
  viewerSub: string | null;
  /** The policy page is inside a modal drawer rather than the legacy settings page. */
  modalDrawer?: boolean;
}) {
  const t = useTranslate();
  const probeState = useMaybeResource(hosted ? documentsProbe : null);
  const answer = probeState?.data ?? null;
  const available = answer?.kind === "available";
  const access = documentsViewer({ sub: viewerSub, operator: viewer.operator, readOnly: viewer.readOnly });
  const canEdit = canEditTypes(access);

  const [roster, setRoster] = useState<Roster>(null);
  const [rosterFailed, setRosterFailed] = useState(false);
  const [rosterAttempt, setRosterAttempt] = useState(0);
  /** The board answered `approver_unavailable`, so the roster held now is known
   *  to be out of date: until a read succeeds, a failed one drops it. */
  const rosterStale = useRef(false);
  const [open, setOpenState] = useState<OpenDrawer | null>(null);
  const openSeq = useRef(0);
  // The opening that is live now, readable from a save that started earlier.
  // It is set with the state, never after the commit, so a save answering in
  // between still sees the opening that replaced its own.
  const openRef = useRef<OpenDrawer | null>(null);
  const setOpen = useCallback((next: OpenDrawer | null) => {
    openRef.current = next;
    setOpenState(next);
  }, []);
  /** Close the drawer only if `token` is still the opening on screen: a save
   *  that answers late must not close (or steal focus from) a newer drawer. */
  const settleDrawer = (token: number, label: string | null) => {
    if (openRef.current?.token !== token) return;
    setOpen(null);
    focusSoon(label);
  };
  const [confirming, setConfirming] = useState<DocumentType | null>(null);
  const [writing, setWriting] = useState(false);
  const [toast, setToast] = useState<ToastMsg | null>(null);
  const toastTimer = useRef(0);
  const headingRef = useRef<HTMLHeadingElement | null>(null);
  /** The page itself: focus lookups never reach outside it. */
  const pageRef = useRef<HTMLElement | null>(null);
  /** Where focus lands once a write settles: the row's Edit button when it is
   *  still there, else the heading. Set after the commit that removes the
   *  dialog or drawer, so it wins over their own return of focus. */
  const [focusAfter, setFocusAfter] = useState<{ label: string | null; n: number }>({ label: null, n: 0 });
  useEffect(() => {
    if (focusAfter.n === 0) return;
    const row =
      focusAfter.label === null
        ? null
        : Array.from(pageRef.current?.querySelectorAll<HTMLElement>("[data-record-id]") ?? []).find(
            (element) => element.getAttribute("data-record-id") === focusAfter.label,
          );
    // Edit is the row's last action.
    const button = row?.querySelector<HTMLElement>(".document-type-actions button:last-child");
    (button ?? headingRef.current)?.focus();
  }, [focusAfter]);
  const focusSoon = (label: string | null) => setFocusAfter((current) => ({ label, n: current.n + 1 }));

  const say = useCallback((kind: ToastMsg["kind"], text: string) => {
    setToast({ kind, text });
    window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), 4200);
  }, []);
  useEffect(() => () => window.clearTimeout(toastTimer.current), []);

  useEffect(() => onPrivateSessionReset(() => {
    rosterStale.current = false;
    setRoster(null);
    setRosterFailed(false);
    setOpen(null);
    setConfirming(null);
    setToast(null);
  }), []);

  // The roster names approvers and lists who may be chosen. Read once the
  // lifecycle is available; any failure (a refusal, a 503, a malformed row)
  // leaves it unknown. A platform operator's session has no membership row, so
  // the hosted roster refuses it (`membership_changed`): it is never asked.
  const platform = access.isOperatorSession;
  useEffect(() => {
    if (!available || platform) return;
    const controller = new AbortController();
    readTeamMembers(controller.signal)
      .then((members) => {
        if (controller.signal.aborted) return;
        rosterStale.current = false;
        setRoster({ members });
        setRosterFailed(false);
      })
      .catch(() => {
        // A failed re-read keeps the last good roster, if there was one; the
        // notice says it may be out of date. One the board has just contradicted
        // is dropped instead, so approvers show by id and one who has left is
        // never named as present.
        if (controller.signal.aborted) return;
        if (rosterStale.current) setRoster(null);
        setRosterFailed(true);
      });
    return () => controller.abort();
  }, [available, platform, rosterAttempt]);
  const rereadRoster = () => setRosterAttempt((count) => count + 1);
  /** `approver_unavailable`: read the roster again, and drop it if that fails. */
  const distrustRoster = () => {
    rosterStale.current = true;
    rereadRoster();
  };

  /** A write's receipt replaces its row in the shared probe; the probe is then asked again. */
  const applyReceipt = (type: DocumentType) => {
    documentsProbe.mutate((data) => {
      if (data.kind !== "available") return data;
      const rest = data.types.filter((row) => typeKey(row.label) !== typeKey(type.label));
      return { ...data, types: [...rest, type].sort((a, b) => (a.label < b.label ? -1 : a.label > b.label ? 1 : 0)) };
    });
  };
  const reread = () => void documentsProbe.refresh();

  // The lifecycle went away under the page (a latched `unavailable`): close
  // any form, and if focus fell with it, give it the unavailable state's title.
  const gone = !hosted || answer?.kind === "unavailable";
  const seenAvailable = useRef(false);
  useEffect(() => {
    if (available) seenAvailable.current = true;
  }, [available]);
  useEffect(() => {
    if (!gone || !seenAvailable.current) return;
    setOpen(null);
    setConfirming(null);
    const at = document.activeElement;
    if (at instanceof HTMLElement && at !== document.body && at.isConnected) return;
    const title = pageRef.current?.querySelector<HTMLElement>(".page-state-title");
    if (!title) return;
    title.tabIndex = -1;
    title.focus();
  }, [gone]);

  const runConfirm = async (row: DocumentType) => {
    setWriting(true);
    let result: DocumentsResult<DocumentType>;
    try {
      result = await confirmType(row.label, row.rev);
    } catch {
      // An abort (the private session paused): the server may have confirmed
      // the row already, so say nothing and read again.
      setWriting(false);
      setConfirming(null);
      focusSoon(row.label);
      reread();
      return;
    }
    setWriting(false);
    setConfirming(null);
    focusSoon(row.label);
    if (result.ok) {
      applyReceipt(result.value);
      say("ok", t("Document type confirmed."));
      reread();
      rereadRoster();
      return;
    }
    const code = refusalCode(result);
    say("err", confirmFailure(code, t));
    if (code === "approver_unavailable") distrustRoster();
    // A conflict or a missing row means the list is out of date; any other
    // refusal may mean it is too. The page shows what the board holds now.
    reread();
  };

  if (gone) {
    const newer = answer?.kind === "unavailable" && answer.reason === "unsupported_capability";
    return (
      <section ref={pageRef} className="document-types-page px-4 lg:px-8 py-5 min-w-0 max-w-3xl">
        <PageState title={t("Document types aren’t available here")}>
          {newer
            ? t("This workspace uses a newer version of document review than this page supports. Reload the page to update it.")
            : t("This workspace doesn’t have document review turned on.")}
        </PageState>
        <Toast msg={toast} />
      </section>
    );
  }

  if (viewer.operator === null) {
    return (
      <section className="document-types-page px-4 lg:px-8 py-5 min-w-0 max-w-3xl">
        <PageState title={viewer.access === "unavailable" ? t("Access could not be confirmed") : t("Checking access…")}>
          {viewer.access === "unavailable" ? (
            <>
              {t("The board’s access check did not answer, so document types stay closed.")}{" "}
              {viewer.onRetryAccess && (
                <Button size="sm" onClick={viewer.onRetryAccess}>
                  {t("Retry access check")}
                </Button>
              )}
            </>
          ) : (
            t("Checking whether this session may manage document types…")
          )}
        </PageState>
      </section>
    );
  }

  const types = available ? answer.types : [];
  const rosterIds = roster === null ? null : roster.members.map((member) => member.userId);
  const openRow = open?.mode === "edit" ? types.find((row) => row.label === open.label) ?? null : null;

  let body;
  if (!available) {
    // No answer yet, or a failed probe that never answered available: never
    // a baseline the board did not send.
    body =
      answer?.kind === "error" && !probeState?.inFlight ? (
        <ErrorNotice onRetry={() => void documentsProbe.refresh()} retryLabel={t("Retry")}>
          {t("Couldn’t load document types.")}
        </ErrorNotice>
      ) : (
        <Loading>{t("Loading document types…")}</Loading>
      );
  } else {
    body = (
      <>
        {platform && <p className="text-label text-ink-500">{t("Member names aren’t shown to platform sessions.")}</p>}
        {rosterFailed && (
          <Notice state="roster-unavailable" onRetry={rereadRoster} retryLabel={t("Retry")}>
            {roster === null
              ? t("Couldn’t read the member list, so approvers are shown by their id.")
              : t("Couldn’t refresh the member list, so approver names may be out of date.")}
          </Notice>
        )}
        <section className="document-types-group" aria-labelledby="document-types-list">
          <h2 id="document-types-list" className="document-types-label">
            {t("Document types")}
          </h2>
          {types.length === 0 ? (
            <EmptyState name="document-types" title={t("No type has its own preferences yet")}>
              {t("Every document uses the default below.")}
            </EmptyState>
          ) : (
            <ul className="settings-rows" aria-label={t("Document types")}>
              {types.map((row) => {
                const pending = row.state === "pending";
                const missing = approverMissing(access, row, rosterIds);
                return (
                  <li key={row.label} data-type-label={row.label}>
                    <div className="settings-row document-type-row" data-record-id={row.label}>
                      <span className="settings-row-text">
                        <span className="document-type-name">
                          <b>{row.label}</b>
                          {pending && (
                            <span className="chip bg-warn/10 text-warn">
                              {canEdit ? t("Needs your confirmation") : t("Waiting for the owner")}
                            </span>
                          )}
                        </span>
                        <Values values={row} roster={roster} />
                        {missing && (
                          <span className="document-type-warn text-label text-warn">
                            {t("This approver is no longer a member, so nobody can approve this type. Edit it to choose another approver.")}
                          </span>
                        )}
                      </span>
                      {canEdit && (
                        <span className="document-type-actions">
                          {pending && (
                            <Button
                              size="sm"
                              aria-label={t("Confirm {label}").replace("{label}", () => row.label)}
                              onClick={() => setConfirming(row)}
                            >
                              {t("Confirm")}
                            </Button>
                          )}
                          <Button
                            size="sm"
                            aria-label={t("Edit {label}").replace("{label}", () => row.label)}
                            onClick={() => setOpen({ mode: "edit", label: row.label, token: ++openSeq.current })}
                          >
                            {t("Edit")}
                          </Button>
                        </span>
                      )}
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </section>
        <section className="document-types-group" aria-labelledby="document-types-default">
          <h2 id="document-types-default" className="document-types-label">
            {t("Default for new types")}
          </h2>
          <div className="settings-rows" data-baseline>
            <div className="settings-row">
              <span className="settings-row-text">
                <small>{t("A type uses these until the owner confirms its own preferences.")}</small>
                <Values values={answer.baseline} roster={roster} />
              </span>
            </div>
          </div>
        </section>
      </>
    );
  }

  return (
    <section
      ref={pageRef}
      className="document-types-page px-4 lg:px-8 py-5 min-w-0 max-w-3xl"
      aria-labelledby="document-types-title"
      aria-busy={probeState?.inFlight || undefined}
    >
      <header className="document-types-heading">
        <div>
          <h1 id="document-types-title" ref={headingRef} tabIndex={-1} className="text-section font-semibold text-ink-100 focus:outline-none">
            {t("Documents")}
          </h1>
          <p className="mt-1 text-secondary text-ink-400">
            {t("Who approves each type of document, what recipients are told and when it’s archived.")}
          </p>
        </div>
        {canEdit && available && (
          <Button size="sm" onClick={() => setOpen({ mode: "add", token: ++openSeq.current })}>
            {t("Add type")}
          </Button>
        )}
      </header>
      {available && !canEdit && (
        <Notice state="read-only">
          {viewer.readOnly
            ? t("This board is read-only, so document types can’t be changed here.")
            : t("The workspace owner manages document types.")}
        </Notice>
      )}
      {body}

      {canEdit && available && open && (open.mode === "add" || openRow) && (
        <DocumentTypeDrawer
          key={open.token}
          row={openRow}
          baseline={answer.baseline}
          existing={types.map((row) => row.label)}
          roster={roster}
          modal={modalDrawer}
          onClose={() => setOpen(null)}
          onSaved={(type) => {
            settleDrawer(open.token, type.label);
            applyReceipt(type);
            say("ok", t("Document type saved."));
            reread();
            rereadRoster();
          }}
          onUnsettled={(quiet) => {
            settleDrawer(open.token, openRow?.label ?? null);
            if (!quiet) say("warn", t("Couldn’t confirm the save, so the list was read again."));
            reread();
          }}
          onRosterChanged={distrustRoster}
          onGone={() => {
            say("err", t(LIFECYCLE_GONE));
            reread();
          }}
        />
      )}

      {canEdit && confirming && (
        <ConfirmDialog
          title={t("Confirm document type?")}
          body={
            <>
              <p>
                {t("Confirm “{label}”? These preferences then apply to every document of this type.").replace(
                  "{label}",
                  () => confirming.label,
                )}
              </p>
              <Values values={confirming} roster={roster} />
            </>
          }
          confirmLabel={t("Confirm")}
          confirmVariant="primary"
          pending={writing}
          error={null}
          onCancel={() => {
            if (!writing) setConfirming(null);
          }}
          onConfirm={() => void runConfirm(confirming)}
        />
      )}
      <Toast msg={toast} />
    </section>
  );
}
