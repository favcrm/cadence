import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useLocale, useTranslate } from "../../lib/locale";
import { onPrivateSessionReset } from "../../lib/privateSession";
import Button from "../../ui/Button";
import PageState from "../../ui/PageState";
import Toast, { type ToastMsg } from "../../ui/Toast";
import type { Viewer } from "../projects/work";
import { InviteDrawer, MemberDrawer } from "./members/MemberDrawers";
import { BuySeatsModal, ReduceSeatsModal } from "./members/MembersSeatsModals";
import { NewInviteModal } from "./members/NewInviteModal";
import { SeatPoolCard } from "./members/SeatPoolCard";
import {
  boardRead,
  displayName,
  expiryText,
  initials,
  parseInvites,
  parseMembers,
  projectDisplayName,
  projectRoleLabel,
  roleLine,
  roleName,
  type Drawer,
  type Invite,
  type InviteProjectOption,
  type Member,
  type OpenDrawer,
  type ToastKind,
} from "./members/membersModel";
import {
  formatCredits,
  parseSeatPool,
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

export type { ProjectRole, InviteProjectGrant, InviteProjectOption } from "./members/membersModel";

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
