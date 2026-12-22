import { useEffect, useId, useRef, useState } from "react";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import Select, { type SelectOption } from "../../ui/Select";
import DrawerShell from "../app-shell/shared/DrawerShell";
import Field from "../app-shell/shared/Field";
import { ErrorNotice, Notice } from "../app-shell/shared/States";
import {
  refusalCode,
  setType,
  type DocumentBaseline,
  type DocumentsResult,
  type DocumentType,
} from "../documents/documentsClient";
import {
  draftInput,
  memberLabel,
  NOTE_MAX,
  saveFailure,
  seedTypeDraft,
  validateTypeDraft,
  type Roster,
  type TypeDraft,
  type TypeDraftErrors,
  type TypeDraftField,
} from "./documentTypesModel";

/**
 * The owner's form for one type. The draft is taken from the row (or the
 * baseline, for a new type) when the drawer opens, and lives here. A re-read
 * that changes the row re-seeds an untouched form; once the owner has typed,
 * the draft survives the refresh and the form says the row changed.
 */
export function DocumentTypeDrawer({
  row,
  baseline,
  existing,
  roster,
  onClose,
  modal,
  onSaved,
  onUnsettled,
  onRosterChanged,
  onGone,
}: {
  /** The type being edited, as the probe holds it now; null when adding. */
  row: DocumentType | null;
  baseline: DocumentBaseline;
  existing: string[];
  roster: Roster;
  modal: boolean;
  onClose: () => void;
  onSaved: (type: DocumentType) => void;
  /** The write may have applied but its answer proves nothing; `quiet` for an
   *  abort, which reports nothing, as the Documents screen does. */
  onUnsettled: (quiet: boolean) => void;
  onRosterChanged: () => void;
  /** The save answered `not_found`: the lifecycle is off, so the probe is asked again. */
  onGone: () => void;
}) {
  const t = useTranslate();
  const fieldId = useId();
  const approverId = `${fieldId}-approver`;
  const adding = row === null;
  /** The draft this form started from, and the row's rev it came from. */
  const [base, setBase] = useState<{ draft: TypeDraft; rev: number | null }>(() => ({
    draft: seedTypeDraft(row ?? baseline, row?.label ?? ""),
    rev: row?.rev ?? null,
  }));
  const [draft, setDraft] = useState<TypeDraft>(base.draft);
  const [errors, setErrors] = useState<TypeDraftErrors>({});
  const [formError, setFormError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const labelRef = useRef<HTMLInputElement | null>(null);
  const noteRef = useRef<HTMLInputElement | null>(null);
  const daysRef = useRef<HTMLInputElement | null>(null);
  const formErrorRef = useRef<HTMLDivElement | null>(null);
  /** Where focus goes once a refused or failed save has re-enabled the form.
   *  Save was focused and disabled while busy, so the browser dropped focus;
   *  like the validation path, focus moves to the problem, inside the drawer. */
  const [refocus, setRefocus] = useState<{ to: "approver" | "error"; n: number }>({ to: "error", n: 0 });
  useEffect(() => {
    if (refocus.n === 0) return;
    if (refocus.to === "approver") document.getElementById(approverId)?.focus();
    else formErrorRef.current?.focus();
  }, [refocus]);
  const refocusOn = (to: "approver" | "error") => setRefocus((current) => ({ to, n: current.n + 1 }));
  const dirty = (Object.keys(base.draft) as (keyof TypeDraft)[]).some((key) => base.draft[key] !== draft[key]);
  // A row read again under an untouched form re-seeds it; a touched form keeps
  // its draft and says the row changed.
  if (row !== null && base.rev !== null && row.rev !== base.rev && !dirty) {
    const next = { draft: seedTypeDraft(row, row.label), rev: row.rev };
    setBase(next);
    setDraft(next.draft);
  }
  const changed = row !== null && base.rev !== null && row.rev !== base.rev;

  useEffect(() => {
    if (!adding) return;
    const timer = window.setTimeout(() => labelRef.current?.focus(), 0);
    return () => window.clearTimeout(timer);
  }, [adding]);

  const edit = (patch: Partial<TypeDraft>) => {
    setDraft((current) => ({ ...current, ...patch }));
    const fields = Object.keys(patch) as TypeDraftField[];
    if (fields.some((field) => errors[field])) {
      setErrors((current) => {
        const next = { ...current };
        for (const field of fields) delete next[field];
        return next;
      });
    }
  };

  const save = async () => {
    if (busy) return;
    const found = validateTypeDraft(draft, adding, existing, t);
    setErrors(found);
    setFormError(null);
    if (Object.keys(found).length > 0) {
      (found.label ? labelRef : found.recipientNote ? noteRef : found.archiveAfterDays ? daysRef : null)?.current?.focus();
      return;
    }
    setBusy(true);
    let result: DocumentsResult<DocumentType>;
    try {
      result = await setType(adding ? draft.label.trim() : row.label, draftInput(draft));
    } catch {
      // An abort: the server may have saved it, so the list is read again.
      setBusy(false);
      onUnsettled(true);
      return;
    }
    setBusy(false);
    if (result.ok) {
      onSaved(result.value);
      return;
    }
    // An unreadable or malformed success proves nothing either way.
    if (result.failure.kind === "invalid") {
      onUnsettled(false);
      return;
    }
    const code = refusalCode(result);
    if (code === "approver_unavailable") {
      setErrors({ approver: t("That approver is no longer a member. Choose another approver.") });
      refocusOn("approver");
      onRosterChanged();
      return;
    }
    setFormError(saveFailure(code, t));
    refocusOn("error");
    if (code === "not_found") onGone();
  };

  const options: SelectOption[] = [
    { value: "", label: t("Workspace owner") },
    ...(roster?.members ?? []).map((member) => ({
      value: member.userId,
      label: memberLabel(member, t),
      ...(member.email && member.name.trim() ? { hint: member.email } : {}),
    })),
  ];
  // The draft's approver stays choosable even when the roster cannot be read
  // or no longer lists them, so opening the form never changes it unseen.
  if (draft.approver !== "" && !options.some((option) => option.value === draft.approver))
    options.push({
      value: draft.approver,
      label:
        roster === null
          ? draft.approver
          : t("{id} (not a current member)").replace("{id}", () => draft.approver),
    });

  const title = adding ? t("Add document type") : row.label;
  const body = (
    <form
      id={`${fieldId}-form`}
      className="document-type-form"
      noValidate
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
    >
      {changed && (
        <Notice state="changed">
          {t("This type changed after you opened it. Saving replaces it with the values below.")}
        </Notice>
      )}
      {adding && (
        <Field
          label={t("Type name")}
          hint={t("Up to 40 characters. Names are stored in lowercase, so “Brief” and “brief” are the same type.")}
          error={errors.label}
          disabled={busy}
        >
          {(control) => (
            <input
              {...control}
              ref={labelRef}
              className="field"
              type="text"
              autoComplete="off"
              value={draft.label}
              onChange={(event) => edit({ label: event.target.value })}
            />
          )}
        </Field>
      )}
      <label className="document-type-check">
        <input
          type="checkbox"
          checked={draft.requireApproval}
          disabled={busy}
          onChange={(event) => edit({ requireApproval: event.target.checked })}
        />
        <span>{t("Require approval before a document of this type is shared")}</span>
      </label>
      <Field
        id={approverId}
        label={t("Approver")}
        hint={
          roster === null
            ? t("The member list couldn’t be read, so only the workspace owner and the current approver are offered.")
            : t("Who approves documents of this type.")
        }
        error={errors.approver}
        disabled={busy}
      >
        {(control) => (
          <Select
            id={control.id}
            full
            aria-label={t("Approver")}
            aria-invalid={control["aria-invalid"]}
            aria-describedby={control["aria-describedby"]}
            value={draft.approver}
            disabled={busy}
            options={options}
            onChange={(value) => edit({ approver: value })}
          />
        )}
      </Field>
      <Field
        label={t("Recipient note")}
        hint={t("Shown to recipients as plain text, on one line. Up to 200 characters.")}
        error={errors.recipientNote}
        disabled={busy}
      >
        {(control) => (
          <input
            {...control}
            ref={noteRef}
            className="field"
            type="text"
            autoComplete="off"
            maxLength={NOTE_MAX}
            value={draft.recipientNote}
            onChange={(event) => edit({ recipientNote: event.target.value })}
          />
        )}
      </Field>
      <Field
        label={t("Archive after (days)")}
        hint={t("A delivered document of this type moves to Archived after this many days, from 1 to 3650.")}
        error={errors.archiveAfterDays}
        disabled={busy}
      >
        {(control) => (
          <input
            {...control}
            ref={daysRef}
            className="field num"
            type="text"
            inputMode="numeric"
            autoComplete="off"
            value={draft.archiveAfterDays}
            onChange={(event) => edit({ archiveAfterDays: event.target.value })}
          />
        )}
      </Field>
      {formError && (
        <div ref={formErrorRef} tabIndex={-1} data-form-error className="focus:outline-none">
          <ErrorNotice bare>{formError}</ErrorNotice>
        </div>
      )}
    </form>
  );

  const foot =
    adding || dirty ? (
      <div className="document-type-foot">
        <Button variant="ghost" size="sm" disabled={busy} onClick={onClose}>
          {t("Discard")}
        </Button>
        <button type="submit" form={`${fieldId}-form`} className="btn btn-sm btn-primary" disabled={busy} aria-busy={busy || undefined}>
          {busy ? t("Saving…") : t("Save")}
        </button>
      </div>
    ) : null;

  return (
    <DrawerShell
      kind="document-type"
      scrim="board"
      size="md"
      label={title}
      title={title}
      modal={modal}
      trapFocus={modal}
      foot={foot}
      onClose={onClose}
    >
      {body}
    </DrawerShell>
  );
}
