import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { onPrivateReadsPaused, onPrivateSessionReset, privateReadsAllowed, privateSessionGeneration } from "../../lib/privateSession";
import type { WorkspaceAgentProfile } from "../../lib/teamRoster";
import type { WorkspaceSkillSummary, WorkspaceSkillUser } from "../../lib/types";
import Toast, { type ToastMsg } from "../../ui/Toast";
import { SkillDrawer } from "../agents/SkillDrawer";
import { liveDeps as liveDocDeps } from "../agents/useInstructionsDoc";
import { WorkspaceSkillsDrawer } from "../agents/WorkspaceSkillsDrawer";
import { libraryAbsent, liveSkillDeps, readSkillTargetProfiles, setProfileSkill } from "../agents/workspaceSkills";
import type { SkillDraftPrefill } from "../agents/skillSafety";
import type { SkillDraftLiveState, SkillDraftReviewSource } from "./TurnRichCards";

const EMPTY_SKILL_MAP: ReadonlyMap<string, SkillDraftLiveState> = new Map();

/**
 * Home-owned workspace-skill draft review state and shared SkillDrawer mount.
 * Keeps cached summaries aligned with live SkillDrawer mutations (approve,
 * edit draft, revoke, delete) and resets cleanly across private session changes.
 */
export function useHomeSkillReview({
  enabled,
  writable,
  listProfiles = readSkillTargetProfiles,
}: {
  enabled: boolean;
  writable: boolean;
  listProfiles?: () => Promise<WorkspaceAgentProfile[]>;
}): {
  source: SkillDraftReviewSource | null;
  drawer: ReactNode;
} {
  const [open, setOpen] = useState<{ name: string; revision?: number; suggestedTargets?: readonly string[] } | null>(null);
  const [libraryOpen, setLibraryOpen] = useState(false);
  const [createDraft, setCreateDraft] = useState<SkillDraftPrefill | null>(null);
  const [toastMsg, setToastMsg] = useState<ToastMsg | null>(null);
  const openerRef = useRef<HTMLElement | null>(null);
  const toastTimer = useRef<number | null>(null);

  const storeRef = useRef<{
    map: Map<string, SkillDraftLiveState>;
    loaded: boolean;
    loading: boolean;
    listeners: Set<() => void>;
  }>({
    map: new Map(),
    loaded: false,
    loading: false,
    listeners: new Set(),
  });

  const emit = useCallback(() => {
    for (const listener of storeRef.current.listeners) listener();
  }, []);

  const resetStore = useCallback(() => {
    const store = storeRef.current;
    store.loaded = false;
    store.loading = false;
    if (store.map.size > 0) {
      store.map = new Map();
      emit();
    }
    setOpen(null);
    setLibraryOpen(false);
    setCreateDraft(null);
  }, [emit]);

  useEffect(() => {
    if (!enabled) {
      resetStore();
      return;
    }
    const stopPause = onPrivateReadsPaused(resetStore);
    const stopReset = onPrivateSessionReset(resetStore);
    return () => {
      stopPause();
      stopReset();
    };
  }, [enabled, resetStore]);

  useEffect(() => {
    return () => {
      if (toastTimer.current !== null && typeof window !== "undefined") {
        window.clearTimeout(toastTimer.current);
      }
    };
  }, []);

  const showToast = useCallback((kind: ToastMsg["kind"], text: string) => {
    setToastMsg({ kind, text });
    if (typeof window !== "undefined") {
      if (toastTimer.current !== null) window.clearTimeout(toastTimer.current);
      toastTimer.current = window.setTimeout(() => {
        toastTimer.current = null;
        setToastMsg(null);
      }, 4000);
    }
  }, []);

  const ensureLoaded = useCallback(() => {
    const store = storeRef.current;
    if (!enabled || store.loaded || store.loading || !privateReadsAllowed()) return;
    store.loading = true;
    const generation = privateSessionGeneration();
    void liveSkillDeps
      .list()
      .then((skills) => {
        if (!enabled || !privateReadsAllowed() || privateSessionGeneration() !== generation) return;
        const next = new Map(store.map);
        for (const skill of skills) next.set(skill.name, skill);
        store.map = next;
        store.loaded = true;
        emit();
      })
      .catch((error: unknown) => {
        if (libraryAbsent(error)) store.loaded = true;
      })
      .finally(() => {
        store.loading = false;
      });
  }, [enabled, emit]);

  const updateMap = useCallback(
    (name: string, value: WorkspaceSkillSummary | "deleted") => {
      const store = storeRef.current;
      const next = new Map(store.map);
      next.set(name, value);
      store.map = next;
      emit();
    },
    [emit],
  );

  const closeDrawer = useCallback(() => {
    setOpen(null);
    const opener = openerRef.current;
    openerRef.current = null;
    if (opener?.isConnected) opener.focus();
  }, []);

  const subscribe = useCallback((listener: () => void) => {
    const listeners = storeRef.current.listeners;
    listeners.add(listener);
    return () => listeners.delete(listener);
  }, []);

  const getSnapshot = useCallback((): ReadonlyMap<string, SkillDraftLiveState> => {
    return enabled ? storeRef.current.map : EMPTY_SKILL_MAP;
  }, [enabled]);

  const openSkill = useCallback(
    (name: string, revision?: number, opener?: HTMLElement | null, suggestedTargets?: readonly string[]) => {
      if (!enabled) return;
      openerRef.current = opener ?? null;
      setLibraryOpen(false);
      setOpen({ name, revision, suggestedTargets });
    },
    [enabled],
  );

  const openLibrary = useCallback(
    (opener?: HTMLElement | null) => {
      if (!enabled) return;
      openerRef.current = opener ?? null;
      setOpen(null);
      setCreateDraft(null);
      setLibraryOpen(true);
    },
    [enabled],
  );

  const openCreateDraft = useCallback(
    (prefill: SkillDraftPrefill, opener?: HTMLElement | null) => {
      if (!enabled || !writable) return;
      openerRef.current = opener ?? null;
      setOpen(null);
      setCreateDraft(prefill);
      setLibraryOpen(true);
    },
    [enabled, writable],
  );

  const closeLibrary = useCallback(() => {
    setLibraryOpen(false);
    setCreateDraft(null);
    const opener = openerRef.current;
    openerRef.current = null;
    if (opener?.isConnected) opener.focus();
  }, []);

  const assignProfiles = useMemo(
    () =>
      writable
        ? {
            list: listProfiles,
            setFor: (skill: string, user: WorkspaceSkillUser, on: boolean) =>
              setProfileSkill(liveDocDeps, user.profile_id, skill, on),
          }
        : undefined,
    [writable, listProfiles],
  );

  const source = useMemo<SkillDraftReviewSource | null>(() => {
    if (!enabled) return null;
    return {
      writable,
      openSkill,
      openLibrary,
      openCreateDraft,
      subscribe,
      getSnapshot,
      ensureLoaded,
    };
  }, [enabled, writable, openSkill, openLibrary, openCreateDraft, subscribe, getSnapshot, ensureLoaded]);

  const drawer = (
    <>
      {enabled && open !== null && (
        <SkillDrawer
          key={`${open.name}:${open.revision ?? "latest"}`}
          name={open.name}
          initialRevision={open.revision}
          initialTab="instructions"
          writable={writable}
          deps={liveSkillDeps}
          assignProfiles={assignProfiles}
          suggestedTargets={open.suggestedTargets}
          toast={showToast}
          onChanged={(skill) => updateMap(skill.name, skill)}
          onGone={(name) => {
            updateMap(name, "deleted");
            closeDrawer();
          }}
          onClose={closeDrawer}
        />
      )}
      {enabled && libraryOpen && open === null && (
        <WorkspaceSkillsDrawer
          writable={writable}
          initialCreateDraft={createDraft}
          deps={liveSkillDeps}
          listProfiles={listProfiles}
          toast={showToast}
          onSkillChanged={(skill) => updateMap(skill.name, skill)}
          onSkillGone={(name) => updateMap(name, "deleted")}
          onClose={closeLibrary}
        />
      )}
      <Toast msg={toastMsg} />
    </>
  );

  return { source, drawer };
}
