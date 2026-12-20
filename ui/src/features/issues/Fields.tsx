import { useEffect, useId, useMemo, useRef, useState } from "react";
import { api } from "../../lib/api";
import type { IssueDetail, OwnerSource } from "../../lib/types";
import { resources } from "../../lib/resources";
import { useMaybeResource } from "../../lib/useResource";
import Select from "../../ui/Select";
import { noDragReason } from "../projects/Card";
import { presetPresentation, type CustomFieldSpec } from "../projects/presetModel";
import type { HumanPerson } from "../threads/humanThreadsClient";
import { useLocale } from "../../lib/locale";
import { selectCloudSpecialists } from "./hostedDispatchModel";
import { type IssuePageProps as Props } from "./issuePageProps";
import { buildOwnerSelectOptions, formatProfileName, type ProfileLookup } from "./ownerFormat";

const STATUSES = ["backlog", "ready", "doing", "review", "done", "dropped"];
const PRIORITIES = ["P0", "P1", "P2", "P3"];

const OWNER_SOURCE_META: Record<OwnerSource, { label: string; chipClass: string }> = {
  task: { label: "Task override", chipClass: "bg-accent/15 text-accent" },
  project: { label: "Project default", chipClass: "bg-info/10 text-info" },
  project_type: { label: "Project-type preset", chipClass: "bg-ink-800 text-ink-300" },
};

type SavingField =
  | "status"
  | "priority"
  | "owner"
  | "epic"
  | "due_date"
  | "start_date"
  | "work_type"
  | "custom_fields"
  | null;

function humanizeCustomKey(key: string): string {
  return key
    .split("_")
    .filter(Boolean)
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join(" ");
}

function sameCustomMap(a: Record<string, string>, b: Record<string, string>): boolean {
  const aKeys = Object.keys(a).sort();
  const bKeys = Object.keys(b).sort();
  if (aKeys.length !== bKeys.length) return false;
  return aKeys.every((k, idx) => k === bKeys[idx] && a[k] === b[k]);
}

export function Fields({
  detail,
  projectPreset = null,
  readOnly,
  hosted = false,
  people = [],
  profiles,
  onWrite,
  onError,
  onPatch,
}: {
  detail: IssueDetail;
  projectPreset?: string | null;
  readOnly: boolean;
  hosted?: boolean;
  people?: readonly HumanPerson[];
  profiles?: readonly ProfileLookup[] | null;
  onWrite: Props["onWrite"];
  onError: Props["onError"];
  onPatch: (body: Parameters<typeof api.patch>[1], verb: string) => Promise<void> | void;
}) {
  const { t } = useLocale();
  const ownerId = useId();
  const locked = noDragReason(detail);
  const [owner, setOwner] = useState(detail.owner ?? "");
  const [customDraft, setCustomDraft] = useState<Record<string, string>>(
    () => detail.custom_fields ?? {},
  );
  const [savingField, setSavingField] = useState<SavingField>(null);
  const [showMoreFields, setShowMoreFields] = useState(false);
  const [epicOpen, setEpicOpen] = useState(false);
  const epicResource = useMemo(
    () => epicOpen && !readOnly ? resources.projectIssues(detail.project) : null,
    [epicOpen, readOnly, detail.project],
  );
  const epicState = useMaybeResource(epicResource);
  useEffect(() => {
    if (epicResource) void epicResource.revalidate();
  }, [epicResource]);
  const epicChoices = useMemo(() => (epicState?.data ?? [])
    .filter((issue) => issue.project === detail.project && issue.id !== detail.id &&
      issue.id !== detail.parent && (issue.container || issue.work?.type === "epic"))
    .map((issue) => ({ value: issue.id, label: `${issue.id} · ${issue.title}` })),
    [epicState?.data, detail.project, detail.id, detail.parent]);
  const parentRef = detail.links?.parent;
  const currentParent = detail.parent && epicState?.data?.find(
    (issue) => issue.id === detail.parent && issue.project === detail.project,
  );
  const parentLabel = parentRef && !parentRef.missing && parentRef.id === detail.parent && parentRef.title
    ? `${detail.parent} · ${parentRef.title}`
    : detail.parent;
  const ownerSavingRef = useRef(false);
  useEffect(() => setOwner(detail.owner ?? ""), [detail.owner, detail.rev]);
  useEffect(() => setCustomDraft(detail.custom_fields ?? {}), [detail.custom_fields, detail.rev]);

  const customSpecs = useMemo<readonly CustomFieldSpec[]>(() => {
    const seeded = presetPresentation(projectPreset).customFields;
    const seen = new Set(seeded.map((s) => s.key));
    const extras: CustomFieldSpec[] = Object.keys(detail.custom_fields ?? {})
      .filter((k) => !seen.has(k))
      .sort()
      .map((k) => ({ key: k, label: humanizeCustomKey(k), placeholder: "" }));
    return [...seeded, ...extras];
  }, [projectPreset, detail.custom_fields]);

  const commitCustomFields = (draft: Record<string, string>) => {
    const next: Record<string, string> = {};
    for (const [k, v] of Object.entries(draft)) {
      const trimmed = v.trim();
      if (trimmed) next[k] = trimmed;
    }
    const prev = detail.custom_fields ?? {};
    if (!sameCustomMap(prev, next)) {
      runPatch("custom_fields", { custom_fields: next }, `${detail.id} custom fields`);
    }
  };

  const usePicker =
    Boolean(hosted) &&
    (people.length > 0 || selectCloudSpecialists(profiles ?? undefined).length > 0);
  const ownerOptions = useMemo(
    () =>
      buildOwnerSelectOptions({
        currentOwner: detail.owner,
        people,
        profiles,
        t,
      }),
    [detail.owner, people, profiles, t],
  );

  const runPatch = (field: Exclude<SavingField, null>, body: Parameters<typeof api.patch>[1], verb: string) => {
    if (field === "owner") ownerSavingRef.current = true;
    setSavingField(field);
    void Promise.resolve(onPatch(body, verb)).finally(() => {
      if (field === "owner") ownerSavingRef.current = false;
      setSavingField((current) => (current === field ? null : current));
    });
  };

  const commitOwner = () => {
    if (ownerSavingRef.current) return;
    if ((detail.owner ?? "") !== owner) {
      runPatch("owner", { owner }, `${detail.id} owner`);
    }
  };

  const setEpic = (next: string) => {
    const prev = detail.parent;
    if ((prev ?? "") === next) return;
    const chain = prev
      ? api.unlink(detail.id, "parent", prev, detail.rev).then((r) => {
          if (!next) return r;
          return api.link(detail.id, "parent", next, r.issue.rev);
        })
      : next
        ? api.link(detail.id, "parent", next, detail.rev)
        : Promise.resolve(null);
    setSavingField("epic");
    void chain
      .then((r) => {
        if (r) onWrite(r, `${detail.id} epic`);
      })
      .catch((e) => onError(e, "epic"))
      .finally(() => {
        setSavingField((current) => (current === "epic" ? null : current));
      });
  };
  const ownerSourceMeta =
    detail.owner && detail.owner_source ? OWNER_SOURCE_META[detail.owner_source] ?? null : null;
  const extraReviewers = useMemo(
    () =>
      (detail.extra_reviewers ?? [])
        .map((id) => id.trim())
        .filter((id, index, arr) => id.length > 0 && arr.indexOf(id) === index),
    [detail.extra_reviewers],
  );
  const ownerControl = usePicker ? (
    <Select
      id={ownerSourceMeta ? ownerId : undefined}
      full
      searchable
      value={detail.owner ?? ""}
      disabled={readOnly}
      aria-label={t("Owner")}
      options={ownerOptions}
      onChange={(next) => {
        if ((detail.owner ?? "") !== next) {
          runPatch("owner", { owner: next }, `${detail.id} owner`);
        }
      }}
    />
  ) : (
    <input
      id={ownerSourceMeta ? ownerId : undefined}
      className="field w-full"
      value={owner}
      disabled={readOnly}
      aria-label={t("Owner")}
      onChange={(e) => setOwner(e.target.value)}
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          commitOwner();
          e.currentTarget.blur();
        }
      }}
      onBlur={commitOwner}
    />
  );

  const hasPopulatedOptional = Boolean(
    detail.due_date ||
      detail.start_date ||
      detail.work_type ||
      Object.keys(detail.custom_fields ?? {}).length > 0,
  );
  const optionalVisible = showMoreFields || hasPopulatedOptional;

  return (
    <section className="issue-rail-card issue-fields grid grid-cols-[minmax(0,1fr)] gap-3" aria-label={t("Properties")}>
      <div className="flex items-center justify-between gap-2">
        <h2 className="text-cardtitle font-semibold text-ink-100 m-0">{t("Properties")}</h2>
        <div className="flex items-center gap-2">
          {savingField && (
            <span className="text-micro text-ink-400" role="status">
              {t("Saving…")}
            </span>
          )}
          {!hasPopulatedOptional && (
            <button
              type="button"
              className="lnk text-micro bg-transparent border-0 p-0 cursor-pointer"
              onClick={() => setShowMoreFields((v) => !v)}
            >
              {t(showMoreFields ? "Hide" : "+ Dates & type")}
            </button>
          )}
        </div>
      </div>
      <label className="issue-field">
        <span>{t("Status")}</span>
        <Select
          full
          value={detail.status}
          disabled={readOnly || !!locked}
          title={locked ?? undefined}
          aria-label={t("Status")}
          options={[
            ...(STATUSES.includes(detail.status)
              ? []
              : [{ value: detail.status, label: t(detail.status) } ]),
            ...STATUSES.map((s) => ({ value: s, label: t(s) })),
          ]}
          onChange={(status) => runPatch("status", { status }, `${detail.id} status`)}
        />
      </label>
      <label className="issue-field">
        <span>{t("Priority")}</span>
        <Select
          full
          value={detail.priority}
          disabled={readOnly}
          aria-label={t("Priority")}
          options={[
            ...(PRIORITIES.includes(detail.priority)
              ? []
              : [{ value: detail.priority, label: detail.priority }]),
            ...PRIORITIES.map((p) => ({ value: p, label: p })),
          ]}
          onChange={(priority) =>
            runPatch("priority", { priority }, `${detail.id} priority`)
          }
        />
      </label>
      {ownerSourceMeta && detail.owner_source ? (
        <div className="grid gap-1.5">
          <div className="flex flex-wrap items-center justify-between gap-1.5">
            <label htmlFor={ownerId} className="text-label text-ink-400">
              {t("Owner")}
            </label>
            <span
              className={`chip ${ownerSourceMeta.chipClass}`}
              data-owner-source={detail.owner_source}
            >
              {t(ownerSourceMeta.label)}
            </span>
          </div>
          {ownerControl}
        </div>
      ) : (
        <label className="issue-field">
          <span>{t("Owner")}</span>
          {ownerControl}
        </label>
      )}
      {extraReviewers.length > 0 && (
        <div className="issue-field issue-field-top" data-testid="extra-reviewers">
          <span className="pt-0.5">{t("Extra reviewers")}</span>
          <div className="min-w-0 flex flex-wrap items-center gap-1.5">
            {extraReviewers.map((reviewerId) => (
              <span
                key={reviewerId}
                className="chip bg-ink-800 text-ink-200"
                data-extra-reviewer={reviewerId}
                title={reviewerId}
              >
                {formatProfileName(reviewerId, profiles)}
              </span>
            ))}
          </div>
        </div>
      )}
      <label className="issue-field">
        <span>{t("Epic")}</span>
        <Select
          full
          value={detail.parent ?? ""}
          disabled={readOnly}
          aria-label={t("Epic")}
          options={[
            { value: "", label: t("None") },
            // Keep the active option stable when the asynchronous choices arrive.
            ...(detail.parent ? [{
              value: detail.parent,
              label: currentParent ? `${detail.parent} · ${currentParent.title}` : parentLabel ?? detail.parent,
            }] : []),
            ...epicChoices,
          ]}
          onChange={setEpic}
          onOpenChange={setEpicOpen}
        />
        {epicState?.inFlight && <span role="status" className="text-micro text-ink-400">{t("Loading…")}</span>}
        {epicState?.error && (
          <span role="status" className="text-micro text-ink-400">
            {t("Could not load epic choices. Close and reopen to retry.")}
          </span>
        )}
      </label>
      {optionalVisible && (
        <>
          <label className="issue-field">
            <span>{t("Due date")}</span>
            <input
              type="date"
              className="field w-full"
              value={detail.due_date ?? ""}
              disabled={readOnly}
              aria-label={t("Due date")}
              onChange={(e) => runPatch("due_date", { due_date: e.target.value }, `${detail.id} due date`)}
            />
          </label>
          <label className="issue-field">
            <span>{t("Start date")}</span>
            <input
              type="date"
              className="field w-full"
              value={detail.start_date ?? ""}
              disabled={readOnly}
              aria-label={t("Start date")}
              onChange={(e) => runPatch("start_date", { start_date: e.target.value }, `${detail.id} start date`)}
            />
          </label>
          <label className="issue-field">
            <span>{t("Work type")}</span>
            <input
              type="text"
              className="field w-full"
              value={detail.work_type ?? ""}
              disabled={readOnly}
              placeholder={t("e.g. deliverable, campaign, inspection")}
              aria-label={t("Work type")}
              onBlur={(e) => {
                const next = e.target.value.trim();
                if ((detail.work_type ?? "") !== next) {
                  runPatch("work_type", { work_type: next }, `${detail.id} work type`);
                }
              }}
            />
          </label>
          {customSpecs.map((spec) => (
            <label key={spec.key} className="issue-field">
              <span>{t(spec.label)}</span>
              <input
                type="text"
                className="field w-full"
                value={customDraft[spec.key] ?? ""}
                disabled={readOnly}
                placeholder={spec.placeholder ? t(spec.placeholder) : undefined}
                aria-label={t(spec.label)}
                data-custom-field={spec.key}
                onChange={(e) => {
                  const value = e.target.value;
                  setCustomDraft((prev) => ({ ...prev, [spec.key]: value }));
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    commitCustomFields(customDraft);
                    e.currentTarget.blur();
                  }
                }}
                onBlur={() => commitCustomFields(customDraft)}
              />
            </label>
          ))}
        </>
      )}
      {detail.commercial && (
        <div className="fin-callout text-micro space-y-1">
          <div className="slabel text-ink-300">{t("Commercials")}</div>
          {detail.commercial.cost_code && <div>{t("Cost code:")} <span className="num text-ink-100">{detail.commercial.cost_code}</span></div>}
          {detail.commercial.vendor && <div>{t("Vendor:")} <span className="text-ink-100">{detail.commercial.vendor}</span></div>}
          {detail.commercial.linked_ref && <div>{t("Ref:")} <span className="num text-ink-100">{detail.commercial.linked_ref}</span></div>}
          {detail.commercial.budget_impact && <div>{t("Budget impact:")} <span className="num text-ink-100">{detail.commercial.budget_impact}</span></div>}
        </div>
      )}
    </section>
  );
}
