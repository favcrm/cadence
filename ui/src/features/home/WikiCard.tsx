import { useEffect, useMemo, useState } from "react";
import { fmtBytes } from "../../lib/fmt";
import { useTranslate } from "../../lib/locale";
import { onPrivateReadsPaused, privateReadsAllowed } from "../../lib/privateSession";
import { TurnCard, type CardDensity, type CardStatus } from "../../ui/TurnCard";
import { IconCaret, IconFolder, IconLock, IconPanelRight, IconSearch, IconWiki } from "../../ui/icons";
import { composerDraftState, requestComposerFocus, setComposerRefs } from "../app-shell/chat/composerStore";
import { makeWikiRef } from "../canvas/askRefs";
import { openWikiView, useCanvas } from "../canvas/canvasStore";
import {
  classifyWikiAccessError,
  normalizeWikiFilter,
  shortWikiRev,
  wikiViewId,
  type WikiAccessErrorKind,
  type WikiSearchDrillContext,
  type WikiViewRef,
} from "../canvas/wikiView";
import { wiki, type WikiListing, type WikiSearchResponse } from "../wiki/api";
import { relTime } from "../wiki/history";
import { statusText } from "../wiki/hosted";
import { baseName } from "../wiki/paths";
import { kindLabel } from "../wiki/preview";
import { filterHits, groupHits, snippetParts, type SearchResult } from "../wiki/search";
import { parseWikiRef, plainText, type WikiCardModel } from "./chatCards";
import type { ThreadEntry } from "./thread";

type LoadState =
  | { state: "paused" }
  | { state: "loading" }
  | { state: "listing"; data: WikiListing }
  | { state: "search"; data: WikiSearchResponse }
  | { state: "error"; kind: WikiAccessErrorKind; message: string };

const MAX_PREVIEW_HITS = 3;
const MAX_STEPPER_HITS = 25;

function kindLabelForPath(path: string, mime?: string | null): string {
  return kindLabel(path, mime);
}

function viewRefForModel(model: WikiCardModel): WikiViewRef {
  if (model.mode === "search") {
    const filter = normalizeWikiFilter(model.filter);
    const query = model.query;
    return {
      mode: "search",
      query,
      scope: model.scope,
      filter,
      title: model.title ?? (query ? `“${query}”` : "Wiki Search"),
    };
  }
  const path = model.path;
  if (model.mode === "folder") {
    return {
      mode: "folder",
      path,
      title: model.title ?? baseName(path),
      filter: "all",
    };
  }
  return {
    mode: "file",
    path,
    title: model.title ?? baseName(path),
    rev: model.rev,
    section: model.section,
    page: model.page,
    filter: "all",
  };
}

function citeWikiPath(path: string, title?: string, rev?: string): void {
  const nextRef = makeWikiRef({ path, title: title ?? baseName(path), rev });
  const prevRefs = composerDraftState("home").refs;
  const deduped = prevRefs.filter((r) => !(r.kind === nextRef.kind && r.id === nextRef.id));
  setComposerRefs("home", [...deduped, nextRef]);
  requestComposerFocus("home");
}

function fallbackEntryText(entry: ThreadEntry): string {
  const raw = (entry as { text?: unknown; message?: unknown }).text;
  return typeof raw === "string" ? plainText(raw) : "";
}

export function WikiCard({ entry, density }: { entry: ThreadEntry; density?: CardDensity }) {
  const t = useTranslate();
  const canvas = useCanvas();
  const model = useMemo(() => parseWikiRef(entry), [entry]);
  const [paused, setPaused] = useState(() => !privateReadsAllowed());
  const [load, setLoad] = useState<LoadState>(() => (privateReadsAllowed() ? { state: "loading" } : { state: "paused" }));

  const groupedHits = useMemo(() => {
    if (!model || load.state !== "search" || model.mode !== "search") return [];
    const raw = load.data.hits ?? load.data.results ?? [];
    return groupHits(filterHits(raw, normalizeWikiFilter(model.filter)));
  }, [load, model]);

  useEffect(() => {
    const sync = () => setPaused(!privateReadsAllowed());
    sync();
    return onPrivateReadsPaused(sync);
  }, []);

  useEffect(() => {
    if (!model) return;
    if (paused || !privateReadsAllowed()) {
      setLoad({ state: "paused" });
      return;
    }
    let alive = true;
    setLoad({ state: "loading" });

    if (model.mode === "search") {
      const normalized = normalizeWikiFilter(model.filter);
      const apiType = normalized === "all" ? undefined : normalized;
      wiki
        .search(model.query ?? "", apiType, model.scope)
        .then((data) => {
          if (alive) setLoad({ state: "search", data });
        })
        .catch((err: unknown) => {
          if (!alive) return;
          setLoad({
            state: "error",
            kind: classifyWikiAccessError(err, model.scope ?? ""),
            message: err instanceof Error ? err.message : String(err),
          });
        });
    } else {
      const targetPath = model.path ?? "";
      wiki
        .ls(targetPath)
        .then((data) => {
          if (alive) setLoad({ state: "listing", data });
        })
        .catch((err: unknown) => {
          if (!alive) return;
          setLoad({
            state: "error",
            kind: classifyWikiAccessError(err, targetPath),
            message: err instanceof Error ? err.message : String(err),
          });
        });
    }

    return () => {
      alive = false;
    };
  }, [model, paused]);

  if (!model) {
    const fallback = fallbackEntryText(entry);
    return fallback ? <p className="msg-text wikicard-fallback">{fallback}</p> : null;
  }

  const targetRef = viewRefForModel(model);
  const targetId = wikiViewId(targetRef);
  const inCanvas = canvas.tabs.some((tab) => tab.id === targetId);
  const modelPath = model.mode === "search" ? "" : model.path;
  const modelQuery = model.mode === "search" ? model.query : "";
  const modelFilter = normalizeWikiFilter(model.mode === "search" ? model.filter : "all");
  const folder = model.mode === "folder";
  const entries = load.state === "listing" ? load.data.entries : undefined;
  const entryCount = entries?.length ?? 0;
  const folderCount = folder && load.state === "listing"
    ? entryCount > MAX_PREVIEW_HITS
      ? t("{shown} of {total} shown").replace("{shown}", String(MAX_PREVIEW_HITS)).replace("{total}", String(entryCount))
      : entryCount === 1 ? t("1 item") : t("{n} items").replace("{n}", String(entryCount))
    : null;

  const statusPill: CardStatus | undefined = (() => {
    if (load.state === "paused") return { tone: "muted", text: t("Locked") };
    if (load.state === "loading") {
      return { tone: "muted", text: model.mode === "search" ? t("Searching") : t("Checking") };
    }
    if (load.state === "error") {
      if (load.kind === "denied") return { tone: "warn", text: t("No access") };
      if (load.kind === "missing") return { tone: "muted", text: t("Not found") };
      return { tone: "fail", text: t("Unavailable") };
    }
    if (inCanvas) return { tone: "info", text: t("In canvas") };
    if (folder) return undefined;
    if (load.state === "search") {
      if (load.data.partial) return { tone: "warn", text: t("Partial") };
      if (groupedHits.length === 0) return { tone: "muted", text: t("No matches") };
      return { tone: "ok", text: t("{n} files").replace("{n}", String(groupedHits.length)) };
    }
    if (load.data.kind === "dir") {
      return { tone: "ok", text: t("{n} items").replace("{n}", String(entryCount)) };
    }
    if (model.mode === "file" && model.rev) {
      return { tone: "accent", text: shortWikiRev(model.rev) };
    }
    return { tone: "ok", text: t("Ready") };
  })();

  const title =
    folder
      ? baseName(modelPath)
      : model.mode === "search"
        ? (model.title ?? (modelQuery ? `“${modelQuery}”` : t("Wiki search")))
        : (model.title ?? baseName(modelPath));

  const kindText =
    model.mode === "search" ? t("Wiki search") : model.mode === "folder" ? t("Wiki folder") : t("Wiki file");

  const openSearchHit = (result: SearchResult) => {
    if (model.mode !== "search" || load.state !== "search") return;
    const drill: WikiSearchDrillContext = {
      query: modelQuery,
      scope: model.scope,
      filter: modelFilter,
      partial: load.data.partial,
      paths: groupedHits.slice(0, MAX_STEPPER_HITS).map((item) => item.path),
    };
    openWikiView({
      mode: "file",
      path: result.path,
      title: baseName(result.path),
      fromSearch: drill,
    });
  };

  const citeButton = model.mode !== "search" ? (
    <button
      type="button"
      className="btn btn-ghost"
      onClick={() => citeWikiPath(modelPath, model.title, model.mode === "file" ? model.rev : undefined)}
    >
      {t("Cite in chat")}
    </button>
  ) : null;

  const footer = (
    <div className="wikicard-actions">
      {folder ? citeButton : null}
      <button type="button" className="btn btn-primary" onClick={() => openWikiView(targetRef)}>
        {folder ? <IconPanelRight size={14} /> : null}
        {model.mode === "search" ? t("Open results in canvas") : folder ? t("Explore in canvas") : t("Open in canvas")}
      </button>
      {folder ? null : citeButton}
    </div>
  );

  return (
    <TurnCard
      kind="wiki"
      shape="region"
      icon={folder ? undefined : model.mode === "search" ? <IconSearch size={14} /> : <IconWiki size={14} />}
      kindLabel={folder ? undefined : kindText}
      label={title}
      subject={model.mode === "search" ? model.scope : folder ? undefined : modelPath}
      status={folder ? undefined : statusPill}
      density={density}
      className={folder ? "card chatcard wikicard wikicard-folder" : "card chatcard wikicard"}
      bodyClassName="chatcard-body"
      footer={footer}
    >
      {folder ? (
        <div className="wikicard-folder-head">
          <span className="wikicard-folder-icon"><IconFolder size={19} /></span>
          <div className="wikicard-folder-labels">
            <span className="turncard-kind">{kindText}</span>
            <strong className="wikicard-folder-title" title={title}>{title}</strong>
            {modelPath !== title ? (
              <code className="wikicard-folder-path mono" title={modelPath}>{modelPath}</code>
            ) : null}
          </div>
          <div className="wikicard-folder-summary">
            {folderCount !== null ? <span className="wikicard-folder-count">{folderCount}</span> : null}
            {statusPill ? <span className="turncard-status" data-tone={statusPill.tone}>{statusPill.text}</span> : null}
          </div>
        </div>
      ) : null}
      <div className="wikicard-body" data-wiki-mode={model.mode}>
        {model.mode === "file" ? (
          <div className="wikicard-pathrow">
            <code className="wikicard-path mono" title={modelPath}>{modelPath}</code>
            {model.section ? (
              <span className="wikicard-chip">§ {model.section}</span>
            ) : null}
            {model.page ? (
              <span className="wikicard-chip num">{t("p.")} {model.page}</span>
            ) : null}
          </div>
        ) : model.mode === "search" ? (
          <div className="wikicard-search-meta">
            <span className="wikicard-query">“{modelQuery}”</span>
            {model.scope ? <span className="wikicard-chip mono">{model.scope}</span> : null}
            {modelFilter !== "all" ? <span className="wikicard-chip">{modelFilter}</span> : null}
          </div>
        ) : null}

        {load.state === "paused" ? (
          <p className="wikicard-note">
            <IconLock size={12} /> {t("Sign in to verify access and load live wiki metadata.")}
          </p>
        ) : load.state === "error" ? (
          <p className="wikicard-note" data-warn={load.kind === "denied" ? true : undefined}>
            {load.kind === "denied" ? <IconLock size={12} /> : null}
            {load.kind === "denied"
              ? t("You don't have read access to this wiki path.")
              : load.kind === "missing"
                ? t("This wiki path was moved or removed.")
                : load.message}
          </p>
        ) : load.state === "listing" ? (
          model.mode === "file" && load.data.kind !== "dir" ? (
            <div className="wikicard-meta num">
              <span>{t(kindLabelForPath(modelPath, load.data.mime))}</span>
              {typeof load.data.size === "number" ? <span>{fmtBytes(load.data.size)}</span> : null}
              {load.data.mtime ? <span>{relTime(load.data.mtime)}</span> : null}
              {load.data.locked ? <span className="wikicard-lock"><IconLock size={11} /> {t("Locked")}</span> : null}
              {statusText(load.data.status) ? (
                <span className="wikicard-statusnote">{t(statusText(load.data.status)!.text)}</span>
              ) : null}
            </div>
          ) : (
            <ul className="wikicard-tree" aria-label={t("Folder contents")}>
              {entries?.slice(0, MAX_PREVIEW_HITS).map((child) => (
                <li key={child.path}>
                  <button
                    type="button"
                    className="wikihit-row"
                    onClick={() =>
                      openWikiView(
                        child.kind === "dir"
                          ? { mode: "folder", path: child.path, title: child.name }
                          : { mode: "file", path: child.path, title: child.name },
                      )
                    }
                  >
                    {folder ? (child.kind === "dir" ? <IconFolder /> : <IconWiki size={14} />) : null}
                    <span className="wikihit-title" title={folder ? child.name : undefined}>{child.name}</span>
                    <span className="wikihit-meta num">
                      {child.kind === "dir" ? t("Folder") : typeof child.size === "number" ? fmtBytes(child.size) : t("File")}
                    </span>
                    {folder ? <IconCaret size={12} /> : null}
                  </button>
                </li>
              ))}
              {entryCount === 0 ? (
                <li className="wikicard-empty">{t("Folder is empty.")}</li>
              ) : null}
            </ul>
          )
        ) : load.state === "search" ? (
          groupedHits.length > 0 ? (
            <ul className="wikihit-list" aria-label={t("Top matches")}>
              {groupedHits.slice(0, MAX_PREVIEW_HITS).map((result) => {
                const topMatch = result.matches[0];
                const snippets = topMatch ? snippetParts(topMatch.snippet, modelQuery) : [];
                return (
                  <li key={result.path}>
                    <button type="button" className="wikihit-row" onClick={() => openSearchHit(result)}>
                      <div className="wikihit-top">
                        <span className="wikihit-title">{result.name || baseName(result.path)}</span>
                        <span className="wikihit-path mono">{result.path}</span>
                        {result.matches.length > 1 ? (
                          <span className="wikihit-count num">
                            {t("{n} matches").replace("{n}", String(result.matches.length))}
                          </span>
                        ) : null}
                      </div>
                      {snippets.length > 0 ? (
                        <p className="wikihit-snippet">
                          {snippets.map((part, idx) =>
                            part.mark ? <mark key={idx}>{part.text}</mark> : <span key={idx}>{part.text}</span>,
                          )}
                        </p>
                      ) : null}
                    </button>
                  </li>
                );
              })}
            </ul>
          ) : (
            <p className="wikicard-empty">{t("No accessible files matched this query.")}</p>
          )
        ) : null}
      </div>
    </TurnCard>
  );
}
