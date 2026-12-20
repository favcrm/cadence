import type { ReactNode } from "react";

export type CustomMcpDrawerTab = "tools" | "guide" | "policies" | "auth";

export function statusChipClass(tone: "ok" | "warn" | "fail" | "muted"): string {
  switch (tone) {
    case "ok": return "custmcp-chip-ok";
    case "warn": return "custmcp-chip-warn";
    case "fail": return "custmcp-chip-fail";
    case "muted": return "bg-ink-800 text-ink-400";
  }
}

export function MetaRow({ label, value, mono = true }: { label: string; value: ReactNode; mono?: boolean }) {
  return (
    <div className="flex flex-wrap gap-x-2">
      <dt className="text-ink-500">{label}</dt>
      <dd className={mono ? "num text-ink-200 break-all" : "text-ink-200"}>{value}</dd>
    </div>
  );
}

export function PolicyRadio({ checked, disabled, title, sub, onClick }: {
  checked: boolean; disabled: boolean; title: string; sub: string; onClick: () => void;
}) {
  return (
    <button type="button" role="radio" aria-checked={checked} disabled={disabled} className="conn-policy-opt" onClick={onClick}>
      <b>{title}</b><small>{sub}</small>
    </button>
  );
}
