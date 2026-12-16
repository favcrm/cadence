import { useCallback, useEffect, useState, type FormEvent } from "react";
import Button from "../../ui/Button";
import { IconCheck, IconConnection, IconWarning } from "../../ui/icons";
import { errorMessage } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import { encodeQrMatrix, qrSvgPath } from "../settings/qrCode";
import {
  fetchHomeWhatsAppOnboarding,
  requestHomeWhatsAppPairingCode,
  runHomeWhatsAppOnboardingAction,
  type LinkedWhatsAppSnapshot,
} from "../workspace-apps/whatsappSettings";

type PairTab = "code" | "qr";

export default function HomeWhatsAppPairCard({
  defaultOpen = false,
  disabled = false,
}: {
  defaultOpen?: boolean;
  disabled?: boolean;
}) {
  const t = useTranslate();
  const [viewerRole, setViewerRole] = useState<"owner" | "member" | null>(null);
  const [linked, setLinked] = useState<LinkedWhatsAppSnapshot | null>(null);
  const [expanded, setExpanded] = useState(defaultOpen);
  const [tab, setTab] = useState<PairTab>("code");
  const [phone, setPhone] = useState("");
  const [busy, setBusy] = useState<"code" | "qr" | "stop" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  const loadStatus = useCallback(async (signal?: AbortSignal) => {
    try {
      const res = await fetchHomeWhatsAppOnboarding({ signal });
      if (!res) {
        setLinked(null);
        return;
      }
      setViewerRole(res.viewer_role);
      setLinked(res.linked);
    } catch {
      // Non-fatal on Day-0 home: leave card hidden if unavailable or mocked.
    }
  }, []);

  useEffect(() => {
    const controller = new AbortController();
    void loadStatus(controller.signal);
    return () => controller.abort();
  }, [loadStatus]);

  useEffect(() => {
    if (defaultOpen) setExpanded(true);
  }, [defaultOpen]);

  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1800);
    return () => window.clearTimeout(timer);
  }, [copied]);

  const pollActive =
    viewerRole === "owner" &&
    linked?.available === true &&
    linked.granted &&
    (linked.state === "pairing" || linked.state === "connecting");

  useEffect(() => {
    if (!pollActive) return;
    const timer = setInterval(() => {
      if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
      void loadStatus();
    }, 3_000);
    return () => clearInterval(timer);
  }, [pollActive, loadStatus]);

  if (viewerRole !== "owner" || !linked || !linked.available || !linked.granted) {
    return null;
  }

  if (linked.connected || linked.state === "connected") {
    return (
      <div className="day0-wa-connected" role="status" data-day0-wa-connected="true">
        <IconCheck size={15} />
        <span>{t("WhatsApp linked — ready for live customer replies")}</span>
      </div>
    );
  }

  const handleRequestCode = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy || disabled) return;
    setBusy("code");
    setError(null);
    setCopied(false);
    try {
      const next = await requestHomeWhatsAppPairingCode(phone);
      setLinked(next);
      setTab("code");
    } catch (err) {
      setError(t(errorMessage(err, "Could not generate WhatsApp pairing code.")));
    } finally {
      setBusy(null);
    }
  };

  const handleStartQr = async () => {
    if (busy || disabled) return;
    setBusy("qr");
    setError(null);
    try {
      const next = await runHomeWhatsAppOnboardingAction("start");
      setLinked(next);
    } catch (err) {
      setError(t(errorMessage(err, "Could not update Linked WhatsApp device.")));
    } finally {
      setBusy(null);
    }
  };

  const handleStop = async () => {
    if (busy || disabled) return;
    setBusy("stop");
    setError(null);
    try {
      const next = await runHomeWhatsAppOnboardingAction("stop");
      setLinked(next);
    } catch (err) {
      setError(t(errorMessage(err, "Could not update Linked WhatsApp device.")));
    } finally {
      setBusy(null);
    }
  };

  const qrMatrix =
    tab === "qr" && linked.state === "pairing" && linked.qr
      ? encodeQrMatrix(linked.qr, { ecLevel: "L" })
      : null;

  return (
    <div className="day0-wa-card" data-day0-wa-pair="true">
      <div className="day0-wa-head">
        <div className="day0-wa-head-copy">
          <span className="day0-icon-tile tile-ok" aria-hidden="true">
            <IconConnection size={16} />
          </span>
          <div>
            <div className="day0-wa-title-row">
              <strong>{t("Connect WhatsApp (14-day free trial)")}</strong>
              <span className="chip chip-accent">{t("Free Trial")}</span>
            </div>
            <p className="day0-wa-sub">
              {t("Link directly on this phone with an 8-digit code — no second screen needed.")}
            </p>
          </div>
        </div>
        <Button
          size="sm"
          variant={expanded ? "ghost" : "primary"}
          disabled={disabled}
          aria-expanded={expanded}
          onClick={() => setExpanded((open) => !open)}
        >
          {expanded ? t("Hide") : t("Link WhatsApp")}
        </Button>
      </div>

      {expanded ? (
        <div className="day0-wa-body">
          <div className="day0-wa-tabs" role="tablist" aria-label={t("WhatsApp pairing method")}>
            <button
              type="button"
              role="tab"
              aria-selected={tab === "code"}
              className={tab === "code" ? "day0-wa-tab is-active" : "day0-wa-tab"}
              onClick={() => setTab("code")}
            >
              {t("Phone code (mobile best)")}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={tab === "qr"}
              className={tab === "qr" ? "day0-wa-tab is-active" : "day0-wa-tab"}
              onClick={() => setTab("qr")}
            >
              {t("QR code (desktop)")}
            </button>
          </div>

          {error ? (
            <div className="day0-wa-error" role="alert">
              <IconWarning size={14} />
              <span>{error}</span>
            </div>
          ) : null}

          {tab === "code" ? (
            <div className="day0-wa-panel">
              <form noValidate className="day0-wa-form" onSubmit={(e) => void handleRequestCode(e)}>
                <input
                  type="tel"
                  className="day0-wa-input"
                  value={phone}
                  onChange={(event) => setPhone(event.target.value)}
                  placeholder="+852 9123 4567"
                  aria-label={t("WhatsApp phone number")}
                  disabled={disabled || busy !== null}
                />
                <Button
                  type="submit"
                  variant="primary"
                  size="sm"
                  loading={busy === "code"}
                  disabled={disabled || busy !== null}
                >
                  {t("Get 8-digit code")}
                </Button>
              </form>

              {linked.state === "pairing" && linked.pairing_code ? (
                <div className="day0-wa-code-box" role="status">
                  <div className="day0-wa-code-row">
                    <code className="day0-wa-code">{linked.pairing_code}</code>
                    <Button
                      size="sm"
                      onClick={() => {
                        const code = linked.pairing_code ?? "";
                        if (!code || typeof navigator === "undefined" || !navigator.clipboard?.writeText) {
                          return;
                        }
                        void navigator.clipboard.writeText(code).then(
                          () => setCopied(true),
                          () => setCopied(false),
                        );
                      }}
                    >
                      {copied ? t("Copied") : t("Copy code")}
                    </Button>
                  </div>
                  <ol className="day0-wa-steps">
                    <li>{t("Open WhatsApp → Settings → Linked Devices → Link a Device.")}</li>
                    <li>{t("Tap 'Link with phone number instead' at the bottom.")}</li>
                    <li>{t("Enter the 8-digit code above to finish linking.")}</li>
                  </ol>
                </div>
              ) : null}
            </div>
          ) : (
            <div className="day0-wa-panel">
              {qrMatrix ? (
                <div className="day0-wa-qr-row">
                  <div className="day0-wa-qr-box">
                    <svg
                      viewBox={`-4 -4 ${qrMatrix.size + 8} ${qrMatrix.size + 8}`}
                      width={184}
                      height={184}
                      role="img"
                      aria-label={t("WhatsApp pairing QR code")}
                    >
                      <rect
                        x={-4}
                        y={-4}
                        width={qrMatrix.size + 8}
                        height={qrMatrix.size + 8}
                        fill="#ffffff"
                      />
                      <path d={qrSvgPath(qrMatrix)} fill="#000000" />
                    </svg>
                  </div>
                  <div className="day0-wa-qr-copy">
                    <p>{t("Point another phone or camera at this QR via WhatsApp → Linked Devices.")}</p>
                    <div className="day0-wa-actions">
                      <Button size="sm" variant="ghost" disabled={busy !== null} onClick={() => void handleStop()}>
                        {t("Cancel")}
                      </Button>
                    </div>
                  </div>
                </div>
              ) : (
                <div className="day0-wa-actions">
                  <Button
                    size="sm"
                    variant="primary"
                    loading={busy === "qr"}
                    disabled={disabled || busy !== null}
                    onClick={() => void handleStartQr()}
                  >
                    {linked.state === "connecting" ? t("Starting WhatsApp session…") : t("Generate QR code")}
                  </Button>
                </div>
              )}
            </div>
          )}
        </div>
      ) : null}
    </div>
  );
}
