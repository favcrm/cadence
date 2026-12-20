import { useState, useSyncExternalStore } from "react";
import { changesSinceRead, subscribeRelations } from "../../lib/resources";
import { api } from "../../lib/api";
import type { IssueDetail } from "../../lib/types";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import Select from "../../ui/Select";
import { IconClose } from "../../ui/icons";
import { useLocale } from "../../lib/locale";
import { issuePath, shownLinks } from "./model";
import { type IssuePageProps as Props } from "./issuePageProps";

const LINK_KINDS = [
  { value: "blocked_by", label: "Blocked by" },
  { value: "relates", label: "Related to" },
  { value: "parent", label: "Parent" },
  { value: "duplicate_of", label: "Duplicate of" },
];

export function Links({
  detail,
  stale,
  readOnly,
  onOpen,
  onWrite,
  onError,
}: {
  detail: IssueDetail;
  stale: boolean;
  readOnly: boolean;
  onOpen: Props["onOpen"];
  onWrite: Props["onWrite"];
  onError: Props["onError"];
}) {
  const { t } = useLocale();
  const [kind, setKind] = useState("relates");
  const [target, setTarget] = useState("");
  const [showForm, setShowForm] = useState(false);
  const rows = shownLinks(detail.links, detail.relates);
  const snapshot = () => changesSinceRead(detail);
  const changes = useSyncExternalStore(subscribeRelations, snapshot, snapshot);
  const unlink = (unlinkKind: string, targetId: string) => {
    api
      .unlink(detail.id, unlinkKind, targetId, detail.rev)
      .then((r) => onWrite(r, `${detail.id} unlink ${unlinkKind} ${targetId}`))
      .catch((err) => onError(err, "unlink"));
  };
  return (
    <section className="issue-rail-card grid grid-cols-[minmax(0,1fr)] gap-2.5" aria-label={t("Relations")}>
      <div className="flex items-center justify-between gap-2">
        <h2 className="text-cardtitle font-semibold text-ink-100 m-0">{t("Relations")}</h2>
        {!readOnly && (
          <Button
            size="sm"
            variant="ghost"
            onClick={() => setShowForm((v) => !v)}
          >
            {t(showForm ? "Cancel" : "+ Add")}
          </Button>
        )}
      </div>
      {rows.length === 0 ? (
        <p className="text-secondary text-ink-500 m-0">{t("No ticket relations yet.")}</p>
      ) : (
        <ul className="m-0 p-0 list-none grid gap-2">
          {rows.map((row) => (
            <li key={`${row.label}-${row.id}`} className="issue-relation-card">
              <div className="flex items-center justify-between gap-2">
                <span className="text-micro uppercase tracking-wider text-ink-400">
                  {t(row.label)}
                  {row.status ? ` · ${t(row.status)}` : ""}
                </span>
                {row.unlinkKind && !readOnly && (
                  <Button
                    variant="ghost"
                    size="sm"
                    className="shrink-0 -mr-1 -my-1"
                    aria-label={`Unlink ${row.label} ${row.id}`}
                    title={t("Remove this link")}
                    onClick={() => unlink(row.unlinkKind!, row.id)}
                  >
                    <IconClose />
                  </Button>
                )}
              </div>
              <div className="text-secondary text-ink-200 min-w-0">
                {row.missing || changes?.get(row.id) === null ? (
                  <span className="num text-ink-500">{row.id}</span>
                ) : row.project && !stale && changes && !changes.has(row.id) ? (
                  <Link className="lnk num font-medium" href={issuePath(row.project, row.id)}>
                    {row.id}
                  </Link>
                ) : (
                  <button type="button" className="lnk num font-medium" onClick={() => onOpen(row.id)}>
                    {row.id}
                  </button>
                )}
                {row.title ? (
                  <span className="text-ink-300">{` ${row.title}`}</span>
                ) : null}
              </div>
            </li>
          ))}
        </ul>
      )}
      {!readOnly && showForm && (
        <form noValidate
          className="issue-link-form pt-1"
          onSubmit={(e) => {
            e.preventDefault();
            const trimmed = target.trim();
            if (!trimmed) return;
            api
              .link(detail.id, kind, trimmed, detail.rev)
              .then((r) => {
                onWrite(r, `${detail.id} ${kind} ${trimmed}`);
                setTarget("");
                setShowForm(false);
              })
              .catch((err) => onError(err, "link"));
          }}
        >
          <Select
            value={kind}
            aria-label="link type"
            options={LINK_KINDS.map((opt) => ({ value: opt.value, label: t(opt.label) }))}
            onChange={setKind}
          />
          <input
            className="field flex-1 min-w-0 num text-label"
            value={target}
            onChange={(e) => setTarget(e.target.value)}
            placeholder="CAD-16"
            aria-label="link target"
          />
          <Button type="submit" disabled={!target.trim()}>
            {t("Link")}
          </Button>
        </form>
      )}
    </section>
  );
}
