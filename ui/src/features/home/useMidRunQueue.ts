import { useCallback, useEffect, useRef, useState } from "react";
import type { ComposerSend } from "../app-shell/chat/Composer";
import { dequeueNextOnIdle, enqueueNextTurn, type QueuedSteeringItem } from "./midRunSteering";

type DispatchPhase = "idle" | "sending" | "awaiting_turn_start";

/**
 * Serializes queued mid-run follow-up turns so at most one queued item dispatches per completed turn,
 * even when state re-renders or server stream updates lag behind `sendToMaster`.
 */
export function useQueuedTurnDispatcher({
  busy,
  blocked,
  conversationKey,
  onDispatch,
}: {
  busy: boolean;
  blocked: boolean;
  conversationKey: string | null | undefined;
  onDispatch: (send: ComposerSend) => void | Promise<unknown>;
}) {
  const [queued, setQueued] = useState<QueuedSteeringItem[]>([]);
  const [, setDispatchTick] = useState(0);
  const dispatchedIds = useRef<Set<string>>(new Set());
  const phaseRef = useRef<DispatchPhase>("idle");
  const sawBusyDuringSendRef = useRef(false);
  const busyRef = useRef(busy);
  const blockedRef = useRef(blocked);
  const onDispatchRef = useRef(onDispatch);
  const prevConversationRef = useRef(conversationKey ?? null);

  busyRef.current = busy;
  blockedRef.current = blocked;
  onDispatchRef.current = onDispatch;

  const normalizedConversation = conversationKey ?? null;
  useEffect(() => {
    if (prevConversationRef.current === normalizedConversation) return;
    prevConversationRef.current = normalizedConversation;
    phaseRef.current = "idle";
    sawBusyDuringSendRef.current = false;
    dispatchedIds.current.clear();
    setQueued([]);
  }, [normalizedConversation]);

  useEffect(() => {
    if (busy) {
      if (phaseRef.current === "sending") {
        sawBusyDuringSendRef.current = true;
      } else if (phaseRef.current === "awaiting_turn_start") {
        phaseRef.current = "idle";
      }
      return;
    }

    if (blocked) {
      if (phaseRef.current === "awaiting_turn_start") {
        phaseRef.current = "idle";
      }
      return;
    }

    if (phaseRef.current !== "idle" || queued.length === 0) return;

    const { head, rest } = dequeueNextOnIdle(queued, dispatchedIds.current);
    if (!head) {
      setQueued([]);
      return;
    }

    dispatchedIds.current.add(head.id);
    phaseRef.current = "sending";
    sawBusyDuringSendRef.current = false;
    setQueued(rest);

    Promise.resolve(onDispatchRef.current(head.send)).then(
      () => {
        const turnObserved = busyRef.current || sawBusyDuringSendRef.current;
        sawBusyDuringSendRef.current = false;
        if (turnObserved) {
          phaseRef.current = "idle";
          // If the turn started and already returned idle before the promise settled,
          // schedule one effect re-check so the next queued turn can advance cleanly.
          if (!busyRef.current && !blockedRef.current) {
            setDispatchTick((tick) => tick + 1);
          }
        } else {
          // Wait until `busy` observes the newly dispatched turn before releasing the latch.
          phaseRef.current = "awaiting_turn_start";
        }
      },
      () => {
        sawBusyDuringSendRef.current = false;
        phaseRef.current = "idle";
      },
    );
  }, [busy, blocked, queued]);

  const enqueue = useCallback((send: ComposerSend, id: string, createdAt = Date.now()) => {
    setQueued((prev) => enqueueNextTurn(prev, send, id, createdAt));
  }, []);

  const clear = useCallback(() => {
    setQueued([]);
    dispatchedIds.current.clear();
    if (phaseRef.current === "awaiting_turn_start") {
      phaseRef.current = "idle";
    }
  }, []);

  return {
    queuedCount: queued.length,
    enqueue,
    clear,
  };
}
