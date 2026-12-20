import { useEffect } from "react";
import { ApiError, errorMessage } from "../../../lib/apiError";
import { privateFetch, withPrivateOperation } from "../../../lib/privateSession";
import { sessionHeaders } from "../../../lib/sessionKey";
import type { ToastMsg } from "../../../ui/Toast";

export type Translate = (english: string) => string;
export type FormatDate = (value: string, options?: Intl.DateTimeFormatOptions) => string;
export type Role = "owner" | "member";
export type ProjectRole = "owner" | "member" | "viewer";
export type InviteProjectGrant = { project: string; role: ProjectRole };
export type InviteProjectOption = { key: string; name?: string | null };

export type Member = {
  userId: string;
  name: string;
  /** Only an owner's roster carries addresses. */
  email?: string;
  role: Role;
  joinedAt: string;
};

export type Invite = {
  id: string;
  email: string;
  role: Role;
  expiresAt: string;
  /** Set by the board when the last email was refused or unconfirmed. */
  emailStatus?: "failed" | "uncertain";
  projectGrants: InviteProjectGrant[];
};

export type Drawer =
  | { kind: "member"; id: string }
  | { kind: "invite"; id: string }
  | { kind: "newInvite" }
  | { kind: "buySeats"; returnToInvite: boolean }
  | { kind: "reduceSeats" };

/** One drawer at a time. The token names this opening, so a write that started
 *  under an earlier one cannot close the drawer in use now. */
export type OpenDrawer = { drawer: Drawer; token: number };

export type ToastKind = ToastMsg["kind"];

export const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;

export function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function isRole(value: unknown): value is Role {
  return value === "owner" || value === "member";
}

export function isProjectRole(value: unknown): value is ProjectRole {
  return value === "owner" || value === "member" || value === "viewer";
}

export function parseInviteProjectGrants(raw: unknown): InviteProjectGrant[] {
  if (!Array.isArray(raw)) return [];
  const seen = new Set<string>();
  const grants: InviteProjectGrant[] = [];
  for (const item of raw) {
    if (!isRecord(item)) continue;
    const project = typeof item.project === "string" ? item.project.trim() : "";
    if (!project || seen.has(project) || !isProjectRole(item.role)) continue;
    seen.add(project);
    grants.push({ project, role: item.role });
  }
  return grants;
}

export function projectRoleLabel(role: ProjectRole, t: Translate): string {
  if (role === "owner") return t("Project Owner");
  if (role === "viewer") return t("Viewer");
  return t("Member");
}

export function projectDisplayName(projectKey: string, projectNames: ReadonlyMap<string, string>): string {
  return projectNames.get(projectKey) ?? projectKey;
}

/** The refusal's code, whether the board nested it under `error` or not. */
export function codeOf(body: unknown): string | undefined {
  if (!isRecord(body)) return undefined;
  if (typeof body.code === "string") return body.code;
  const error = body.error;
  if (!isRecord(error)) return undefined;
  return typeof error.code === "string" ? error.code : undefined;
}

export function refused(parsed: unknown, response: Response): ApiError {
  return new ApiError(errorMessage(parsed, `${response.status} ${response.statusText}`), response.status, {
    code: codeOf(parsed),
  });
}

export async function boardRead(path: string, signal?: AbortSignal): Promise<unknown> {
  return withPrivateOperation(async (operation) => {
    const response = await privateFetch(path, { headers: sessionHeaders() }, operation);
    const parsed: unknown = await response.json().catch(() => null);
    operation.assertCurrent();
    if (!response.ok) throw refused(parsed, response);
    return parsed;
  }, signal);
}

export async function boardWrite(path: string, body: object): Promise<unknown> {
  return withPrivateOperation(async (operation) => {
    const response = await privateFetch(
      path,
      {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "X-Cadence-Board": "1",
          ...sessionHeaders(),
        },
        body: JSON.stringify(body),
      },
      operation,
    );
    const parsed: unknown = await response.json().catch(() => null);
    operation.assertCurrent();
    if (!response.ok) throw refused(parsed, response);
    // A write's answer is its receipt: unreadable bytes prove nothing happened to
    // the record, so no caller may report success from them.
    if (parsed === null)
      throw new ApiError("The board answered without a readable receipt.", response.status);
    return parsed;
  });
}

export function parseMember(value: unknown): Member {
  if (!isRecord(value)) throw new Error("unexpected member row");
  const role = value.role;
  if (typeof value.userId !== "string" || typeof value.joinedAt !== "string" || !isRole(role))
    throw new Error("unexpected member row");
  return {
    userId: value.userId,
    name: typeof value.name === "string" ? value.name : "",
    email: typeof value.email === "string" ? value.email : undefined,
    role,
    joinedAt: value.joinedAt,
  };
}

export function parseMembers(payload: unknown): Member[] {
  if (!isRecord(payload) || !Array.isArray(payload.members)) throw new Error("unexpected roster");
  return payload.members.map(parseMember);
}

export function parseInvite(value: unknown): Invite {
  if (!isRecord(value)) throw new Error("unexpected invite row");
  const role = value.role;
  if (
    typeof value.id !== "string" ||
    typeof value.email !== "string" ||
    typeof value.expiresAt !== "string" ||
    !isRole(role)
  )
    throw new Error("unexpected invite row");
  // An older board sends no outcome; anything unrecognised is no known problem.
  const emailStatus =
    value.emailStatus === "failed" || value.emailStatus === "uncertain" ? value.emailStatus : undefined;
  const projectGrants = parseInviteProjectGrants(value.project_grants);
  return {
    id: value.id,
    email: value.email,
    role,
    expiresAt: value.expiresAt,
    ...(emailStatus ? { emailStatus } : {}),
    projectGrants,
  };
}

export function parseInvites(payload: unknown): Invite[] {
  if (!isRecord(payload) || !Array.isArray(payload.invites)) throw new Error("unexpected invites");
  return payload.invites.map(parseInvite);
}

export function parseInvitePayload(payload: unknown): Invite {
  if (!isRecord(payload)) throw new Error("unexpected invite");
  return parseInvite(payload.invite);
}

export function joinedText(iso: string, formatDate: FormatDate): string | null {
  if (Number.isNaN(new Date(iso).getTime())) return null;
  return formatDate(iso, { year: "numeric", month: "short", day: "numeric", timeZone: "UTC" });
}

export function expiryText(iso: string, formatDate: FormatDate): string | null {
  if (Number.isNaN(new Date(iso).getTime())) return null;
  return formatDate(iso, { day: "numeric", month: "short", timeZone: "UTC" });
}

export function initials(name: string, email?: string): string {
  const source = name.trim() || email?.trim() || "";
  const words = source.split(/\s+/).filter(Boolean);
  if (words.length === 0) return "?";
  return words
    .slice(0, 2)
    .map((word) => Array.from(word)[0] ?? "")
    .join("")
    .toUpperCase();
}

export function displayName(member: Pick<Member, "name" | "email">, t: Translate): string {
  return member.name.trim() || member.email || t("Member");
}

export function roleName(role: Role, t: Translate): string {
  return role === "owner" ? t("Owner") : t("Member");
}

export function roleLine(role: Role, expiresAt: string | null, t: Translate): string {
  const expiry = expiresAt ? t("Expires {date}").replace("{date}", () => expiresAt) : null;
  return [roleName(role, t), expiry].filter((part): part is string => part !== null).join(" · ");
}

/** The refusals every Members write can meet, before its own fallback. */
export function sharedFailure(error: unknown, t: Translate): string | null {
  if (!(error instanceof ApiError)) return null;
  if (error.code === "forbidden" || error.code === "owner_required")
    return t("Only a workspace owner can manage members.");
  if (error.code === "membership_changed")
    return t("Your access changed. Reload the page and try again.");
  return null;
}

export function roleFailure(error: unknown, t: Translate): string {
  const code = error instanceof ApiError ? error.code : null;
  if (code === "last_owner") return t("The last owner can’t be changed. Make someone else an owner first.");
  if (code === "not_found") return t("That person is no longer a member. Refresh and try again.");
  return sharedFailure(error, t) ?? t("Couldn’t save the role. Try again.");
}

export function removeFailure(error: unknown, t: Translate): string {
  const code = error instanceof ApiError ? error.code : null;
  if (code === "last_owner") return t("The last owner can’t be removed.");
  if (code === "not_found") return t("That person is no longer a member. Refresh and try again.");
  return sharedFailure(error, t) ?? t("Couldn’t remove this member. Try again.");
}

export function inviteFieldFailure(code: string | undefined, t: Translate): string | null {
  if (code === "member_exists") return t("This address is already a member.");
  if (code === "invite_pending") return t("This address already has a pending invite. Resend or revoke it instead.");
  if (code === "validation_failed") return t("Enter a valid email address.");
  return null;
}

export function inviteFailure(error: unknown, t: Translate): string {
  const code = error instanceof ApiError ? error.code : null;
  if (code === "invite_email_failed") return t("The invitation email was refused. Nothing was sent — try again.");
  if (code === "invite_email_uncertain") return t("We couldn’t confirm the invitation email was sent.");
  return sharedFailure(error, t) ?? t("Couldn’t send the invite. Try again.");
}

export function revokeFailure(error: unknown, t: Translate): string {
  const code = error instanceof ApiError ? error.code : null;
  if (code === "not_found") return t("This invite is no longer pending. Refresh and try again.");
  return sharedFailure(error, t) ?? t("Couldn’t revoke this invite. Try again.");
}

/** Escape cancels an in-drawer confirmation before the drawer's own Escape closes it. */
export function useConfirmEscape(active: boolean, cancel: () => void): void {
  useEffect(() => {
    if (!active) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      cancel();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [active, cancel]);
}
