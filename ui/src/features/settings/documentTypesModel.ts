import type { TeamMember } from "../../lib/teamRoster";
import type { DocumentBaseline, DocumentType, DocumentTypeInput } from "../documents/documentsClient";

export type Translate = (english: string) => string;

/** The form's fields as typed; `approver` is "" for the owner role. */
export interface TypeDraft {
  label: string;
  requireApproval: boolean;
  approver: string;
  recipientNote: string;
  archiveAfterDays: string;
}

export type TypeDraftField = "label" | "approver" | "recipientNote" | "archiveAfterDays";
export type TypeDraftErrors = Partial<Record<TypeDraftField, string>>;

const LABEL_MAX = 40;
export const NOTE_MAX = 200;
const APPROVER_MAX = 200;
const DAYS_MAX = 3650;
/** A control character (newlines and tabs included), as the server's `hasControl` reads one. */
const hasControl = (value: string) =>
  Array.from(value).some((ch) => ch.charCodeAt(0) < 0x20 || ch.charCodeAt(0) === 0x7f);

/** The server's type key: trimmed and lower-cased. */
export const typeKey = (label: string) => label.trim().toLowerCase();

/**
 * The form's checks, mirroring the hosted `validTypeInput`: a label of 1–40
 * characters once trimmed, a note of at most 200, no control character
 * (newlines included) in either or in the approver, and a whole number of days
 * from 1 to 3650. Lengths count UTF-16 units, as the server's `.length` does.
 * A new label may not repeat an existing type's key, so adding never replaces
 * a type the owner has not opened. `label` is checked only when adding.
 */
export function validateTypeDraft(
  draft: TypeDraft,
  adding: boolean,
  existing: readonly string[],
  t: Translate,
): TypeDraftErrors {
  const errors: TypeDraftErrors = {};
  if (adding) {
    const label = draft.label.trim();
    if (hasControl(draft.label)) errors.label = t("Remove line breaks and other control characters.");
    else if (label.length === 0) errors.label = t("Enter a name for this type.");
    else if (label.length > LABEL_MAX) errors.label = t("Use 40 characters or fewer.");
    // AOS-590: the key travels as one URL path segment, so the server refuses
    // a name of only dots or one with a slash, as these do.
    else if (/^\.+$/.test(label)) errors.label = t("Use a name that isn’t only dots.");
    else if (/[/\\]/.test(label)) errors.label = t("Use a name without “/” or “\\”.");
    else if (existing.some((key) => typeKey(key) === typeKey(label)))
      errors.label = t("This type already exists. Edit it from the list instead.");
  }
  if (hasControl(draft.approver) || draft.approver.trim().length > APPROVER_MAX)
    errors.approver = t("Choose an approver from the list.");
  if (hasControl(draft.recipientNote)) errors.recipientNote = t("Remove line breaks and other control characters.");
  else if (draft.recipientNote.length > NOTE_MAX) errors.recipientNote = t("Use 200 characters or fewer.");
  const days = draft.archiveAfterDays.trim();
  if (!/^\d+$/.test(days) || Number(days) < 1 || Number(days) > DAYS_MAX)
    errors.archiveAfterDays = t("Enter a whole number of days from 1 to 3650.");
  return errors;
}

/** The four preference fields `setType` sends. Call only on a valid draft. */
export function draftInput(draft: TypeDraft): DocumentTypeInput {
  return {
    requireApproval: draft.requireApproval,
    approver: draft.approver.trim() === "" ? null : draft.approver.trim(),
    recipientNote: draft.recipientNote,
    archiveAfterDays: Number(draft.archiveAfterDays.trim()),
  };
}

/** The refusals every type write can meet, before its own fallback. */
function sharedFailure(code: string | null, t: Translate): string | null {
  if (code === "owner_only") return t("Only the workspace owner can change document types.");
  if (code === "owner_required") return t("Only the workspace’s own members can change document types.");
  if (code === "membership_changed") return t("Your access changed. Reload the page and try again.");
  if (code === "capability_unavailable")
    return t("The workspace’s member list couldn’t be read just now, so nothing was changed. Try again later.");
  return null;
}

export function confirmFailure(code: string | null, t: Translate): string {
  if (code === "conflict") return t("This type changed since you read it. Review the current values, then confirm.");
  if (code === "not_found") return t("This type no longer exists.");
  if (code === "approver_unavailable")
    return t("This type’s approver is no longer a member. Edit the type to choose another approver.");
  return sharedFailure(code, t) ?? t("Couldn’t confirm this type. Try again.");
}

/** A type write answered `not_found`: the board no longer serves the lifecycle. */
export const LIFECYCLE_GONE = "Document review isn’t available on this workspace any more.";

export function saveFailure(code: string | null, t: Translate): string {
  if (code === "invalid_request") return t("The board refused these values. Check each field and try again.");
  if (code === "not_found") return t(LIFECYCLE_GONE);
  return sharedFailure(code, t) ?? t("Couldn’t save this type. Try again.");
}

/** Roster rows by subject id; `null` when the roster could not be read (unknown). */
export type Roster = { members: TeamMember[] } | null;

export function memberLabel(member: TeamMember, t: Translate): string {
  return member.name.trim() || member.email || t("Member");
}

/** The approver as a person can read it. */
export function approverText(approver: string | null, roster: Roster, t: Translate): string {
  if (approver === null) return t("Workspace owner");
  if (roster === null) return approver;
  const member = roster.members.find((row) => row.userId === approver);
  return member ? memberLabel(member, t) : t("No longer a member");
}

export function daysText(days: number, t: Translate): string {
  return days === 1 ? t("1 day after delivery") : t("{days} days after delivery").replace("{days}", () => String(days));
}

/** A form's fields from a type, or from the baseline for a new one. */
export function seedTypeDraft(from: DocumentType | DocumentBaseline, label: string): TypeDraft {
  return {
    label,
    requireApproval: from.requireApproval,
    approver: from.approver ?? "",
    recipientNote: from.recipientNote,
    archiveAfterDays: String(from.archiveAfterDays),
  };
}
