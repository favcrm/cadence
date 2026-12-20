import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { api, ApiError } from "../../../lib/api";
import type { ConnectionProvider } from "../../../lib/types";
import {
  acceptsSmtp,
  acceptsToken,
  scopeHint,
  smtpPortTlsError,
} from "../connectionsView";
import { PRESETS, type Preset, type TlsMode } from "../hostedSmtpView";
import { errorCopy, openTrustedEntry } from "../../connections/credentialRequestView";
import { useProtectedEntry } from "../../connections/useProtectedEntry";
import { enrollErrorMessage, smtpRequiredScopes } from "./shared";

export interface UseAddConnectionFormOptions {
  providers: ConnectionProvider[];
  preset?: string | null;
  submitLabel?: string;
  onAdded: (id: string) => void;
}

export function useAddConnectionForm({
  providers,
  preset,
  submitLabel,
  onAdded,
}: UseAddConnectionFormOptions) {
  // CAD-1085: on a protected profile the trusted entry page is the only
  // credential collector; the legacy typed token/SMTP form is withheld.
  const protectedEntry = useProtectedEntry();
  const protectedOnly =
    protectedEntry.status === "ready" && protectedEntry.entry.configured;
  const candidates = providers.filter(
    (p) => p.descriptor_available && (acceptsToken(p) || acceptsSmtp(p)),
  );
  // The providers load behind the resource: the canonical selection is
  // captured ONCE at mount — the preset, else the first candidate, else
  // "" (choose-service). It never re-reads a later candidate as a
  // fallback, so a refresh that removes the default can never silently
  // retarget a typed credential at a different provider.
  const [explicit, setExplicit] = useState<string>(preset ?? candidates[0]?.provider ?? "");
  const provider = explicit;
  const [account, setAccount] = useState("");
  const [token, setToken] = useState("");
  const [acceptRisk, setAcceptRisk] = useState(false);
  const [riskNeeded, setRiskNeeded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const chosen = providers.find((p) => p.provider === provider) ?? null;
  const hint = chosen ? scopeHint(chosen) : [];
  // Token setup is an explicit per-scope choice, never the union.
  const [scopePicks, setScopePicks] = useState<Set<string>>(new Set());
  // When a provider offers both shapes the method is an explicit choice;
  // there is no automatic combination.
  const bothShapes = chosen !== null && acceptsToken(chosen) && acceptsSmtp(chosen);
  const [method, setMethod] = useState<"token" | "smtp" | null>(null);
  const smtpShape =
    chosen !== null &&
    acceptsSmtp(chosen) &&
    (!acceptsToken(chosen) || (bothShapes && method === "smtp"));
  const methodPending = bothShapes && method === null;
  // SMTP senders enroll typed transport material instead of an
  // opaque token; the shape follows the chosen provider.
  const [smtpPreset, setSmtpPreset] = useState<Preset>(PRESETS[0]);
  const [smtp, setSmtp] = useState({
    host: PRESETS[0].host,
    port: "465",
    tls_mode: "implicit" as TlsMode,
    username: "",
    sender: "",
    sender_name: "",
  });
  const customSmtp = smtpShape && smtpPreset.id === "other";

  // CAD-1319 review: every in-flight enroll request is bound to a draft
  // generation. Any draft-context change — reset, provider, method,
  // preset, descriptor fingerprint or unmount — bumps it, so a late
  // completion can never navigate, set an error/risk state on a newer
  // draft, clear a newer secret or release a newer request's `busy`.
  // An invalidated success is still a real enrollment on the daemon —
  // the response is dropped silently here, never claimed "not stored".
  const requestGen = useRef(0);
  const live = (gen: number) => gen === requestGen.current;
  // Commit-phase cleanup: an unmount driven by a synchronous store
  // change (or an operator-loss meta swap) invalidates in-flight enroll
  // before the blocked view commits — a passive cleanup would leave a
  // window where the old completion still reads as live.
  useLayoutEffect(() => {
    return () => {
      requestGen.current += 1; // unmount invalidates any in-flight enroll
    };
  }, []);

  const resetDraft = () => {
    requestGen.current += 1; // an in-flight request's settle can no longer act
    setToken("");
    setScopePicks(new Set());
    setAccount("");
    setAcceptRisk(false);
    setRiskNeeded(false);
    setError(null);
    setBusy(false); // release the superseded request's busy — it stays ignored
    setMethod(null);
    setSmtpPreset(PRESETS[0]);
    setSmtp({
      host: PRESETS[0].host,
      port: "465",
      tls_mode: "implicit",
      username: "",
      sender: "",
      sender_name: "",
    });
  };

  // The selection's semantic fingerprint: provider + registration digest
  // + descriptor revision + enrollment shapes. A refresh that changes any
  // of them (registration rolled, descriptor re-reviewed, shapes gained
  // or lost) invalidates the in-flight draft — secret, method, account
  // and consent reset — while the canonical provider stays selected.
  const fingerprint = chosen
    ? `${chosen.provider}:${chosen.registration_digest ?? "x"}:${chosen.descriptor?.revision ?? "x"}:${(chosen.descriptor?.enrollment_shapes ?? []).join(",")}`
    : provider === "" ? "none" : `gone:${provider}`;
  const prevFingerprint = useRef<string | null>(null);
  useEffect(() => {
    if (prevFingerprint.current !== null && prevFingerprint.current !== fingerprint) {
      resetDraft();
    }
    prevFingerprint.current = fingerprint;
  }, [fingerprint]);

  const chooseProvider = (next: string) => {
    setExplicit(next);
    resetDraft();
  };

  const chooseMethod = (next: "token" | "smtp") => {
    // A method change discards the whole prior draft — the SMTP
    // transport/login/sender, the token, the account hint and the
    // consent never carry across.
    resetDraft();
    setMethod(next);
  };

  const choosePreset = (next: Preset) => {
    // A preset change retargets the SMTP service: a different mail
    // server is a different draft context — an in-flight request's
    // completion, the password and the custody consent never carry into
    // it. The non-secret account/sender fields may stay; transport
    // follows the new preset's paired host/port/TLS.
    requestGen.current += 1;
    setSmtpPreset(next);
    setToken("");
    setAcceptRisk(false);
    setRiskNeeded(false);
    setBusy(false); // release the superseded request's busy — it stays ignored
    setSmtp((cur) => ({ ...cur, host: next.host, tls_mode: next.tls, port: String(next.port) }));
    setError(null);
  };

  const toggleScope = (scope: string) => {
    setScopePicks((cur) => {
      const next = new Set(cur);
      if (next.has(scope)) next.delete(scope);
      else next.add(scope);
      return next;
    });
  };

  const submit = () => {
    if (busy || provider === "" || unavailable || methodPending) return;
    setRiskNeeded(false);
    const cleanedAccount = account.trim();
    // CAD-1013 SMTP simplification: an SMTP sender enrolls exactly the
    // send capability's reviewed scope — not operator-typed, and never
    // the union of every provider permission. Token providers take the
    // operator's explicit per-scope choice, not a typed union.
    const wanted = smtpShape
      ? smtpRequiredScopes(chosen)
      : hint.filter((s) => scopePicks.has(s));
    if (smtpShape && wanted.length === 0) {
      // No reviewed send capability on this provider — SMTP enrollment is
      // unsupported here; do not widen the grant to unrelated permissions.
      setError(
        "This provider does not offer SMTP sending — it has no reviewed send permission to enroll.",
      );
      return;
    }
    if (!provider || cleanedAccount === "" || wanted.length === 0) {
      setError(
        smtpShape
          ? "Name this email account and fill in the SMTP details below."
          : "Choose a provider, fill in the account and tick at least one permission.",
      );
      return;
    }
    if (smtpShape) {
      const port = smtp.port.trim();
      if (
        smtp.host.trim() === "" || port === "" || !/^\d+$/.test(port) ||
        smtp.username.trim() === "" || token.trim() === "" || smtp.sender.trim() === ""
      ) {
        setError("Fill in the host, port, login, password and sender address for the SMTP sender.");
        return;
      }
      const portTlsError = smtpPortTlsError(smtp.host.trim(), port, smtp.tls_mode);
      if (portTlsError) {
        setError(portTlsError);
        return;
      }
      setBusy(true);
      setError(null);
      const gen = requestGen.current;
      api
        .connectionCreate({
          provider,
          account: cleanedAccount,
          shape: "smtp",
          host: smtp.host.trim(),
          port: Number(port),
          tls_mode: smtp.tls_mode,
          username: smtp.username.trim(),
          secret: token.trim(),
          sender: smtp.sender.trim(),
          ...(smtp.sender_name.trim() ? { sender_name: smtp.sender_name.trim() } : {}),
          scopes: wanted,
          ...(acceptRisk ? { accept_same_uid_risk: true } : {}),
        })
        .then((out) => {
          // Only a completion on the exact draft context that issued the
          // request may navigate. An obsolete/unmounted draft drops the
          // result — it may still be a real enrollment; it is simply not
          // this draft's to claim.
          if (!live(gen)) return;
          onAdded(out.connection.id);
        })
        // CAD-1013: typed-code safe reason — never the raw downstream
        // message, which can echo the SMTP host/password just typed.
        // custody_unprotected surfaces the risk toggle near Save.
        .catch((e: ApiError) => {
          if (!live(gen)) return; // never clobber a newer draft's state
          setRiskNeeded(e instanceof ApiError && e.code === "custody_unprotected");
          setError(enrollErrorMessage(e));
        })
        .finally(() => {
          if (!live(gen)) return;
          // The password crossed this one request into daemon
          // custody. It must not survive in the form, whatever the
          // outcome.
          setToken("");
          setBusy(false);
        });
      return;
    }
    if (methodPending) {
      setError("Choose how to connect this service — token or SMTP.");
      return;
    }
    if (token.trim() === "") {
      setError("Fill in the account, tick at least one permission and enter the token.");
      return;
    }
    setBusy(true);
    setError(null);
    const gen = requestGen.current;
    api
      .connectionCreate({
        provider,
        account: cleanedAccount,
        shape: "token",
        token: token.trim(),
        scopes: wanted,
        ...(acceptRisk ? { accept_same_uid_risk: true } : {}),
      })
      .then((out) => {
        if (!live(gen)) return; // obsolete/unmounted draft — never navigate
        onAdded(out.connection.id);
      })
      // CAD-1013: typed-code safe reason — never raw downstream text.
      .catch((e: ApiError) => {
        if (!live(gen)) return;
        setRiskNeeded(e instanceof ApiError && e.code === "custody_unprotected");
        setError(enrollErrorMessage(e));
      })
      .finally(() => {
        if (!live(gen)) return;
        // The credential crossed this one request into daemon custody.
        // It must not survive in the form, whatever the outcome.
        setToken("");
        setBusy(false);
      });
  };

  // CAD-1085: the protected path. It creates a metadata-only request and
  // opens the trusted entry page; the operator types the credential,
  // account handle and (for SMTP) transport there, never in this form.
  const protectedEnroll = () => {
    if (busy || provider === "" || unavailable || methodPending) return;
    const wanted = smtpShape
      ? smtpRequiredScopes(chosen)
      : hint.filter((s) => scopePicks.has(s));
    if (wanted.length === 0) {
      setError(
        smtpShape
          ? "This provider does not offer SMTP sending — it has no reviewed send permission to enroll."
          : "Tick at least one reviewed permission before requesting protected enrollment.",
      );
      return;
    }
    setBusy(true);
    setError(null);
    const gen = requestGen.current;
    api
      .credentialRequestCreate({
        provider,
        verb: "enroll",
        shape: smtpShape ? "smtp" : "token",
        scopes: wanted,
      })
      .then(({ request }) => {
        if (!live(gen)) return;
        setToken("");
        if (!openTrustedEntry(request)) {
          setError(errorCopy("unsupported_deployment"));
        }
      })
      .catch((e: ApiError) => {
        if (!live(gen)) return;
        setError(errorCopy(e.code));
      })
      .finally(() => {
        if (!live(gen)) return;
        setBusy(false);
      });
  };

  // provider === "" is the choose-service placeholder; a selected
  // provider that is not currently enrollable (removed from the
  // registry, or its descriptor/shapes gone) is `unavailable`. Either
  // disables submission and never sends a draft.
  const unavailable = provider !== "" && !candidates.some((p) => p.provider === provider);
  const cannotSubmit = busy || provider === "" || unavailable || methodPending;
  const primaryLabel = submitLabel ?? "Add connection";

  return {
    protectedOnly,
    candidates,
    provider,
    chosen,
    hint,
    bothShapes,
    smtpShape,
    method,
    methodPending,
    smtpPreset,
    smtp,
    setSmtp,
    customSmtp,
    account,
    setAccount,
    token,
    setToken,
    scopePicks,
    acceptRisk,
    setAcceptRisk,
    riskNeeded,
    busy,
    error,
    unavailable,
    cannotSubmit,
    primaryLabel,
    chooseProvider,
    chooseMethod,
    choosePreset,
    toggleScope,
    submit,
    protectedEnroll,
  };
}
