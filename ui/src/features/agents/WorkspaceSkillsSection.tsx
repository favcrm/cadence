import { useEffect, useRef, useState } from "react";
import type { WorkspaceAgentProfile } from "../../lib/teamRoster";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import Switch from "../../ui/Switch";
import Toast, { type ToastMsg } from "../../ui/Toast";
import DrawerShell from "../app-shell/shared/DrawerShell";
import type { WorkspaceSkillSummary, WorkspaceSkillUser } from "../../lib/types";
import { liveDeps as liveDocDeps, type InstructionsDoc } from "./useInstructionsDoc";
import type { DocDeps } from "./instructionsDoc";
import { SkillDrawer, SkillPills } from "./SkillDrawer";
import { SkillDraftForm } from "./SkillPanels";
import {
  assignedCount,
  isBuiltIn,
  libraryAbsent,
  liveSkillDeps,
  readSkillTargetProfiles,
  refusal,
  setProfileSkill,
  unapprovedNames,
  usedByNote,
  type ProfileSkillOutcome,
  type SkillDeps,
} from "./workspaceSkills";
import {
  Failed,
  Note,
  Row,
  Rows,
  type TabContext,
} from "./agentTabPrimitives";

type Library = { state: "reading" } | { state: "failed" } | { state: "absent" } | { state: "ready"; skills: WorkspaceSkillSummary[] };

/**
 * CAD-2419: the workspace skill library on a hosted profile. Any member sees
 * it and which approved skills this profile lists; only the owner (`writable`)
 * assigns them and decides approvals. A board without the library hides it.
 * CAD-2438: cards with a switch, and a tabbed panel per skill.
 */
export function WorkspaceSkills({
  doc,
  writable,
  canManageLibrary = writable,
  agentName,
  toast,
  absent = null,
  deps = liveSkillDeps,
  profiles = liveDocDeps,
  listProfiles = readSkillTargetProfiles,
  scopedRoster = false,
}: {
  doc: InstructionsDoc;
  writable: boolean;
  /** Whether the viewer may create, edit, or approve skills in the workspace library. */
  canManageLibrary?: boolean;
  /** Display name for this agent when it has no hosted profile object. */
  agentName?: string;
  toast: TabContext["toast"];
  /** Shown instead when the board does not serve the library. */
  absent?: React.ReactNode;
  deps?: SkillDeps;
  /** Reads and saves another agent's profile, for "Turn off for this agent". */
  profiles?: Pick<DocDeps, "readProfile" | "writeProfile">;
  listProfiles?: () => Promise<WorkspaceAgentProfile[]>;
  scopedRoster?: boolean;
}) {
  const t = useTranslate();
  const [library, setLibrary] = useState<Library>({ state: "reading" });
  const [attempt, setAttempt] = useState(0);
  // Bumped when who uses a skill changed, so an open panel reads it again.
  const [tick, setTick] = useState(0);
  const [open, setOpen] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [createBusy, setCreateBusy] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);
  const [saving, setSaving] = useState<string | null>(null);
  const [stale, setStale] = useState<"conflict" | "unconfirmed" | null>(null);
  const [undo, setUndo] = useState<ToastMsg | null>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    let live = true;
    setLibrary((now) => (now.state === "ready" ? now : { state: "reading" }));
    deps
      .list()
      .then((skills) => live && setLibrary({ state: "ready", skills }))
      .catch((error: unknown) => live && setLibrary({ state: libraryAbsent(error) ? "absent" : "failed" }));
    return () => {
      live = false;
    };
  }, [deps, attempt]);
  useEffect(() => {
    if (undo === null) return;
    const timer = window.setTimeout(() => setUndo(null), 8000);
    return () => window.clearTimeout(timer);
  }, [undo]);
  // The Undo button runs a closure from the render that offered it: it reads the latest.
  const latest = useRef<{ setFor: (skill: string, user: WorkspaceSkillUser, on: boolean) => Promise<ProfileSkillOutcome> } | null>(null);
  if (library.state === "absent") return <>{absent}</>;
  // A control that goes away when it is used hands focus to the section, not the page.
  const toHeading = () => setTimeout(() => heading.current?.focus(), 0);

  const assigned =
    doc.read === "ready"
      ? doc.kind === "personal"
        ? (doc.personalSkills ?? [])
        : doc.profile
          ? doc.profile.skills
          : null
      : null;
  const canAssign = writable && assigned !== null && stale === null;
  const skills = library.state === "ready" ? library.skills : [];
  const replace = (skill: WorkspaceSkillSummary) =>
    setLibrary((now) => {
      if (now.state !== "ready") return now;
      const found = now.skills.some((s) => s.name === skill.name);
      const skills = found
        ? now.skills.map((s) => (s.name === skill.name ? { ...skill, used_by: skill.used_by ?? s.used_by } : s))
        : [...now.skills, skill];
      return { state: "ready", skills };
    });
  const drop = (name: string) =>
    setLibrary((now) => (now.state === "ready" ? { state: "ready", skills: now.skills.filter((s) => s.name !== name) } : now));
  const refresh = () => {
    setAttempt((n) => n + 1);
    setTick((n) => n + 1);
  };
  const createDraft = async ({ name, files }: { name: string; files: Record<string, string> }) => {
    if (!deps.draft || createBusy) return;
    setCreateBusy(true);
    setCreateError(null);
    try {
      const res = await deps.draft(name, files, 0);
      replace(res.skill);
      setCreating(false);
      refresh();
      toast(
        "ok",
        t("Saved draft revision {n} of {name}.")
          .replace("{n}", String(res.revision.revision))
          .replace("{name}", () => res.skill.name),
      );
      setOpen(res.skill.name);
    } catch (error) {
      const why = refusal(error);
      setCreateError(t(why.text));
    } finally {
      setCreateBusy(false);
    }
  };

  const toggle = async (name: string, on: boolean) => {
    if (!assigned || saving !== null) return;
    setSaving(name);
    const out = await doc.saveSkills(on ? [...assigned, name] : assigned.filter((n) => n !== name));
    setSaving(null);
    if (out.kind === "saved") {
      toast("ok", `${t(on ? "Turned on {name}." : "Turned off {name}.").replace("{name}", () => name)} ${t("It applies when a session next loads this profile.")}`);
      refresh();
    } else if (out.kind === "conflict") {
      setStale("conflict");
      toast("warn", t("Someone else changed this agent, so nothing was saved. Reload to see the current skills."));
    } else if (out.kind === "unconfirmed") {
      setStale("unconfirmed");
      toast("warn", t("Not confirmed: the connection dropped. Reload to see what the board holds."));
    } else if (out.kind === "refused") toast("err", t(out.message));
  };
  const reload = () => {
    // A reload shows the board's profile; an Instructions draft would then save over theirs.
    if (doc.draft !== null) {
      toast("warn", t("Save or discard the Instructions draft first, then reload."));
      return;
    }
    setStale(null);
    doc.retry();
    refresh();
    toHeading();
  };

  /** Turn `skill` off or on in one agent's profile: this page's own profile through
   *  the page's revision, any other through a fresh read of it. Never overwrites. */
  const setFor = async (skill: string, user: WorkspaceSkillUser, on: boolean): Promise<ProfileSkillOutcome> => {
    if (user.profile_id !== doc.profile?.id) return setProfileSkill(profiles, user.profile_id, skill, on);
    if (!assigned) return { kind: "refused", message: t("This agent’s assigned skills couldn’t be read.") };
    if (assigned.includes(skill) === on) return { kind: "unchanged" };
    const out = await doc.saveSkills(on ? [...assigned, skill] : assigned.filter((n) => n !== skill));
    if (out.kind === "conflict") setStale("conflict");
    else if (out.kind === "unconfirmed") setStale("unconfirmed");
    if (out.kind === "busy") return { kind: "refused", message: t("Another save is still running. Try again in a moment.") };
    return out.kind === "refused" ? out : { kind: out.kind as "saved" | "conflict" | "unconfirmed" };
  };
  latest.current = { setFor };
  const turnOff = async (skill: string, user: WorkspaceSkillUser): Promise<ProfileSkillOutcome> => {
    const out = await setFor(skill, user, false);
    if (out.kind === "saved" || out.kind === "unchanged") {
      refresh();
      setUndo({
        kind: out.kind === "saved" ? "ok" : "warn",
        text: t(out.kind === "saved" ? "Turned off {skill} for {agent}." : "{agent} no longer lists {skill}.")
          .replace("{skill}", () => skill)
          .replace("{agent}", () => user.name),
        action:
          out.kind === "saved"
            ? {
                label: t("Undo"),
                run: () => {
                  setUndo(null);
                  void latest.current?.setFor(skill, user, true).then((back) => {
                    if (back.kind === "saved") {
                      refresh();
                      toast("ok", t("Turned {skill} back on for {agent}.").replace("{skill}", () => skill).replace("{agent}", () => user.name));
                    } else toast("warn", t("Couldn’t undo. Open {agent}’s Skills tab to check.").replace("{agent}", () => user.name));
                  });
                },
              }
            : undefined,
      });
    }
    return out;
  };

  const usedBy = (skill: WorkspaceSkillSummary) => {
    const note = usedByNote(skill);
    return note ? t(note.text).replace("{n}", String(note.n)) : "";
  };
  const unlisted = assigned && library.state === "ready" ? unapprovedNames(assigned, skills) : [];
  const count = assigned && library.state === "ready" ? assignedCount(assigned, skills) : null;
  return (
    <section data-work-panel="workspace-skills">
      <div className="ap-panel-h">
        <h3 ref={heading} tabIndex={-1}>
          {t("Workspace skills")}
        </h3>
        <div className="flex items-center gap-2">
          {count && (
            <small className="num">
              {t("{n} of {m} on").replace("{n}", String(count.assigned)).replace("{m}", String(count.approved))}
            </small>
          )}
          {canManageLibrary && deps.draft !== undefined && library.state === "ready" && (
            <Button size="sm" onClick={() => { setCreateError(null); setCreating(true); }}>
              {t("New skill")}
            </Button>
          )}
        </div>
      </div>
      {library.state === "reading" ? (
        <Note>{t("Loading…")}</Note>
      ) : library.state === "failed" ? (
        <Failed
          text="Workspace skills couldn’t be read."
          onRetry={() => {
            setAttempt((n) => n + 1);
            toHeading();
          }}
        />
      ) : skills.length === 0 ? (
        <Note>{t("No workspace skills yet. Agents draft them; an owner approves them.")}</Note>
      ) : (
        <div className="sk-list">
          {skills.map((skill) => {
            const on = assigned?.includes(skill.name) ?? false;
            const draft = !skill.approved;
            return (
              <div key={skill.name} className="sk-card">
                <button type="button" className="sk-open" data-record-id={`wskill-${skill.name}`} onClick={() => setOpen(skill.name)}>
                  <span className="sk-title">
                    <b>{skill.name}</b>
                    <SkillPills skill={skill} />
                  </span>
                  <span className="sk-desc">{skill.description}</span>
                  {usedBy(skill) && <span className="sk-meta">{usedBy(skill)}</span>}
                </button>
                {assigned !== null && (
                  <span className="sk-switch" data-state={on && !draft ? "on" : "off"}>
                    {draft ? (
                      canManageLibrary ? (
                        <>
                          {t("Approve first")}
                          <Switch checked={false} disabled label={`${t("On for this agent")}: ${skill.name}`} onToggle={() => {}} />
                        </>
                      ) : (
                        t("Off")
                      )
                    ) : canAssign ? (
                      <>
                        {t(on ? "On" : "Off")}
                        <Switch
                          checked={on}
                          pending={saving !== null}
                          label={`${t("On for this agent")}: ${skill.name}`}
                          onToggle={() => void toggle(skill.name, !on)}
                        />
                      </>
                    ) : (
                      t(on ? "On" : "Off")
                    )}
                  </span>
                )}
              </div>
            );
          })}
        </div>
      )}
      {stale && (
        <p className="rc-note" role="alert">
          {t(stale === "conflict" ? "Someone else changed this agent’s profile." : "The last change wasn’t confirmed.")}{" "}
          <button type="button" className="lnk" onClick={reload}>
            {t("Reload")}
          </button>
        </p>
      )}
      {doc.read === "failed" && (
        <Failed
          text="This agent’s assigned skills couldn’t be read."
          onRetry={() => {
            doc.retry();
            toHeading();
          }}
        />
      )}
      {unlisted.length > 0 && (
        <div className="mt-3">
          <h4 className="slabel mb-2">{t("Listed on this agent")}</h4>
          <Rows>
            {unlisted.map((name) => (
              <Row key={name} left={name} right={t(isBuiltIn(name) ? "Built-in" : "Not approved in this workspace")} />
            ))}
          </Rows>
        </div>
      )}
      {open && (
        <SkillDrawer
          key={open}
          name={open}
          profileId={doc.profile?.id ?? null}
          agentName={agentName ?? doc.profile?.name ?? t("this agent")}
          writable={canManageLibrary}
          scopedRoster={scopedRoster}
          deps={deps}
          toast={toast}
          tick={tick}
          assign={{ on: assigned === null ? null : assigned.includes(open), canChange: canAssign, pending: saving !== null, toggle }}
          assignProfiles={canManageLibrary ? { list: listProfiles, setFor } : undefined}
          turnOff={turnOff}
          reloadFor={(user) => (user.profile_id === doc.profile?.id ? reload() : refresh())}
          onChanged={replace}
          onGone={(name) => {
            drop(name);
            setOpen(null);
            // The drawer and its opener row are gone: focus lands on the section, not the page.
            toHeading();
          }}
          onClose={() => setOpen(null)}
        />
      )}
      {creating && (
        <DrawerShell
          kind="skill-new"
          scrim="board"
          modal
          trapFocus
          size="md"
          label={t("New workspace skill")}
          title={t("New workspace skill")}
          preventClose={createBusy}
          onClose={() => {
            if (!createBusy) setCreating(false);
          }}
          edit={{
            formId: "wskill-create-form",
            title: t("Save a draft package for review"),
            saveLabel: t("Save draft"),
            pending: createBusy,
            onCancel: () => {
              if (!createBusy) setCreating(false);
            },
            body: (
              <SkillDraftForm
                formId="wskill-create-form"
                mode="create"
                busy={createBusy}
                serverError={createError}
                onSubmit={(payload) => void createDraft(payload)}
              />
            ),
          }}
        />
      )}
      <Toast msg={undo} />
    </section>
  );
}
