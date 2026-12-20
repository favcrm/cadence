import { useCallback, useRef, type Dispatch, type RefObject, type SetStateAction } from "react";
import { api, type ApiError, type WriteResp } from "../lib/api";
import type { AgentTab } from "../features/agents/agentTabModel";
import { openIssueView } from "../features/canvas/canvasStore";
import { restoreDetailFocus } from "../features/work-items/focus";
import { applyIssueCollectionChange, cache, optimisticIssueStatus, resources } from "../lib/resources";
import type { IssueCard } from "../lib/types";
import {
  applyDecisionDone,
  homeNeedIssueId,
  type HomeDecisionOpen,
  type WorkItemOrigin,
} from "../lib/workItems";
import type { ToastMsg } from "../ui/Toast";
import { mergePersonalCard, update } from "./lazyRoutes";

export interface UseWorkItemActionsOptions {
  block: string | null;
  effectiveOrigin: WorkItemOrigin;
  openIdRef: RefObject<string | null>;
  decisionRef: RefObject<HomeDecisionOpen | null>;
  personalReturn: RefObject<{ id: string; scroll: number } | null>;
  setDecision: Dispatch<SetStateAction<HomeDecisionOpen | null>>;
  setWorkOrigin: Dispatch<SetStateAction<WorkItemOrigin | null>>;
  invalidatePersonal: () => void;
  say: (kind: ToastMsg["kind"], text: string) => void;
}

/** Issue/work-item write, rollback, decision, and drawer action callbacks for the workspace shell. */
export function useWorkItemActions({
  block,
  effectiveOrigin,
  openIdRef,
  decisionRef,
  personalReturn,
  setDecision,
  setWorkOrigin,
  invalidatePersonal,
  say,
}: UseWorkItemActionsOptions) {
  const workOpener = useRef<Element | null>(null);

  /// A write response is authoritative: merge the fresh card into the
  /// board and the fresh detail into the drawer — no second fetch.
  const applyWrite = useCallback(
    (resp: WriteResp, verb: string) => {
      // A response can arrive after a newer GET retired this record. A
      // successful current read, not an older write response, restores it.
      if (resources.issue(resp.issue.id).get().discarded) {
        void resources.issue(resp.issue.id).invalidate();
        invalidatePersonal();
        return;
      }
      applyIssueCollectionChange({ type: "upsert", card: resp.card });
      resources.issue(resp.issue.id).write(() => resp.issue);
      resources.myWork.mutate((body) => mergePersonalCard(body, resp.card));
      // A status or owner change can move the row to another tab or person.
      invalidatePersonal();
      const warns = (resp.warnings ?? []).filter(Boolean);
      if (warns.length) {
        say("warn", `${verb} · ${warns.join(" · ")}`);
      } else {
        say("ok", verb);
      }
    },
    [say, invalidatePersonal],
  );

  const writeError = useCallback(
    (e: unknown, verb: string) => {
      const err = e as ApiError;
      // A delayed conflict snapshot can predate a newer move or removal.
      // Re-read the authorized collections instead of replaying its card.
      if (err.card) {
        cache.invalidate("issues");
        cache.invalidate("issue");
        invalidatePersonal();
      }
      say("err", `${verb} failed: ${err.message ?? e}`);
    },
    [say, invalidatePersonal],
  );

  /// Drag or drawer status change. `rev` is the card's if_rev token;
  /// Rollback only restores a row that is still speculative.
  const moveIssue = useCallback(
    (issue: IssueCard, status: string) => {
      if (block) {
        say("err", `writes are disabled — ${block}`);
        return;
      }
      if (issue.status === status) return;
      const rollback = optimisticIssueStatus(issue, status);
      api
        .patch(issue.id, { status }, issue.rev)
        .then((resp) => applyWrite(resp, `${issue.id} → ${status}`))
        .catch((e) => {
          rollback();
          writeError(e, `${issue.id} move`);
        });
    },
    [applyWrite, writeError, block, say],
  );

  /**
   * Open the shared detail for one issue. `nextDecision` carries the Home
   * decision that owns this opening; every other opener retires any hosted
   * decision immediately, so a late reply can never touch its successor.
   */
  const openWorkItem = useCallback((id: string, origin: WorkItemOrigin, nextDecision: HomeDecisionOpen | null = null) => {
    if (!openIdRef.current) workOpener.current = document.activeElement;
    decisionRef.current = nextDecision;
    setDecision(nextDecision);
    setWorkOrigin(origin);
    update((c) => ({ ...c, openId: id }));
  }, []);
  const openIssue = useCallback((id: string) => openWorkItem(id, "issue"), [openWorkItem]);
  const openHomeWork = useCallback((id: string) => openWorkItem(id, "home"), [openWorkItem]);
  const openHomeChatIssue = useCallback((id: string) => { openIssueView({ issue: id }); }, []);
  const openThreadsWork = useCallback((id: string) => openWorkItem(id, "threads"), [openWorkItem]);
  const closeIssue = useCallback(() => update((c) => ({ ...c, openId: null })), []);
  const rememberPersonal = useCallback((id: string) => {
    personalReturn.current = { id, scroll: window.scrollY };
  }, []);
  const openPersonal = useCallback((id: string) => {
    rememberPersonal(id);
    openWorkItem(id, "myWork");
  }, [rememberPersonal, openWorkItem]);
  const openDecision = useCallback((open: HomeDecisionOpen) => {
    const id = homeNeedIssueId(open.need);
    if (id === null) return;
    openWorkItem(id, "home", open);
  }, [openWorkItem]);
  /** Close the shared detail; My work gets its reading position back. */
  const closeWorkItem = useCallback(() => {
    const saved = effectiveOrigin === "myWork" ? personalReturn.current : null;
    setDecision(null);
    closeIssue();
    restoreDetailFocus(workOpener.current);
    if (saved !== null) requestAnimationFrame(() => window.scrollTo(0, saved.scroll));
  }, [effectiveOrigin, closeIssue]);
  /** A Home decision landed: mark the card, then move to the next reading item. */
  const finishDecision = useCallback((done: HomeDecisionOpen, _key: string, text: string) => {
    const outcome = applyDecisionDone(done, text, {
      decision: decisionRef.current,
      issueId: openIdRef.current,
      origin: effectiveOrigin,
    });
    if (outcome.kind === "ignored") return;
    if (outcome.kind === "closed") {
      closeWorkItem();
      return;
    }
    const id = homeNeedIssueId(outcome.next.need);
    if (id === null) closeWorkItem();
    else openWorkItem(id, "home", outcome.next);
  }, [effectiveOrigin, closeWorkItem, openWorkItem]);
  const openAgent = useCallback(
    (alias: string | null, tab?: AgentTab, profileId?: string) =>
      update((c) => ({ ...c, route: { screen: "agents", alias, profileId, ...(tab && tab !== "overview" ? { tab } : {}) } })),
    [],
  );

  return {
    applyWrite,
    writeError,
    moveIssue,
    openWorkItem,
    openIssue,
    openHomeWork,
    openHomeChatIssue,
    openThreadsWork,
    closeIssue,
    rememberPersonal,
    openPersonal,
    openDecision,
    closeWorkItem,
    finishDecision,
    openAgent,
  };
}
