import { useTranslate } from "../../lib/locale";
import type { ToastMsg } from "../../ui/Toast";
import DrawerShell from "../app-shell/shared/DrawerShell";
import type {
  Agent,
  AgentDetail,
  AgentRole,
  HiredProfile,
} from "../../lib/types";
import type { InstructionsDoc } from "./useInstructionsDoc";

export interface TabContext {
  alias: string;
  profile: Agent | undefined;
  observed: Agent | undefined;
  detail: AgentDetail | null;
  role: AgentRole | null;
  hosted: boolean;
  /** The board is hosted (its meta or its install says so). */
  hostedBoard: boolean;
  scopedRoster?: boolean;
  resume: string | null | undefined;
  onOpenIssue: (id: string) => void;
  /** Set when this page is a profile with no runtime: nothing to read but itself. */
  hired: HiredProfile | undefined;
  /** Other existing profile aliases used to check handle collisions on rename. */
  otherAliases?: readonly string[];
  /** Called with the committed alias after an owner renames a hosted profile. */
  onRenamed?: (nextAlias: string) => void;
  /** The viewer is the operator. A member's events carry no actor, so "not recorded" is only said to the operator. */
  operator: boolean;
  /** This viewer may save, and the board can take the write now. */
  writable: boolean;
  /** Why the page is read-only for this viewer right now; null when it is writable. */
  readOnlyReason: string | null;
  toast: (kind: ToastMsg["kind"], text: string) => void;
  /** Label and value of the agent's figures; "—" is not recorded. */
  stats: [string, string][];
  /** The detail read failed. Roster tasks, when present, stay visible. */
  detailFailed: boolean;
  /** This board answers the read with 501: it keeps no such details. That is
   *  permanent, so it reads as neither a failure to retry nor an empty record. */
  detailNotServed: boolean;
  retryDetail: () => void;
  /** Whether the role is known yet. A profile that names none has nothing to wait for. */
  roleRead: "read" | "reading" | "failed";
  retryRole: () => void;
  /** The agent ID or alias is the caller's private personal assistant (My assistant). */
  personalAssistant?: boolean;
  /** Friendly human-facing name for personal assistants (`assistant_<32 hex>`). */
  displayName?: string;
  /** The Instructions document: draft, revision and save state. It lives on the
   *  page, so a tab trip keeps the draft and the caret. */
  doc: InstructionsDoc;
  /** Optional placeholder & guided-setup chat launcher for InstructionsEditor. */
  instructionsPlaceholder?: string;
  onGuidedSetup?: () => void;
}

export const NOT_RECORDED = "This board doesn’t record agent history.";

/** No answer yet: a read still running says nothing about what the agent has. */
export function reading(c: TabContext): boolean {
  return !c.detail && !c.detailFailed && !c.detailNotServed;
}

export function Panel({ title, mark, children }: { title: string; mark?: string; children: React.ReactNode }) {
  const t = useTranslate();
  return (
    <section data-work-panel={mark}>
      <div className="ap-panel-h">
        <h3>{t(title)}</h3>
      </div>
      {children}
    </section>
  );
}

export function Rows({ children }: { children: React.ReactNode }) {
  return <div className="ap-rows">{children}</div>;
}

export function Row({ left, right }: { left: React.ReactNode; right?: React.ReactNode }) {
  return (
    <div className="ap-row">
      <span>{left}</span>
      {right !== undefined && <small className="num">{right}</small>}
    </div>
  );
}

/** A list row is a name and one line; the details live in its drawer. */
export function ManageRow({ id, name, line, onOpen }: { id: string; name: string; line: string; onOpen: () => void }) {
  return (
    <button type="button" className="ap-mrow" data-record-id={id} onClick={onOpen}>
      <b>{name}</b>
      {line && <small>{line}</small>}
    </button>
  );
}

export type Fact = [string, string | null | undefined];

export function Facts({ items }: { items: Fact[] }) {
  const t = useTranslate();
  return (
    <dl className="rc-kv">
      {items
        .filter(([, value]) => value !== null && value !== undefined && value !== "")
        .map(([label, value]) => (
          <div key={label} className="contents">
            <dt>{t(label)}</dt>
            <dd>{value}</dd>
          </div>
        ))}
    </dl>
  );
}

export function ItemDrawer({ title, onClose, children }: { title: string; onClose: () => void; children: React.ReactNode }) {
  return (
    <DrawerShell
      kind="agent-item"
      scrim="board"
      modal
      trapFocus
      size="md"
      label={title}
      title={title}
      onClose={onClose}
    >
      <div className="ap-body">{children}</div>
    </DrawerShell>
  );
}

export function Note({ children }: { children: React.ReactNode }) {
  return <p className="rc-note">{children}</p>;
}

export function Failed({ text, onRetry }: { text: string; onRetry: () => void }) {
  const t = useTranslate();
  return (
    <p className="rc-note" role="alert">
      {t(text)}{" "}
      <button type="button" className="lnk" onClick={onRetry}>
        {t("Retry")}
      </button>
    </p>
  );
}

/** A role still unread says nothing about what it names. */
export function RoleRead({ c }: { c: TabContext }) {
  const t = useTranslate();
  if (c.roleRead === "read") return null;
  if (c.roleRead === "reading") return <Note>{t("Loading…")}</Note>;
  return <Failed text="This agent’s role couldn’t be read." onRetry={c.retryRole} />;
}
