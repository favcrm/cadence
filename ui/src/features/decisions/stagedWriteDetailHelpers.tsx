import type { ReactNode } from "react";
import { isolate, reasonText, type StagedChange } from "./stagedWrite";
import type { DecisionNotice } from "./useDecisions";

export type Say = (english: string) => string;

/** The record link is the API's word; only a same-origin path or an https link is followed. */
export function safeLink(href: string | null): string | null {
  if (href === null) return null;
  if (href.startsWith("/") && !href.startsWith("//")) return href;
  return href.startsWith("https://") ? href : null;
}

/** Text from the API is isolated: a bidi override in it cannot reach the words around it. */
export const B = ({ children }: { children: ReactNode }) => <bdi>{typeof children === "string" ? isolate(children) : children}</bdi>;

/** Fill `{name}` in a translated template with a node. */
export function fill(template: string, values: Record<string, ReactNode>): ReactNode[] {
  return template.split(/(\{\w+\})/).map((part, i) => {
    const key = /^\{(\w+)\}$/.exec(part)?.[1];
    return key !== undefined && key in values ? <span key={i}>{values[key]}</span> : part;
  });
}

/** A value shown as data: wrapped, never cut, never styled as UI. `empty`: nothing was there to clear. */
export function Data({ v, t, empty = false }: { v: string | null | undefined; t: Say; empty?: boolean }) {
  if (v === null) return <em className="dx-none">{empty ? t("Empty") : t("(cleared)")}</em>;
  if (v === "") return <em className="dx-none">{t("(empty text)")}</em>;
  if (v === undefined) return null;
  return (
    <span className="dx-v">
      <B>{v}</B>
    </span>
  );
}

export function ChangeRow({ change, update, create, t }: { change: StagedChange; update: boolean; create: boolean; t: Say }) {
  // A create has nothing to compare with: its fields are just the values.
  const compared = change.kind !== "added" || update;
  return (
    <div className="dx-row">
      <dt>
        <B>{change.label.trim() === "" ? t("(unnamed field)") : change.label}</B>
      </dt>
      <dd>
        {compared && (
          <>
            {change.before === null || change.before === undefined ? (
              <span className="dx-was">—</span>
            ) : (
              <span className="dx-was">
                <Data v={change.before} t={t} />
              </span>
            )}{" "}
            <span aria-hidden="true">→</span>{" "}
          </>
        )}
        <span className="dx-now">{change.after === undefined ? "—" : <Data v={change.after} t={t} empty={create && change.kind === "added"} />}</span>
      </dd>
    </div>
  );
}

/** FSI…PDI: the title cannot bleed into the sentence around it. */
const iso = (text: string) => `\u2068${isolate(text)}\u2069`;

export function noticeText(n: DecisionNotice, t: Say, _where: "feed" | "delivery" = "feed"): string {
  switch (n.outcome) {
    case "applied":
      if (n.share) return `${t("Shared")} · ${iso(n.title)}`;
      if (n.access) return `${t("Approved")} · ${iso(n.title)}`;
      if (n.completedLabel) return t(n.completedLabel);
      return `${t(n.effect === "send" ? "Sent" : n.effect === "draft" ? "Drafted" : "Applied")} · ${iso(n.title)}`;
    case "denied":
      if (n.share || n.access) return `${t("Declined")} · ${iso(n.title)}`;
      return `${t("Denied")} · ${iso(n.title)} · ${t("nothing ran")}`;
    case "failed":
      return t("{title} was approved but did not apply: {reason}.")
        .replace("{title}", iso(n.title))
        .replace("{reason}", reasonText(n.reason ?? "the reason is not recognised", t));
    case "unconfirmed":
      if (_where === "delivery") return t("{title}: the result could not be confirmed.").replace("{title}", iso(n.title));
      if (n.effect !== undefined) return t("{title}: the result is unconfirmed. The provider may have acted, so do not assume it did not.").replace("{title}", iso(n.title));
      return t("{title}: the result could not be confirmed.").replace("{title}", iso(n.title));
    case "still-waiting":
      if (n.effect !== undefined && n.reason !== undefined) return t("It is still waiting. The last attempt did not finish ({reason}), so check before approving again.").replace("{reason}", reasonText(n.reason, t));
      return t("It is still waiting. Nothing was recorded, so you can decide again.");
    default:
      return t("Already decided elsewhere.");
  }
}

export type DetailTabId = "approvals" | "overview" | "evidence" | "audit";
