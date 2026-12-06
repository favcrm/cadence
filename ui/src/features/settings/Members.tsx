import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { ApiError, errorMessage } from "../../lib/apiError";
import { useLocale, useTranslate } from "../../lib/locale";
import { onPrivateSessionReset, privateFetch, withPrivateOperation } from "../../lib/privateSession";
import { sessionHeaders } from "../../lib/sessionKey";
import Button from "../../ui/Button";
import PageState from "../../ui/PageState";
import Select from "../../ui/Select";
import Toast, { type ToastMsg } from "../../ui/Toast";
import DrawerShell from "../app-shell/shared/DrawerShell";
import type { Viewer } from "../projects/work";
import {
  formatCredits,
  formatUsdFromMinor,
  formatUsdFromScaled,
  minimumAddonSeats,
  parseSeatChangeResult,
  parseSeatPool,
  safeStripeCheckoutUrl,
  seatPoolUsagePercent,
  type SeatChangeResult,
  type SeatPool,
} from "./membersSeatPool";
import "./settings-layout.css";
import "./members.css";

/**
 * CAD-2115 Settings → Members on a hosted board.
 *
 * The roster is the board's `/api/team/*` surface: `/members` answers every
 * member, with addresses only to an owner; `/invites` and every write answer an
 * owner alone. So ownership is read from the board's own proof (`viewer`), and
 * each write is still the server's decision. A member sees the roster with no
 * controls; the server refuses a direct write whatever this page renders.
 *
 * The invite email outcome is part of the invite wire shape: the board keeps
 * `emailStatus` on a pending invite that was refused or whose delivery is
 * unconfirmed, so the row is flagged here for every owner, not only the one who
 * sent it.
 */

type Translate = (english: string) => string;
type FormatDate = (value: string, options?: Intl.DateTimeFormatOptions) => string;
type Role = "owner" | "member";
export type ProjectRole = "owner" | "member" | "viewer";
export type InviteProjectGrant = { project: string; role: ProjectRole };
export type InviteProjectOption = { key: string; name?: string | null };

type Member = {
  userId: string;
  name: string;
  /** Only an owner's roster carries addresses. */
  email?: string;
  role: Role;
  joinedAt: string;
};

type Invite = {
  id: string;
  email: string;
  role: Role;
  expiresAt: string;
  /** Set by the board when the last email was refused or unconfirmed. */
  emailStatus?: "failed" | "uncertain";
  projectGrants: InviteProjectGrant[];
};

type Drawer =
  | { kind: "member"; id: string }
  | { kind: "invite"; id: string }
  | { kind: "newInvite" }
  | { kind: "buySeats"; returnToInvite: boolean }
  | { kind: "reduceSeats" };

/** One drawer at a time. The token names this opening, so a write that started
 *  under an earlier one cannot close the drawer in use now. */
type OpenDrawer = { drawer: Drawer; token: number };

type ToastKind = ToastMsg["kind"];

const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function isRole(value: unknown): value is Role {
  return value === "owner" || value === "member";
}

function isProjectRole(value: unknown): value is ProjectRole {
  return value === "owner" || value === "member" || value === "viewer";
}

function parseInviteProjectGrants(raw: unknown): InviteProjectGrant[] {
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

function projectRoleLabel(role: ProjectRole, t: Translate): string {
  if (role === "owner") return t("Project Owner");
  if (role === "viewer") return t("Viewer");
  return t("Member");
}

function projectDisplayName(projectKey: string, projectNames: ReadonlyMap<string, string>): string {
  return projectNames.get(projectKey) ?? projectKey;
}

/** The refusal's code, whether the board nested it under `error` or not. */
function codeOf(body: unknown): string | undefined {
  if (!isRecord(body)) return undefined;
  if (typeof body.code === "string") return body.code;
  const error = body.error;
  if (!isRecord(error)) return undefined;
  return typeof error.code === "string" ? error.code : undefined;
}

function refused(parsed: unknown, response: Response): ApiError {
  return new ApiError(errorMessage(parsed, `${response.status} ${response.statusText}`), response.status, {
    code: codeOf(parsed),
  });
}

async function boardRead(path: string, signal?: AbortSignal): Promise<unknown> {
  return withPrivateOperation(async (operation) => {
    const response = await privateFetch(path, { headers: sessionHeaders() }, operation);
    const parsed: unknown = await response.json().catch(() => null);
    operation.assertCurrent();
    if (!response.ok) throw refused(parsed, response);
    return parsed;
  }, signal);
}

async function boardWrite(path: string, body: object): Promise<unknown> {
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

function parseMember(value: unknown): Member {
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

function parseMembers(payload: unknown): Member[] {
  if (!isRecord(payload) || !Array.isArray(payload.members)) throw new Error("unexpected roster");
  return payload.members.map(parseMember);
}

function parseInvite(value: unknown): Invite {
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

function parseInvites(payload: unknown): Invite[] {
  if (!isRecord(payload) || !Array.isArray(payload.invites)) throw new Error("unexpected invites");
  return payload.invites.map(parseInvite);
}

function parseInvitePayload(payload: unknown): Invite {
  if (!isRecord(payload)) throw new Error("unexpected invite");
  return parseInvite(payload.invite);
}

function joinedText(iso: string, formatDate: FormatDate): string | null {
  if (Number.isNaN(new Date(iso).getTime())) return null;
  return formatDate(iso, { year: "numeric", month: "short", day: "numeric", timeZone: "UTC" });
}

function expiryText(iso: string, formatDate: FormatDate): string | null {
  if (Number.isNaN(new Date(iso).getTime())) return null;
  return formatDate(iso, { day: "numeric", month: "short", timeZone: "UTC" });
}

function initials(name: string, email?: string): string {
  const source = name.trim() || email?.trim() || "";
  const words = source.split(/\s+/).filter(Boolean);
  if (words.length === 0) return "?";
  return words
    .slice(0, 2)
    .map((word) => Array.from(word)[0] ?? "")
    .join("")
    .toUpperCase();
}

function displayName(member: Pick<Member, "name" | "email">, t: Translate): string {
  return member.name.trim() || member.email || t("Member");
}

function roleName(role: Role, t: Translate): string {
  return role === "owner" ? t("Owner") : t("Member");
}

function roleLine(role: Role, expiresAt: string | null, t: Translate): string {
  const expiry = expiresAt ? t("Expires {date}").replace("{date}", () => expiresAt) : null;
  return [roleName(role, t), expiry].filter((part): part is string => part !== null).join(" · ");
}


/** The refusals every Members write can meet, before its own fallback. */
function sharedFailure(error: unknown, t: Translate): string | null {
  if (!(error instanceof ApiError)) return null;
  if (error.code === "forbidden" || error.code === "owner_required")
    return t("Only a workspace owner can manage members.");
  if (error.code === "membership_changed")
    return t("Your access changed. Reload the page and try again.");
  return null;
}

function roleFailure(error: unknown, t: Translate): string {
  const code = error instanceof ApiError ? error.code : null;
  if (code === "last_owner") return t("The last owner can’t be changed. Make someone else an owner first.");
  if (code === "not_found") return t("That person is no longer a member. Refresh and try again.");
  return sharedFailure(error, t) ?? t("Couldn’t save the role. Try again.");
}

function removeFailure(error: unknown, t: Translate): string {
  const code = error instanceof ApiError ? error.code : null;
  if (code === "last_owner") return t("The last owner can’t be removed.");
  if (code === "not_found") return t("That person is no longer a member. Refresh and try again.");
  return sharedFailure(error, t) ?? t("Couldn’t remove this member. Try again.");
}

function inviteFieldFailure(code: string | undefined, t: Translate): string | null {
  if (code === "member_exists") return t("This address is already a member.");
  if (code === "invite_pending") return t("This address already has a pending invite. Resend or revoke it instead.");
  if (code === "validation_failed") return t("Enter a valid email address.");
  return null;
}

function inviteFailure(error: unknown, t: Translate): string {
  const code = error instanceof ApiError ? error.code : null;
  if (code === "invite_email_failed") return t("The invitation email was refused. Nothing was sent — try again.");
  if (code === "invite_email_uncertain") return t("We couldn’t confirm the invitation email was sent.");
  return sharedFailure(error, t) ?? t("Couldn’t send the invite. Try again.");
}

function revokeFailure(error: unknown, t: Translate): string {
  const code = error instanceof ApiError ? error.code : null;
  if (code === "not_found") return t("This invite is no longer pending. Refresh and try again.");
  return sharedFailure(error, t) ?? t("Couldn’t revoke this invite. Try again.");
}

/** Escape cancels an in-drawer confirmation before the drawer's own Escape closes it. */
function useConfirmEscape(active: boolean, cancel: () => void): void {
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

export default function Members({
  viewer,
  projects = [],
}: {
  viewer: Viewer;
  projects?: readonly InviteProjectOption[];
}) {
  const t = useTranslate();
  const { formatDate } = useLocale();
  const canManage = viewer.operator === true && !viewer.readOnly;
  const normalizedProjects = useMemo(() => {
    const seen = new Set<string>();
    const list: Array<{ key: string; name: string }> = [];
    for (const item of projects) {
      const key = item.key.trim();
      if (!key || seen.has(key)) continue;
      seen.add(key);
      list.push({ key, name: item.name?.trim() || key });
    }
    return list;
  }, [projects]);
  const projectNames = useMemo(
    () => new Map<string, string>(normalizedProjects.map((project) => [project.key, project.name])),
    [normalizedProjects],
  );
  const [members, setMembers] = useState<Member[] | null>(null);
  const [invites, setInvites] = useState<Invite[] | null>(null);
  const [seatPool, setSeatPool] = useState<SeatPool | null>(null);
  const [loading, setLoading] = useState(true);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [query, setQuery] = useState("");
  const [open, setOpenState] = useState<OpenDrawer | null>(null);
  const openSeq = useRef(0);
  // The opening that is live now, readable from a write that started earlier.
  // It is set with the state, never after the commit, so a write answering in
  // between still sees the opening that replaced its own.
  const openRef = useRef<OpenDrawer | null>(null);
  const setOpen = useCallback((next: OpenDrawer | null) => {
    openRef.current = next;
    setOpenState(next);
  }, []);
  const showDrawer = useCallback((drawer: Drawer) => {
    setOpen({ drawer, token: ++openSeq.current });
  }, []);
  const [toast, setToast] = useState<ToastMsg | null>(null);
  const toastTimer = useRef(0);
  const inviteButton = useRef<HTMLButtonElement | null>(null);
  const searchField = useRef<HTMLInputElement | null>(null);
  const focusInvite = useRef(false);
  const focusRecord = useRef<string | null>(null);

  const say = useCallback((kind: ToastKind, text: string) => {
    setToast({ kind, text });
    window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), 4200);
  }, []);

  useEffect(() => () => window.clearTimeout(toastTimer.current), []);
  useEffect(() => onPrivateSessionReset(() => {
    setMembers(null);
    setInvites(null);
    setSeatPool(null);
    setOpen(null);
    setToast(null);
    setQuery("");
  }), []);

  const readSeq = useRef(0);
  const refresh = useCallback(
    async (signal?: AbortSignal) => {
      // A post-write read can land after a newer one; only the latest commits.
      const seq = ++readSeq.current;
      setLoading(true);
      setFailed(false);
      try {
        const [roster, pending, pool] = await Promise.all([
          boardRead("/api/team/members", signal).then(parseMembers),
          canManage ? boardRead("/api/team/invites", signal).then(parseInvites) : Promise.resolve<Invite[]>([]),
          boardRead("/api/team/seat-pool", signal)
            .then(parseSeatPool)
            .catch((error) => {
              if (signal?.aborted || (error instanceof DOMException && error.name === "AbortError")) {
                throw error;
              }
              return null;
            }),
        ]);
        if (signal?.aborted || seq !== readSeq.current) return;
        setMembers(roster);
        setInvites(pending);
        setSeatPool(pool);
      } catch (error) {
        if (signal?.aborted || (error instanceof DOMException && error.name === "AbortError")) return;
        if (seq !== readSeq.current) return;
        setFailed(true);
      } finally {
        if (!signal?.aborted && seq === readSeq.current) setLoading(false);
      }
    },
    [canManage],
  );

  useEffect(() => {
    if (viewer.operator === null) return;
    const controller = new AbortController();
    void refresh(controller.signal);
    return () => controller.abort();
  }, [viewer.operator, refresh, attempt]);

  /**
   * Close the drawer only if it is still the opening that asked. A write can
   * resolve after its drawer was closed or reopened; it must not dismiss the
   * drawer the person is using now.
   */
  const closeDrawer = useCallback((token?: number) => {
    const current = openRef.current;
    if (token !== undefined && token !== current?.token) return;
    const owner = current?.drawer ?? null;
    const invite = focusInvite.current || (owner !== null && owner.kind !== "member");
    const record = focusRecord.current ?? (owner?.kind === "member" ? owner.id : null);
    focusInvite.current = false;
    focusRecord.current = null;
    setOpen(null);
    window.setTimeout(() => {
      if (record !== null) {
        const row = Array.from(document.querySelectorAll<HTMLElement>("[data-record-id]")).find(
          (element) => element.getAttribute("data-record-id") === record,
        );
        if (row) {
          row.focus();
          return;
        }
      }
      if (invite || record !== null) inviteButton.current?.focus();
    }, 80);
  }, []);

  const visible = useMemo(() => {
    const roster = members ?? [];
    const needle = query.trim().toLowerCase();
    if (!needle) return roster;
    return roster.filter((member) => `${member.name} ${member.email ?? ""}`.toLowerCase().includes(needle));
  }, [members, query]);

  const soleOwner = useCallback(
    (member: Member) => member.role === "owner" && (members ?? []).filter((row) => row.role === "owner").length === 1,
    [members],
  );

  const memberSaved = (updated: Member) => {
    setMembers((previous) =>
      previous ? previous.map((member) => (member.userId === updated.userId ? updated : member)) : previous,
    );
    focusRecord.current = updated.userId;
    void refresh();
    say("ok", t("Role updated for {name}.").replace("{name}", () => displayName(updated, t)));
  };

  const memberRemoved = (removed: Member) => {
    setMembers((previous) => (previous ? previous.filter((member) => member.userId !== removed.userId) : previous));
    focusRecord.current = null;
    focusInvite.current = true;
    void refresh();
    say("ok", t("{name} removed.").replace("{name}", () => displayName(removed, t)));
  };

  const inviteSent = (invite: Invite) => {
    setInvites((previous) =>
      previous ? [...previous.filter((row) => row.email !== invite.email), invite] : previous,
    );
    void refresh();
    say("ok", t("Invite sent."));
  };

  const inviteResent = (invite: Invite) => {
    setInvites((previous) =>
      previous ? [...previous.filter((row) => row.email !== invite.email), invite] : previous,
    );
    void refresh();
    say("ok", t("Invite sent again."));
  };

  /**
   * The board keeps a refused or unconfirmed invite pending and stamped, so a
   * reload shows the same flagged row to every owner. Refresh, then say why.
   */
  const inviteUndelivered = (failed: boolean) => {
    void refresh();
    say("warn", failed ? t("The invitation email was refused. Nothing was sent — try again.") : t("We couldn’t confirm the invitation email was sent."));
  };

  const inviteRevoked = (invite: Invite) => {
    setInvites((previous) => (previous ? previous.filter((row) => row.id !== invite.id) : previous));
    focusInvite.current = true;
    void refresh();
    say("ok", t("Invite revoked."));
  };

  const seatsPurchased = (result: SeatChangeResult, returnToInvite: boolean) => {
    void refresh();
    const credits = result.proratedCredit ? formatCredits(result.proratedCredit) : null;
    say(
      "ok",
      credits
        ? t("Seats updated (+{credits} pooled credits added).").replace("{credits}", () => credits)
        : t("Seats updated."),
    );
    if (returnToInvite) {
      showDrawer({ kind: "newInvite" });
    }
  };

  const seatReductionScheduled = (result: SeatChangeResult) => {
    void refresh();
    const dateLabel =
      result.effectiveAt !== null
        ? formatDate(new Date(result.effectiveAt * 1000).toISOString(), {
            month: "short",
            day: "numeric",
            year: "numeric",
            timeZone: "UTC",
          })
        : null;
    say(
      "ok",
      dateLabel
        ? t("Seat reduction scheduled for {date}.").replace("{date}", () => dateLabel)
        : t("Seat reduction scheduled for next renewal."),
    );
  };

  const opened = open?.drawer ?? null;
  const openMember =
    opened?.kind === "member" ? members?.find((member) => member.userId === opened.id) ?? null : null;
  const openInvite =
    opened?.kind === "invite" ? invites?.find((invite) => invite.id === opened.id) ?? null : null;

  const memberRow = (member: Member) => {
    const name = displayName(member, t);
    const line = [member.email, roleName(member.role, t)].filter((part): part is string => Boolean(part)).join(" · ");
    const body = (
      <>
        <span className="members-avatar" aria-hidden="true">
          {initials(member.name, member.email)}
        </span>
        <span className="settings-row-text">
          <b>{name}</b>
          <small>{line}</small>
        </span>
      </>
    );
    return canManage ? (
      <button
        type="button"
        className="settings-row"
        data-record-id={member.userId}
        onClick={() => showDrawer({ kind: "member", id: member.userId })}
      >
        {body}
      </button>
    ) : (
      <div className="settings-row">{body}</div>
    );
  };

  return (
    <section className="members-page" aria-labelledby="members-title" aria-busy={loading || undefined}>
      <header className="members-heading">
        <div>
          <h1 id="members-title">{t("Members")}</h1>
          <p>{t("People in this workspace.")}</p>
        </div>
        {canManage && members !== null && (
          <button
            ref={inviteButton}
            type="button"
            className="settings-quiet members-invite"
            onClick={() => showDrawer({ kind: "newInvite" })}
          >
            <span aria-hidden="true">+</span>
            {t("Invite")}
          </button>
        )}
      </header>

      {viewer.operator === null ? (
        <PageState title={viewer.access === "unavailable" ? t("Access could not be confirmed") : t("Checking access…")}>
          {viewer.access === "unavailable" ? (
            <>
              {t("The board's access check did not answer, so members stay closed.")}{" "}
              {viewer.onRetryAccess && (
                <Button size="sm" onClick={viewer.onRetryAccess}>
                  {t("Retry access check")}
                </Button>
              )}
            </>
          ) : (
            t("Checking whether this session may manage members…")
          )}
        </PageState>
      ) : loading && members === null ? (
        <div className="settings-rows" role="status" aria-label={t("Loading members…")}>
          {[0, 1, 2, 3].map((row) => (
            <div className="settings-row" key={row} aria-hidden="true">
              <span className="members-skel members-skel-avatar" />
              <span className="settings-row-text">
                <span className="members-skel" style={{ width: `${40 - row * 5}%` }} />
                <span className="members-skel" style={{ width: `${58 - row * 5}%` }} />
              </span>
            </div>
          ))}
        </div>
      ) : failed && members === null ? (
        <div className="members-error" role="alert">
          <span>{t("Couldn’t load members.")}</span>
          <Button size="sm" onClick={() => setAttempt((count) => count + 1)}>
            {t("Retry")}
          </Button>
        </div>
      ) : (
        <>
          {seatPool && (
            <SeatPoolCard
              seatPool={seatPool}
              canManage={canManage}
              onBuySeats={() => showDrawer({ kind: "buySeats", returnToInvite: false })}
              onReduceSeats={() => showDrawer({ kind: "reduceSeats" })}
            />
          )}

          <div className="members-search-row">
            <input
              ref={searchField}
              className="field members-search"
              type="search"
              value={query}
              placeholder={t("Search members")}
              aria-label={t("Search members")}
              onChange={(event) => setQuery(event.target.value)}
            />
          </div>

          {failed && (
            <div className="members-error" role="alert">
              <span>{t("Couldn’t refresh this list, so it may be out of date.")}</span>
              <Button size="sm" onClick={() => setAttempt((count) => count + 1)}>
                {t("Retry")}
              </Button>
            </div>
          )}

          {members !== null && members.length === 0 && (
            <div className="settings-rows">
              <div className="members-empty">
                <p className="members-empty-title">{t("No members yet.")}</p>
              </div>
            </div>
          )}

          {visible.length > 0 && (
            <ul className="settings-rows" aria-label={t("Members")}>
              {visible.map((member) => (
                <li key={member.userId}>{memberRow(member)}</li>
              ))}
            </ul>
          )}

          {members !== null && members.length > 0 && visible.length === 0 && (
            <div className="settings-rows">
              <div className="members-empty">
                <p className="members-empty-title">
                  {t("No one matches “{query}”").replace("{query}", () => query.trim())}
                </p>
                <button
                  type="button"
                  className="settings-quiet members-clear"
                  onClick={() => {
                    setQuery("");
                    searchField.current?.focus();
                  }}
                >
                  {t("Clear search")}
                </button>
              </div>
            </div>
          )}

          {canManage && invites !== null && invites.length > 0 && (
            <section className="members-group" aria-labelledby="members-pending">
              <p className="members-group-label" id="members-pending">
                {t("Pending invites")} <span className="members-count">{invites.length}</span>
              </p>
              <ul className="settings-rows" aria-label={t("Pending invites")}>
                {invites.map((invite) => (
                  <li key={invite.id}>
                    <button
                      type="button"
                      className="settings-row"
                      data-record-id={invite.id}
                      onClick={() => showDrawer({ kind: "invite", id: invite.id })}
                    >
                      <span className="settings-row-text">
                        <b>{invite.email}</b>
                        <small>{roleLine(invite.role, expiryText(invite.expiresAt, formatDate), t)}</small>
                        {invite.projectGrants.length > 0 && (
                          <span className="members-project-chips">
                            {invite.projectGrants.slice(0, 2).map((grant) => (
                              <span key={grant.project} className="members-project-chip">
                                <span className="members-project-chip-name">
                                  {projectDisplayName(grant.project, projectNames)}
                                </span>
                                <span className="members-project-chip-role">
                                  {projectRoleLabel(grant.role, t)}
                                </span>
                              </span>
                            ))}
                            {invite.projectGrants.length > 2 && (
                              <span className="members-project-chip-more">
                                {t("+{count} more").replace("{count}", () =>
                                  String(invite.projectGrants.length - 2),
                                )}
                              </span>
                            )}
                          </span>
                        )}
                      </span>
                      {invite.emailStatus && (
                        <span className="chip bg-warn/10 text-warn">
                          {invite.emailStatus === "failed" ? t("Not sent") : t("May not have arrived")}
                        </span>
                      )}
                    </button>
                  </li>
                ))}
              </ul>
            </section>
          )}

          {canManage && members !== null && members.length === 1 && invites !== null && invites.length === 0 && !query.trim() && (
            <p className="members-hint">
              {t("It’s just you so far. Invited people don’t need to install anything.")}
            </p>
          )}

        </>
      )}

      {canManage && openMember && (
        <MemberDrawer
          key={open?.token}
          member={openMember}
          soleOwner={soleOwner(openMember)}
          onClose={() => closeDrawer(open?.token)}
          onSaved={memberSaved}
          onRemoved={memberRemoved}
        />
      )}

      {canManage && openInvite && (
        <InviteDrawer
          key={open?.token}
          invite={openInvite}
          projectNames={projectNames}
          onClose={() => closeDrawer(open?.token)}
          onRevoked={inviteRevoked}
          onResent={inviteResent}
          onUndelivered={inviteUndelivered}
          onRefresh={() => void refresh()}
        />
      )}

      {canManage && open?.drawer.kind === "newInvite" && (
        <NewInviteModal
          key={open.token}
          projects={normalizedProjects}
          projectNames={projectNames}
          seatPool={seatPool}
          onClose={() => closeDrawer(open.token)}
          onSent={inviteSent}
          onUndelivered={inviteUndelivered}
          onBuySeats={() => showDrawer({ kind: "buySeats", returnToInvite: true })}
          onRefresh={() => void refresh()}
        />
      )}

      {canManage && open?.drawer.kind === "buySeats" && seatPool && (
        <BuySeatsModal
          key={open.token}
          seatPool={seatPool}
          returnToInvite={open.drawer.returnToInvite}
          onClose={() => closeDrawer(open.token)}
          onPurchased={(result, returnToInvite) => {
            if (!returnToInvite) closeDrawer(open.token);
            seatsPurchased(result, returnToInvite);
          }}
          onRefresh={() => void refresh()}
        />
      )}

      {canManage && open?.drawer.kind === "reduceSeats" && seatPool && (
        <ReduceSeatsModal
          key={open.token}
          seatPool={seatPool}
          onClose={() => closeDrawer(open.token)}
          onScheduled={(result) => {
            closeDrawer(open.token);
            seatReductionScheduled(result);
          }}
        />
      )}

      <Toast msg={toast} />
    </section>
  );
}

function MemberDrawer({
  member,
  soleOwner,
  onClose,
  onSaved,
  onRemoved,
}: {
  member: Member;
  soleOwner: boolean;
  onClose: () => void;
  onSaved: (member: Member) => void;
  onRemoved: (member: Member) => void;
}) {
  const t = useTranslate();
  const { formatDate } = useLocale();
  const [role, setRole] = useState<Role>(member.role);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const name = displayName(member, t);
  const dirty = role !== member.role;
  const joined = joinedText(member.joinedAt, formatDate);

  useConfirmEscape(confirming, () => setConfirming(false));

  const save = async () => {
    if (!dirty || busy) return;
    setBusy(true);
    setError(null);
    try {
      const result = await boardWrite("/api/team/members/role", { user_id: member.userId, role });
      if (!isRecord(result)) throw new Error("unexpected role answer");
      const updated = parseMember(result.member);
      onSaved(updated);
      onClose();
    } catch (failure) {
      setError(roleFailure(failure, t));
    } finally {
      setBusy(false);
    }
  };

  const remove = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const result = await boardWrite("/api/team/members/remove", { user_id: member.userId });
      // The board names who it removed; anything else is not this removal.
      if (!isRecord(result) || result.removed !== member.userId)
        throw new Error("unexpected removal answer");
      onRemoved(member);
      onClose();
    } catch (failure) {
      setError(removeFailure(failure, t));
    } finally {
      setBusy(false);
    }
  };

  const body = (
    <div className="members-drawer">
      <dl className="members-dl">
        <dt>{t("Email")}</dt>
        <dd>{member.email ?? t("Not recorded")}</dd>
        <dt>{t("Joined")}</dt>
        <dd>
          {joined ? <time dateTime={member.joinedAt}>{joined}</time> : t("Not recorded")}
        </dd>
      </dl>

      {soleOwner ? (
        <div className="members-field">
          <p className="slabel">{t("Role")}</p>
          <p className="members-role-text">{t("Owner")}</p>
          <p className="members-field-note">{t("The only owner. Make someone else an owner before changing this.")}</p>
        </div>
      ) : (
        <div className="members-field">
          <label className="members-field-label" htmlFor="member-role">
            {t("Role")}
          </label>
          <Select
            id="member-role"
            full
            value={role}
            disabled={busy}
            aria-label={t("Role")}
            options={[
              { value: "member", label: t("Member: works on the board") },
              { value: "owner", label: t("Owner: also manages members and settings") },
            ]}
            onChange={(value) => setRole(value as Role)}
          />
        </div>
      )}

      {error && (
        <p className="members-field-error" role="alert">
          {error}
        </p>
      )}

      {!soleOwner && !confirming && (
        <button type="button" className="members-danger" onClick={() => setConfirming(true)}>
          {t("Remove from workspace")}
        </button>
      )}
    </div>
  );

  const foot = confirming ? (
    <div className="members-confirm">
      <span className="members-confirm-text">
        {t("Remove {name}? They lose access straight away. Their work stays on the board.").replace(
          "{name}",
          () => name,
        )}
      </span>
      <div className="members-confirm-actions">
        <Button variant="ghost" size="sm" disabled={busy} onClick={() => setConfirming(false)}>
          {t("Cancel")}
        </Button>
        <Button variant="danger" size="sm" loading={busy} onClick={() => void remove()}>
          {t("Remove")}
        </Button>
      </div>
    </div>
  ) : dirty ? (
    <div className="members-foot-actions">
      <Button variant="ghost" size="sm" disabled={busy} onClick={onClose}>
        {t("Discard")}
      </Button>
      <Button variant="primary" size="sm" loading={busy} onClick={() => void save()}>
        {busy ? t("Saving…") : t("Save")}
      </Button>
    </div>
  ) : null;

  return (
    <DrawerShell
      kind="member"
      scrim="board"
      modal
      trapFocus
      size="md"
      preventClose={busy}
      label={name}
      title={name}
      avatar={initials(member.name, member.email)}
      foot={foot}
      onClose={onClose}
    >
      {body}
    </DrawerShell>
  );
}

function InviteDrawer({
  invite,
  projectNames,
  onClose,
  onRevoked,
  onResent,
  onUndelivered,
  onRefresh,
}: {
  invite: Invite;
  projectNames: ReadonlyMap<string, string>;
  onClose: () => void;
  onRevoked: (invite: Invite) => void;
  onResent: (invite: Invite) => void;
  onUndelivered: (failed: boolean) => void;
  onRefresh: () => void;
}) {
  const t = useTranslate();
  const { formatDate } = useLocale();
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const expires = expiryText(invite.expiresAt, formatDate);

  useConfirmEscape(confirming, () => setConfirming(false));

  const resend = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const result = await boardWrite("/api/team/invites/resend", { invite_id: invite.id });
      const resent = parseInvitePayload(result);
      // The board stamps the outcome it recorded; a flagged row is not "sent".
      if (resent.emailStatus) {
        onUndelivered(resent.emailStatus === "failed");
        onClose();
        return;
      }
      onResent(resent);
      onClose();
    } catch (failure) {
      const code = failure instanceof ApiError ? failure.code : null;
      if (code === "invite_email_uncertain" || code === "invite_email_failed") {
        onUndelivered(code === "invite_email_failed");
        onClose();
        return;
      }
      // A refused resend retires the old link, so the row behind must reload.
      onRefresh();
      setError(inviteFailure(failure, t));
    } finally {
      setBusy(false);
    }
  };

  const revoke = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const result = await boardWrite("/api/team/invites/revoke", { invite_id: invite.id });
      // The board answers with the invite it retired; nothing else is a revoke.
      const receipt = isRecord(result) ? result.invite : undefined;
      if (!isRecord(receipt) || receipt.status !== "revoked")
        throw new Error("unexpected revoke answer");
      onRevoked(invite);
      onClose();
    } catch (failure) {
      setError(revokeFailure(failure, t));
    } finally {
      setBusy(false);
    }
  };

  const body = (
    <div className="members-drawer">
      <p className="members-lead">
        {invite.emailStatus === "failed"
          ? t("The invitation email was refused, so nothing reached them. Send it again.")
          : invite.emailStatus === "uncertain"
            ? t("The invite email may not have arrived. You can invite them again.")
            : t("They haven’t joined yet.")}
      </p>
      <dl className="members-dl">
        <dt>{t("Role")}</dt>
        <dd>{roleName(invite.role, t)}</dd>
        <dt>{t("Expires")}</dt>
        <dd>
          {expires && <time dateTime={invite.expiresAt}>{expires}</time>}
          {!expires && t("Not recorded")}
        </dd>
      </dl>

      {invite.projectGrants.length > 0 && (
        <section className="members-drawer-projects" aria-label={t("Initial projects")}>
          <p className="members-field-label">{t("Initial projects")}</p>
          <ul className="members-project-list">
            {invite.projectGrants.map((grant) => (
              <li key={grant.project} className="members-project-row members-project-row-static">
                <span className="members-project-name">
                  {projectDisplayName(grant.project, projectNames)}
                </span>
                <span className="members-project-chip-role">{projectRoleLabel(grant.role, t)}</span>
              </li>
            ))}
          </ul>
        </section>
      )}

      {error && (
        <p className="members-field-error" role="alert">
          {error}
        </p>
      )}

      {!confirming && (
        <button type="button" className="members-danger" onClick={() => setConfirming(true)}>
          {t("Revoke invite")}
        </button>
      )}
    </div>
  );

  const foot = confirming ? (
    <div className="members-confirm">
      <span className="members-confirm-text">{t("Revoke this invite? The link stops working.")}</span>
      <div className="members-confirm-actions">
        <Button variant="ghost" size="sm" disabled={busy} onClick={() => setConfirming(false)}>
          {t("Cancel")}
        </Button>
        <Button variant="danger" size="sm" loading={busy} onClick={() => void revoke()}>
          {t("Revoke")}
        </Button>
      </div>
    </div>
  ) : invite.emailStatus ? (
    <div className="members-foot-actions">
      <Button variant="primary" size="sm" loading={busy} onClick={() => void resend()}>
        {busy ? t("Sending…") : t("Invite again")}
      </Button>
    </div>
  ) : null;

  return (
    <DrawerShell
      kind="invite"
      scrim="board"
      modal
      trapFocus
      size="md"
      preventClose={busy}
      label={invite.email}
      title={invite.email}
      foot={foot}
      onClose={onClose}
    >
      {body}
    </DrawerShell>
  );
}

function seatBillingStatusBadge(
  status: SeatPool["billingStatus"],
  t: Translate,
): { label: string; tone: "ok" | "warn" | "fail" | "muted" } {
  if (status === "active") return { label: t("Active"), tone: "ok" };
  if (status === "trial") return { label: t("Trial"), tone: "warn" };
  if (status === "past_due") return { label: t("Past due"), tone: "fail" };
  if (status === "inactive" || status === "none") return { label: t("Inactive"), tone: "warn" };
  return { label: t("Status unknown"), tone: "muted" };
}

function seatGateMessage(blockedCode: SeatPool["blockedCode"], t: Translate): string | null {
  if (blockedCode === "billing_past_due") {
    return t("Billing payment is past due. Update billing in Settings → Account before inviting members or adding seats.");
  }
  if (blockedCode === "billing_required") {
    return t("An active workspace plan is required before inviting team members.");
  }
  if (blockedCode === "no_available_seats" || blockedCode === "seat_limit_reached") {
    return t("All seats in your workspace plan are currently used. Buy additional seats or revoke a pending invite to invite someone new.");
  }
  return null;
}

function SeatPoolCard({
  seatPool,
  canManage,
  onBuySeats,
  onReduceSeats,
}: {
  seatPool: SeatPool;
  canManage: boolean;
  onBuySeats: () => void;
  onReduceSeats: () => void;
}) {
  const t = useTranslate();
  const occupied = seatPool.activeMembers + seatPool.pendingInvites;
  const pct = seatPoolUsagePercent(seatPool);
  const badge = seatBillingStatusBadge(seatPool.billingStatus, t);
  const pooledCredits = seatPool.pooledMonthlyCredits ? formatCredits(seatPool.pooledMonthlyCredits) : null;
  const unitAmount = seatPool.seatUnitAmount ? formatUsdFromScaled(seatPool.seatUnitAmount) : null;
  const unitCredit = seatPool.seatUnitCredit ? formatCredits(seatPool.seatUnitCredit) : null;
  const periodUnit = seatPool.seatPeriod === "year" ? t("yr") : t("mo");
  const isIap = (seatPool.provider === "apple" || seatPool.provider === "google") && !seatPool.canBuySeats;
  const meterTone =
    seatPool.billingStatus === "past_due"
      ? "fail"
      : seatPool.availableSeats === 0
        ? "warn"
        : "ok";

  return (
    <section className="members-seat-card" aria-label={t("Workspace seats")}>
      <div className="members-seat-head">
        <div className="members-seat-title-group">
          <div className="members-seat-title-row">
            <h2 className="members-seat-title">{seatPool.planLabel ?? t("Workspace seats")}</h2>
            <span className="members-seat-badge" data-tone={badge.tone}>
              {badge.label}
            </span>
          </div>
          <p className="members-seat-sub">
            {t("{active} active · {pending} pending")
              .replace("{active}", () => String(seatPool.activeMembers))
              .replace("{pending}", () => String(seatPool.pendingInvites))}
            {seatPool.includedSeats !== null && seatPool.paidAddonSeats > 0
              ? ` (${t("{included} included + {addon} add-on")
                  .replace("{included}", () => String(seatPool.includedSeats))
                  .replace("{addon}", () => String(seatPool.paidAddonSeats))})`
              : ""}
          </p>
        </div>
        {canManage && seatPool.canBuySeats && (
          <div className="members-seat-actions">
            {seatPool.paidAddonSeats > 0 && (
              <Button variant="ghost" size="sm" onClick={onReduceSeats}>
                {t("Reduce seats")}
              </Button>
            )}
            <Button variant="primary" size="sm" onClick={onBuySeats}>
              {t("Buy seats")}
            </Button>
          </div>
        )}
      </div>

      {seatPool.totalSeats !== null && (
        <div className="members-seat-meter">
          <div className="members-seat-meter-row">
            <span>
              <strong>
                {occupied} / {seatPool.totalSeats}
              </strong>{" "}
              {t("seats used")}
            </span>
            {seatPool.availableSeats !== null && (
              <span
                className="members-seat-avail"
                data-tone={seatPool.availableSeats === 0 ? "warn" : undefined}
              >
                {t("{count} available").replace("{count}", () => String(seatPool.availableSeats))}
              </span>
            )}
          </div>
          <div
            className="members-seat-track"
            role="progressbar"
            aria-label={t("Seat pool usage")}
            aria-valuemin={0}
            aria-valuemax={seatPool.totalSeats}
            aria-valuenow={occupied}
          >
            <div className="members-seat-fill" data-tone={meterTone} style={{ inlineSize: `${pct}%` }} />
          </div>
        </div>
      )}

      {(pooledCredits || (unitAmount && unitCredit)) && (
        <div className="members-seat-meta">
          {pooledCredits && (
            <span>
              {t("Pooled monthly credits")}: <strong>{pooledCredits}</strong>
            </span>
          )}
          {unitAmount && unitCredit && (
            <span>
              {t("Extra seat: {price}/{period} · +{credits} credits/mo")
                .replace("{price}", () => unitAmount)
                .replace("{period}", () => periodUnit)
                .replace("{credits}", () => unitCredit)}
            </span>
          )}
        </div>
      )}

      {seatPool.scheduledReductionSeats !== null && (
        <div className="members-seat-notice" role="status">
          <span>
            {t("Scheduled for next renewal: add-on seats will change to {count}. Current seats and credits stay active until then.")
              .replace("{count}", () => String(seatPool.scheduledReductionSeats))}
          </span>
        </div>
      )}

      {seatPool.blockedCode === "billing_past_due" && (
        <div className="members-seat-notice" data-tone="fail" role="alert">
          <span>
            {t("Billing payment is past due. Update your payment method in Settings → Account before adding seats or inviting members.")}
          </span>
        </div>
      )}

      {seatPool.blockedCode === "billing_required" && (
        <div className="members-seat-notice" data-tone="warn" role="status">
          <span>{t("An active workspace plan is required before inviting team members.")}</span>
        </div>
      )}

      {isIap && seatPool.blockedCode !== "billing_past_due" && seatPool.blockedCode !== "billing_required" && (
        <div className="members-seat-notice" role="status">
          <span>
            {t("This plan is billed through App Store / Google Play. Web seat add-ons are not available for mobile subscriptions yet.")}
          </span>
        </div>
      )}
    </section>
  );
}

function MembersModalShell({
  title,
  subtitle,
  busy = false,
  initialFocus,
  onClose,
  children,
  footer,
}: {
  title: string;
  subtitle?: string;
  busy?: boolean;
  initialFocus?: RefObject<HTMLElement | null>;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
}) {
  const t = useTranslate();
  const titleId = useId();
  const dialogRef = useRef<HTMLElement | null>(null);
  const openerRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    const active = document.activeElement;
    openerRef.current = active instanceof HTMLElement ? active : null;
    requestAnimationFrame(() => {
      const target =
        initialFocus?.current ??
        dialogRef.current?.querySelector<HTMLElement>(
          'input:not([disabled]), button:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])',
        );
      (target ?? dialogRef.current)?.focus();
    });
    return () => {
      const opener = openerRef.current;
      if (opener?.isConnected) opener.focus();
    };
  }, [initialFocus]);

  useEffect(() => {
    const handleEscape = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      if (!busy) onClose();
    };
    window.addEventListener("keydown", handleEscape, true);
    return () => window.removeEventListener("keydown", handleEscape, true);
  }, [busy, onClose]);

  const focusable = (): HTMLElement[] => {
    const root = dialogRef.current;
    if (!root) return [];
    return Array.from(
      root.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((el) => el.getAttribute("aria-hidden") !== "true");
  };

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLElement>) => {
    if (event.key !== "Tab") return;
    const items = focusable();
    if (items.length === 0) {
      event.preventDefault();
      dialogRef.current?.focus();
      return;
    }
    const first = items[0]!;
    const last = items[items.length - 1]!;
    const active = document.activeElement;
    if (event.shiftKey) {
      if (active === first || active === dialogRef.current) {
        event.preventDefault();
        last.focus();
      }
    } else if (active === last || active === dialogRef.current) {
      event.preventDefault();
      first.focus();
    }
  };

  return (
    <div
      className="members-modal-backdrop"
      role="presentation"
      onClick={(event) => {
        if (event.target === event.currentTarget && !busy) onClose();
      }}
    >
      <section
        ref={dialogRef}
        tabIndex={-1}
        className="members-modal-panel"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        onKeyDown={handleKeyDown}
      >
        <header className="members-modal-head">
          <div className="members-modal-title-group">
            <h2 id={titleId} className="members-modal-title">
              {title}
            </h2>
            {subtitle && <p className="members-modal-subtitle">{subtitle}</p>}
          </div>
          <button
            type="button"
            className="members-modal-close"
            aria-label={t("Close")}
            disabled={busy}
            onClick={() => {
              if (!busy) onClose();
            }}
          >
            ×
          </button>
        </header>
        <div className="members-modal-body">{children}</div>
        {footer && <footer className="members-modal-foot">{footer}</footer>}
      </section>
    </div>
  );
}

function NewInviteModal({
  projects,
  projectNames,
  seatPool,
  onClose,
  onSent,
  onUndelivered,
  onBuySeats,
  onRefresh,
}: {
  projects: readonly { key: string; name: string }[];
  projectNames: ReadonlyMap<string, string>;
  seatPool: SeatPool | null;
  onClose: () => void;
  onSent: (invite: Invite) => void;
  onUndelivered: (failed: boolean) => void;
  onBuySeats: () => void;
  onRefresh: () => void;
}) {
  const t = useTranslate();
  const fieldId = useId();
  const errorId = `${fieldId}-error`;
  const emailRef = useRef<HTMLInputElement | null>(null);
  const [email, setEmail] = useState("");
  const [role, setRole] = useState<Role>("member");
  const [projectGrants, setProjectGrants] = useState<InviteProjectGrant[]>([]);
  const [draftProject, setDraftProject] = useState("");
  const [draftProjectRole, setDraftProjectRole] = useState<ProjectRole>("member");
  const [fieldError, setFieldError] = useState<string | null>(null);
  const [projectsError, setProjectsError] = useState<string | null>(null);
  const [seatError, setSeatError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const effectiveBlocked =
    seatPool === null
      ? null
      : seatPool.blockedCode ?? (seatPool.availableSeats === 0 ? "no_available_seats" : null);
  const seatBlockedText = seatError ?? seatGateMessage(effectiveBlocked, t);
  const canBuyFromGate =
    seatPool?.canBuySeats === true &&
    (effectiveBlocked === "no_available_seats" || effectiveBlocked === "seat_limit_reached");

  const availableProjects = useMemo(
    () => projects.filter((project) => !projectGrants.some((grant) => grant.project === project.key)),
    [projects, projectGrants],
  );
  const selectedDraftProject = availableProjects.some((project) => project.key === draftProject)
    ? draftProject
    : (availableProjects[0]?.key ?? "");

  const send = async () => {
    if (busy || effectiveBlocked !== null) return;
    const address = email.trim().toLowerCase();
    if (!EMAIL.test(address)) {
      setFieldError(t("Enter a valid email address."));
      emailRef.current?.focus();
      return;
    }
    setFieldError(null);
    setProjectsError(null);
    setSeatError(null);
    setBusy(true);
    try {
      const payload =
        projectGrants.length > 0 ? { email: address, role, project_grants: projectGrants } : { email: address, role };
      const result = await boardWrite("/api/team/invites", payload);
      const created = parseInvitePayload(result);
      // The board stamps what it recorded; a flagged invite is not "sent".
      if (created.emailStatus) {
        onUndelivered(created.emailStatus === "failed");
        onClose();
        return;
      }
      onSent(created);
      onClose();
    } catch (failure) {
      const code = failure instanceof ApiError ? failure.code : undefined;
      if (
        code === "no_available_seats" ||
        code === "seat_limit_reached" ||
        code === "billing_past_due" ||
        code === "billing_required"
      ) {
        onRefresh();
        setSeatError(
          seatGateMessage(code, t) ??
            t("No available seats remain in your workspace. Buy another seat to invite someone."),
        );
        return;
      }
      if (code === "validation_failed" && projectGrants.length > 0) {
        setProjectsError(t("One or more selected projects are no longer available."));
        return;
      }
      const field = inviteFieldFailure(code, t);
      if (field) {
        setFieldError(field);
        emailRef.current?.focus();
        return;
      }
      // Any other outcome may have committed a flagged invite, so read the
      // board's own list instead of guessing at it here.
      onUndelivered(code === "invite_email_failed");
      onClose();
    } finally {
      setBusy(false);
    }
  };

  const body = (
    <div className="members-drawer">
      <p className="members-lead">
        {t("They’ll get an email with a link that lasts 7 days, and can set up their name and password directly in the browser.")}
      </p>

      {seatBlockedText && (
        <div
          className="members-seat-notice"
          data-tone={effectiveBlocked === "billing_past_due" ? "fail" : "warn"}
          role="alert"
        >
          <span>{seatBlockedText}</span>
          {canBuyFromGate && (
            <Button variant="primary" size="sm" disabled={busy} onClick={onBuySeats}>
              {t("Buy additional seats")}
            </Button>
          )}
        </div>
      )}

      <div className="members-field">
        <label className="members-field-label" htmlFor={fieldId}>
          {t("Work email")}
        </label>
        <input
          ref={emailRef}
          id={fieldId}
          className="field"
          type="email"
          inputMode="email"
          autoComplete="off"
          value={email}
          disabled={busy}
          aria-invalid={fieldError ? true : undefined}
          aria-describedby={fieldError ? errorId : undefined}
          onChange={(event) => {
            setEmail(event.target.value);
            if (fieldError) setFieldError(null);
          }}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              void send();
            }
          }}
        />
        {fieldError && (
          <p id={errorId} className="members-field-error" role="alert">
            {fieldError}
          </p>
        )}
      </div>

      <div className="members-field">
        <label className="members-field-label" htmlFor={`${fieldId}-role`}>
          {t("Role")}
        </label>
        <Select
          id={`${fieldId}-role`}
          full
          value={role}
          disabled={busy}
          aria-label={t("Role")}
          options={[
            { value: "member", label: t("Member: works on the board") },
            { value: "owner", label: t("Owner: also manages members and settings") },
          ]}
          onChange={(value) => setRole(value as Role)}
        />
      </div>

      {projects.length > 0 && (
        <section className="members-projects-section" aria-label={t("Initial project access (optional)")}>
          <div className="members-projects-head">
            <span className="members-field-label">{t("Initial project access (optional)")}</span>
            <p className="members-field-note">
              {role === "owner"
                ? t("Workspace Owners already have full access to all projects.")
                : t("Choose projects and roles to apply as soon as they join.")}
            </p>
          </div>

          {availableProjects.length > 0 && (
            <div className="members-project-picker">
              <Select
                aria-label={t("Project")}
                size="sm"
                full
                value={selectedDraftProject}
                disabled={busy}
                options={availableProjects.map((project) => ({ value: project.key, label: project.name }))}
                onChange={(value) => {
                  setDraftProject(value);
                  if (projectsError) setProjectsError(null);
                }}
              />
              <Select
                aria-label={t("Project role")}
                size="sm"
                full
                value={draftProjectRole}
                disabled={busy}
                options={[
                  { value: "owner", label: t("Project Owner") },
                  { value: "member", label: t("Member") },
                  { value: "viewer", label: t("Viewer") },
                ]}
                onChange={(value) => setDraftProjectRole(value as ProjectRole)}
              />
              <Button
                variant="ghost"
                size="sm"
                disabled={busy || !selectedDraftProject}
                onClick={() => {
                  if (!selectedDraftProject) return;
                  setProjectGrants((current) =>
                    current.some((grant) => grant.project === selectedDraftProject)
                      ? current
                      : [...current, { project: selectedDraftProject, role: draftProjectRole }],
                  );
                  setDraftProject("");
                  if (projectsError) setProjectsError(null);
                }}
              >
                {t("Add")}
              </Button>
            </div>
          )}

          {projectGrants.length > 0 && (
            <ul className="members-project-list" aria-label={t("Assigned initial projects")}>
              {projectGrants.map((grant) => {
                const name = projectDisplayName(grant.project, projectNames);
                return (
                  <li key={grant.project} className="members-project-row">
                    <span className="members-project-name">{name}</span>
                    <div className="members-project-controls">
                      <Select
                        aria-label={t("Role for {project}").replace("{project}", () => name)}
                        size="sm"
                        value={grant.role}
                        disabled={busy}
                        options={[
                          { value: "owner", label: t("Project Owner") },
                          { value: "member", label: t("Member") },
                          { value: "viewer", label: t("Viewer") },
                        ]}
                        onChange={(value) => {
                          setProjectGrants((current) =>
                            current.map((item) =>
                              item.project === grant.project ? { ...item, role: value as ProjectRole } : item,
                            ),
                          );
                          if (projectsError) setProjectsError(null);
                        }}
                      />
                      <button
                        type="button"
                        className="members-project-remove"
                        disabled={busy}
                        aria-label={t("Remove {project}").replace("{project}", () => name)}
                        onClick={() => {
                          setProjectGrants((current) => current.filter((item) => item.project !== grant.project));
                          if (projectsError) setProjectsError(null);
                        }}
                      >
                        {t("Remove")}
                      </button>
                    </div>
                  </li>
                );
              })}
            </ul>
          )}

          {projectsError && (
            <p className="members-field-error" role="alert">
              {projectsError}
            </p>
          )}
        </section>
      )}
    </div>
  );

  return (
    <MembersModalShell
      title={t("Invite member")}
      subtitle={
        seatPool && seatPool.availableSeats !== null
          ? t("{count} seats available").replace("{count}", () => String(seatPool.availableSeats))
          : undefined
      }
      busy={busy}
      initialFocus={emailRef}
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" size="sm" disabled={busy} onClick={onClose}>
            {t("Cancel")}
          </Button>
          <Button
            variant="primary"
            size="sm"
            loading={busy}
            disabled={busy || effectiveBlocked !== null}
            onClick={() => void send()}
          >
            {busy ? t("Sending…") : t("Send invite")}
          </Button>
        </>
      }
    >
      {body}
    </MembersModalShell>
  );
}

function seatPurchaseErrorMessage(error: unknown, t: Translate): string {
  const code = error instanceof ApiError ? error.code : null;
  if (code === "stale_preview") return t("That quote expired. Refreshing with the latest amount.");
  if (code === "payment_failed") return t("Card charge failed. Update your payment method in Settings → Account and try again.");
  if (code === "billing_past_due") return t("Billing payment is past due. Update your payment method before adding seats.");
  if (code === "unsupported_provider") return t("Extra seat purchases on web are not available for mobile store subscriptions.");
  return sharedFailure(error, t) ?? t("Couldn’t complete the seat purchase. Try again.");
}

function BuySeatsModal({
  seatPool,
  returnToInvite,
  onClose,
  onPurchased,
  onRefresh,
}: {
  seatPool: SeatPool;
  returnToInvite: boolean;
  onClose: () => void;
  onPurchased: (result: SeatChangeResult, returnToInvite: boolean) => void;
  onRefresh: () => void;
}) {
  const t = useTranslate();
  const maxDelta = Math.max(1, 500 - seatPool.paidAddonSeats);
  const [delta, setDelta] = useState(1);
  const [previewSeq, setPreviewSeq] = useState(0);
  const [preview, setPreview] = useState<SeatChangeResult | null>(null);
  const [previewing, setPreviewing] = useState(true);
  const [confirming, setConfirming] = useState(false);
  const [actionUrl, setActionUrl] = useState<string | null>(null);
  const [needsAction, setNeedsAction] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const latestReq = useRef(0);

  const targetQuantity = seatPool.paidAddonSeats + delta;

  useEffect(() => {
    if (needsAction) return;
    const req = ++latestReq.current;
    setPreviewing(true);
    setError(null);
    boardWrite("/api/account/billing/seats/preview", { targetQuantity })
      .then(parseSeatChangeResult)
      .then((res) => {
        if (req !== latestReq.current) return;
        setPreview(res);
      })
      .catch((failure) => {
        if (req !== latestReq.current) return;
        setPreview(null);
        setError(seatPurchaseErrorMessage(failure, t));
      })
      .finally(() => {
        if (req === latestReq.current) setPreviewing(false);
      });
  }, [targetQuantity, previewSeq, needsAction, t]);

  const confirmPurchase = async () => {
    if (!preview || confirming || previewing) return;
    setConfirming(true);
    setError(null);
    try {
      const result = await boardWrite("/api/account/billing/seats/confirm", {
        operationId: preview.operationId,
      });
      const parsed = parseSeatChangeResult(result);
      if (parsed.status === "requires_action") {
        setNeedsAction(true);
        setActionUrl(safeStripeCheckoutUrl(parsed.hostedInvoiceUrl));
        onRefresh();
        return;
      }
      onPurchased(parsed, returnToInvite);
    } catch (failure) {
      const code = failure instanceof ApiError ? failure.code : null;
      setError(seatPurchaseErrorMessage(failure, t));
      if (code === "stale_preview") {
        setPreviewSeq((n) => n + 1);
      }
    } finally {
      setConfirming(false);
    }
  };

  const included = seatPool.includedSeats ?? 1;
  const newTotalSeats = included + targetQuantity;
  const unitPrice = seatPool.seatUnitAmount ? formatUsdFromScaled(seatPool.seatUnitAmount) : null;
  const unitCredit = seatPool.seatUnitCredit ? formatCredits(seatPool.seatUnitCredit) : null;
  const periodLabel = seatPool.seatPeriod === "year" ? t("yr") : t("mo");
  const dueNow = preview?.chargeNowMinor !== null && preview?.chargeNowMinor !== undefined
    ? formatUsdFromMinor(preview.chargeNowMinor)
    : null;
  const proratedCredits = preview?.proratedCredit ? formatCredits(preview.proratedCredit) : null;
  const newMonthlyTotal = preview?.newMonthlyTotal ? formatUsdFromScaled(preview.newMonthlyTotal) : null;
  const newMonthlyCredits = preview?.newMonthlyCredits ? formatCredits(preview.newMonthlyCredits) : null;

  return (
    <MembersModalShell
      title={t("Buy additional seats")}
      subtitle={
        unitPrice && unitCredit
          ? t("{price}/{period} per seat · +{credits} pooled credits/mo each")
              .replace("{price}", () => unitPrice)
              .replace("{period}", () => periodLabel)
              .replace("{credits}", () => unitCredit)
          : undefined
      }
      busy={confirming}
      onClose={onClose}
      footer={
        needsAction ? (
          <>
            <Button variant="ghost" size="sm" onClick={onClose}>
              {t("Close")}
            </Button>
            <Button
              variant="primary"
              size="sm"
              onClick={() => {
                onRefresh();
                onClose();
              }}
            >
              {t("Check status")}
            </Button>
          </>
        ) : (
          <>
            <Button variant="ghost" size="sm" disabled={confirming} onClick={onClose}>
              {t("Cancel")}
            </Button>
            <Button
              variant="primary"
              size="sm"
              loading={confirming}
              disabled={confirming || previewing || preview === null}
              onClick={() => void confirmPurchase()}
            >
              {confirming ? t("Processing…") : t("Confirm & pay")}
            </Button>
          </>
        )
      }
    >
      {needsAction ? (
        <div className="members-drawer">
          <p className="members-lead">
            {t("Your bank requires payment verification before these seats can be activated.")}
          </p>
          {actionUrl ? (
            <div className="members-seat-notice" data-tone="warn" role="status">
              <span>{t("Complete 3D Secure verification with Stripe, then return here and select Check status.")}</span>
              <a
                className="btn btn-primary btn-sm"
                href={actionUrl}
                target="_blank"
                rel="noopener noreferrer"
              >
                {t("Complete payment verification")}
              </a>
            </div>
          ) : (
            <p className="members-field-error" role="alert">
              {t("Payment verification URL is unavailable. Check Settings → Account or try again.")}
            </p>
          )}
        </div>
      ) : (
        <div className="members-drawer">
          <div className="members-stepper">
            <div className="members-stepper-label">
              <strong>{t("Additional seats to add")}</strong>
              <span>
                {t("New total: {total} seats").replace("{total}", () => String(newTotalSeats))}
              </span>
            </div>
            <div className="members-stepper-controls">
              <Button
                variant="ghost"
                size="sm"
                disabled={confirming || delta <= 1}
                aria-label={t("Decrease seats")}
                onClick={() => setDelta((n) => Math.max(1, n - 1))}
              >
                −
              </Button>
              <span className="members-stepper-value" aria-live="polite">
                +{delta}
              </span>
              <Button
                variant="ghost"
                size="sm"
                disabled={confirming || delta >= maxDelta}
                aria-label={t("Increase seats")}
                onClick={() => setDelta((n) => Math.min(maxDelta, n + 1))}
              >
                +
              </Button>
            </div>
          </div>

          <div className="members-preview-box" aria-busy={previewing || undefined}>
            {previewing && preview === null ? (
              <p className="members-field-note">{t("Calculating prorated invoice preview…")}</p>
            ) : (
              <>
                <div className="members-preview-row">
                  <span>{t("Due today (prorated)")}</span>
                  <strong>{previewing ? t("Updating…") : (dueNow ?? "—")}</strong>
                </div>
                <div className="members-preview-row">
                  <span>{t("Pooled credits added now")}</span>
                  <strong>
                    {previewing ? t("Updating…") : proratedCredits ? `+${proratedCredits}` : "—"}
                  </strong>
                </div>
                <div className="members-preview-row members-preview-divider">
                  <span>{t("New recurring total")}</span>
                  <strong>
                    {newMonthlyTotal ? `${newMonthlyTotal}/${periodLabel}` : "—"}
                  </strong>
                </div>
                <div className="members-preview-row">
                  <span>{t("New pooled monthly credits")}</span>
                  <strong>{newMonthlyCredits ?? "—"}</strong>
                </div>
              </>
            )}
          </div>

          {error && (
            <p className="members-field-error" role="alert">
              {error}
            </p>
          )}
        </div>
      )}
    </MembersModalShell>
  );
}

function ReduceSeatsModal({
  seatPool,
  onClose,
  onScheduled,
}: {
  seatPool: SeatPool;
  onClose: () => void;
  onScheduled: (result: SeatChangeResult) => void;
}) {
  const t = useTranslate();
  const minAddon = minimumAddonSeats(seatPool);
  const maxReducible = Math.max(minAddon, seatPool.paidAddonSeats - 1);
  const canReduce = seatPool.paidAddonSeats > minAddon;
  const [targetQty, setTargetQty] = useState(maxReducible);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const included = seatPool.includedSeats ?? 1;
  const newTotal = included + targetQty;
  const seatUnit = seatPool.seatUnitAmount ? formatUsdFromScaled(seatPool.seatUnitAmount) : null;
  const seatCredit = seatPool.seatUnitCredit ? formatCredits(seatPool.seatUnitCredit) : null;
  const periodLabel = seatPool.seatPeriod === "year" ? t("yr") : t("mo");

  const submit = async () => {
    if (!canReduce || busy) return;
    setBusy(true);
    setError(null);
    try {
      const result = await boardWrite("/api/account/billing/seats/reduce", {
        targetQuantity: targetQty,
      });
      const parsed = parseSeatChangeResult(result);
      onScheduled(parsed);
    } catch (failure) {
      const code = failure instanceof ApiError ? failure.code : null;
      if (code === "seats_in_use") {
        setError(t("Remove a member or revoke a pending invite before reducing seats below current usage."));
      } else {
        setError(sharedFailure(failure, t) ?? t("Couldn’t schedule seat reduction. Try again."));
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <MembersModalShell
      title={t("Reduce paid seats")}
      busy={busy}
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" size="sm" disabled={busy} onClick={onClose}>
            {t("Cancel")}
          </Button>
          {canReduce && (
            <Button variant="primary" size="sm" loading={busy} disabled={busy} onClick={() => void submit()}>
              {busy ? t("Scheduling…") : t("Schedule reduction")}
            </Button>
          )}
        </>
      }
    >
      <div className="members-drawer">
        {!canReduce ? (
          <div className="members-seat-notice" data-tone="warn" role="alert">
            <span>
              {t("All paid add-on seats are currently occupied ({active} active · {pending} pending). Remove a member or revoke a pending invite first.")
                .replace("{active}", () => String(seatPool.activeMembers))
                .replace("{pending}", () => String(seatPool.pendingInvites))}
            </span>
          </div>
        ) : (
          <>
            <p className="members-lead">
              {t("Reductions take effect at your next billing renewal. Current members and pooled credits stay unchanged until then.")}
            </p>
            <div className="members-stepper">
              <div className="members-stepper-label">
                <strong>{t("Add-on seats at next renewal")}</strong>
                <span>
                  {t("New total: {total} seats").replace("{total}", () => String(newTotal))}
                </span>
              </div>
              <div className="members-stepper-controls">
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={busy || targetQty <= minAddon}
                  aria-label={t("Decrease add-on seats")}
                  onClick={() => setTargetQty((n) => Math.max(minAddon, n - 1))}
                >
                  −
                </Button>
                <span className="members-stepper-value" aria-live="polite">
                  {targetQty}
                </span>
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={busy || targetQty >= maxReducible}
                  aria-label={t("Increase add-on seats")}
                  onClick={() => setTargetQty((n) => Math.min(maxReducible, n + 1))}
                >
                  +
                </Button>
              </div>
            </div>
            {seatUnit && seatCredit && (
              <p className="members-field-note">
                {t("Each removed add-on seat lowers future renewals by {price}/{period} and {credits} monthly pooled credits.")
                  .replace("{price}", () => seatUnit)
                  .replace("{period}", () => periodLabel)
                  .replace("{credits}", () => seatCredit)}
              </p>
            )}
          </>
        )}

        {error && (
          <p className="members-field-error" role="alert">
            {error}
          </p>
        )}
      </div>
    </MembersModalShell>
  );
}
