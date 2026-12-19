import { useEffect, useRef, useState } from "react";
import { api, ApiError } from "../../../lib/api";
import type { Connection, ConnectionProvider } from "../../../lib/types";
import { errorCopy, openTrustedEntry } from "../../connections/credentialRequestView";
import { useProtectedEntry } from "../../connections/useProtectedEntry";
import {
  canManage,
  hostedAccount,
  isAvailable,
  isSmtpSender,
  pinWord,
  readinessText,
  smtpErrorMessage,
  verificationSupport,
  type VerificationOutcome,
} from "../connectionsView";

export function useConnectionDetailActions({
  row,
  provider,
  capabilities,
  canWrite,
  providerMetaPending,
  onChanged,
}: {
  row: Connection;
  provider?: ConnectionProvider | null;
  capabilities: string | null;
  canWrite: boolean;
  providerMetaPending: boolean;
  onChanged: () => void;
}) {
  // CAD-1085: a protected profile collects secrets only on the pinned
  // trusted origin. The legacy direct-input controls are absent there.
  const protectedEntry = useProtectedEntry();
  const entryRequired =
    protectedEntry.status === "ready" && protectedEntry.entry.configured;
  const [rotating, setRotating] = useState(false);
  const [revoking, setRevoking] = useState(false);
  const [checking, setChecking] = useState(false);
  const [testing, setTesting] = useState(false);
  const [note, setNote] = useState<{ ok: boolean; warn?: boolean; text: string; suffix?: string } | null>(null);
  const [verifyNote, setVerifyNote] = useState<VerificationOutcome | null>(null);
  const managed = canManage(row);
  const hosted = hostedAccount(row);
  const shownCapabilities =
    capabilities ?? (row.read?.qualified === true ? row.read.slug : null);
  const verify = providerMetaPending
    ? { supported: false, reason: "" }
    : verificationSupport(provider ?? null);
  // The broker's test is admissible only for a writable operator on an
  // enrolled SMTP sender whose provider advertises the reviewed
  // smtp-login-no-send-v1 operation and whose live row is available — a
  // built-in, a read-only viewer, an unadvertised provider or a
  // manifest-mismatched/unreadable sender never sees an enabled Test.
  const testable =
    canWrite &&
    managed &&
    isSmtpSender(row) &&
    verify.supported &&
    isAvailable(row) &&
    row.status.manifest_status === "matched";
  // Each check/test is bound to a monotonically increasing generation and
  // the exact live context it was issued against — the connection's id,
  // credential revision and registration digest, plus the caller's
  // authority and the provider's advertised support. A rotation,
  // provider re-registration, a registry/support change, a sign-out or a
  // disconnect/selection change produces a new context: it bumps the
  // generation and clears the note so a late response can never
  // overwrite newer state, and a response that does not match the live
  // context is treated as stale, not as evidence about the current
  // account.
  const checkGen = useRef(0);
  const latestCtx = useRef("");
  const context = `${row.id}:${row.revision ?? "x"}:${row.registration_digest ?? "x"}:${provider?.registration_digest ?? "x"}:${canWrite}:${verify.supported}:${isAvailable(row)}:${row.status.manifest_status}`;
  useEffect(() => {
    latestCtx.current = context;
  }, [context]);
  useEffect(() => {
    checkGen.current += 1;
    latestCtx.current = context;
    setNote(null);
    setVerifyNote(null);
    setChecking(false);
    setTesting(false);
  }, [context]);
  useEffect(() => {
    return () => {
      checkGen.current += 1; // unmount invalidates any in-flight check
    };
  }, []);

  const check = () => {
    if (checking) return;
    const gen = ++checkGen.current;
    const want = { id: row.id, revision: row.revision ?? null, registration_digest: row.registration_digest ?? null };
    setChecking(true);
    setNote(null);
    api
      .connectionCheck(row.id)
      .then((out) => {
        if (gen !== checkGen.current) return; // a newer context superseded this
        // No fallback to the request's row: an absent or malformed
        // connection, or one whose identity/revision/registration no
        // longer matches what was checked, is a fixed secret-safe
        // configuration error — never the old row re-shown as healthy.
        const c = out && typeof out === "object" ? out.connection : null;
        const identityMatches =
          c !== null &&
          c.id === want.id &&
          (c.revision ?? null) === want.revision &&
          (c.registration_digest ?? null) === want.registration_digest;
        if (c == null || typeof c !== "object" || !identityMatches) {
          setNote({
            ok: false,
            text: "The check did not return this connection's current state — treat this as a configuration problem, not a connection that works.",
          });
          return;
        }
        const smtpErr = smtpErrorMessage(c);
        if (!isAvailable(c) || smtpErr !== null) {
          setNote({
            ok: false,
            text: readinessText(c) + (smtpErr ? " " + smtpErr : ""),
            suffix: "Fix the configuration, then check again.",
          });
        } else if (c.status.manifest_status !== "matched") {
          setNote({
            ok: false,
            warn: true,
            text: pinWord(c.status),
            suffix: "— the local configuration is present but its deployment does not match the reviewed contract, so this is not a verified connection.",
          });
        } else {
          setNote({
            ok: true,
            text: "Configuration available — local inspection only. No provider effect was sent and this proves no upstream connectivity.",
          });
        }
        onChanged();
      })
      .catch(() => {
        if (gen !== checkGen.current) return;
        setNote({
          ok: false,
          text: "The local configuration could not be read — treat this as a configuration problem, not a connection that works.",
        });
      })
      .finally(() => {
        if (gen === checkGen.current) setChecking(false);
      });
  };

  // CAD-1085 r3: verification is the human's explicit act on the trusted
  // entry page, bound to a stable request ID and a one-use nonce. This
  // button only creates that metadata request; the page performs exactly
  // one AUTH and never sends mail.
  const verifyViaEntry = () => {
    if (testing) return;
    setTesting(true);
    setVerifyNote(null);
    api
      .credentialRequestCreate({
        provider: row.provider,
        verb: "verify",
        connection_id: row.id,
        ...(row.revision !== null ? { expected_credential_revision: row.revision } : {}),
      })
      .then(({ request }) => {
        if (!openTrustedEntry(request)) {
          setVerifyNote({
            ok: false,
            stale: false,
            checkedAt: null,
            text: errorCopy("unsupported_deployment"),
          });
        }
      })
      .catch((error: unknown) => {
        const code = error instanceof ApiError ? error.code : null;
        setVerifyNote({
          ok: false,
          stale: false,
          checkedAt: null,
          text: errorCopy(code),
        });
      })
      .finally(() => setTesting(false));
  };

  // Rotation's secret also belongs on the trusted page, never in this form.
  const rotateViaEntry = () => {
    if (testing) return;
    setTesting(true);
    setVerifyNote(null);
    api
      .credentialRequestCreate({
        provider: row.provider,
        verb: "rotate",
        connection_id: row.id,
        ...(row.revision !== null ? { expected_credential_revision: row.revision } : {}),
      })
      .then(({ request }) => {
        if (!openTrustedEntry(request)) {
          setVerifyNote({
            ok: false,
            stale: false,
            checkedAt: null,
            text: errorCopy("unsupported_deployment"),
          });
        }
      })
      .catch((error: unknown) => {
        const code = error instanceof ApiError ? error.code : null;
        setVerifyNote({
          ok: false,
          stale: false,
          checkedAt: null,
          text: errorCopy(code),
        });
      })
      .finally(() => setTesting(false));
  };

  return {
    rotating,
    setRotating,
    revoking,
    setRevoking,
    checking,
    testing,
    note,
    verifyNote,
    managed,
    hosted,
    shownCapabilities,
    verify,
    testable,
    entryRequired,
    check,
    verifyViaEntry,
    rotateViaEntry,
  };
}
