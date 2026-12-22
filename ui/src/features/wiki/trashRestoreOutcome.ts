import { WikiError } from "./api";

export type TrashOutcomeTone = "ok" | "warn" | "fail";

export interface TrashOutcome {
  tone: TrashOutcomeTone;
  title: string;
  body: string;
  /** The board's own refusal text, shown verbatim and never reworded. */
  detail?: string;
  /** A stable board code (e.g. `custody_unverified`), shown as data. */
  code?: string | null;
  retry?: boolean;
  reload?: boolean;
}

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function isAbortError(error: unknown): boolean {
  if (typeof error !== "object" || error === null || !("name" in error)) return false;
  return error.name === "AbortError";
}

export function classifyRestoreRefusal(caught: unknown): {
  outcome: TrashOutcome;
  serverBlock?: { text: string; code: string | null };
  focusInput: boolean;
} {
  const refusal = caught instanceof WikiError ? caught : null;
  const focusInput = refusal?.status === 409 || refusal?.status === 400;
  if (refusal?.status === 403) {
    return {
      outcome: {
        tone: "fail",
        title: "Restore is operator-only",
        body: "The board refused the restore before any write.",
        detail: refusal.message,
        code: refusal.code ?? null,
      },
      focusInput,
    };
  }
  if (refusal?.code === "custody_unverified") {
    const serverBlock = {
      code: "custody_unverified",
      text: "The board cannot prove custody of this landing’s stored bytes, so it refused the restore. A digest checkpoint from an older board is not custody; this screen will not treat one as permission.",
    };
    return {
      outcome: {
        tone: "warn",
        title: "Restore blocked — custody not verified",
        body: serverBlock.text,
        detail: refusal.message,
        code: serverBlock.code,
      },
      serverBlock,
      focusInput,
    };
  }
  if (refusal?.code === "verification_required") {
    const serverBlock = {
      code: "verification_required",
      text: "This board wants a digest checkpoint before a large restore. A checkpoint counts files once; it does not prove their bytes are still there, so this screen does not use one as permission to restore.",
    };
    return {
      outcome: {
        tone: "warn",
        title: "Restore blocked — a checkpoint is not custody",
        body: serverBlock.text,
        detail: refusal.message,
        code: serverBlock.code,
      },
      serverBlock,
      focusInput,
    };
  }
  if (refusal?.status === 409) {
    return {
      outcome: {
        tone: "warn",
        title: refusal.code === "path_conflict" ? "That destination already exists" : "The board refused the restore",
        body: refusal.code === "path_conflict"
          ? "Nothing was written. Choose another destination and restore again."
          : "The board refused this request. Reload Trash before retrying if the result is uncertain.",
        detail: refusal.message,
        code: refusal.code ?? null,
        ...(refusal.code === "path_conflict" ? {} : { reload: true }),
      },
      focusInput,
    };
  }
  if (refusal?.status === 404) {
    return {
      outcome: {
        tone: "fail",
        title: "The landing or stored bytes are unavailable",
        body: "The board refused the restore. Reload Trash to check whether the landing is still available.",
        detail: refusal.message,
        code: refusal.code ?? null,
        reload: true,
      },
      focusInput,
    };
  }
  if (refusal?.status === 503 && refusal.code === "capability_unavailable") {
    return {
      outcome: {
        tone: "warn",
        title: "The stored bytes could not be checked",
        body: "The board could not verify the landing, so nothing was restored. Retry when storage answers.",
        detail: refusal.message,
        code: refusal.code ?? null,
        retry: true,
      },
      focusInput,
    };
  }
  if (refusal?.status === 400) {
    return {
      outcome: {
        tone: "fail",
        title: "That destination was refused",
        body: "The board refused this request. Reload Trash before retrying if the result is uncertain.",
        detail: refusal.message,
        code: refusal.code ?? null,
        ...(refusal.code === "invalid_request" ? {} : { reload: true }),
      },
      focusInput,
    };
  }
  // A failed or malformed answer is not proof that the move did not happen.
  return {
    outcome: {
      tone: "warn",
      title: "The restore was not confirmed",
      body: "The board did not confirm whether the landing moved. Reload Trash and check the list before trying again.",
      ...(refusal ? { detail: refusal.message, code: refusal.code ?? null } : { detail: errorMessage(caught) }),
      reload: true,
    },
    focusInput,
  };
}
