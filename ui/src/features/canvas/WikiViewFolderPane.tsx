import { useEffect, useState } from "react";
import { fmtBytes } from "../../lib/fmt";
import { useTranslate } from "../../lib/locale";
import { privateReadsAllowed } from "../../lib/privateSession";
import { IconLock, IconSearch, IconWarning } from "../../ui/icons";
import { wiki, type WikiListing } from "../wiki/api";
import { relTime } from "../wiki/history";
import { baseName, parentPath } from "../wiki/paths";
import { KindIcon } from "../wiki/shared";
import { updateWikiView } from "./canvasStore";
import { classifyWikiAccessError, type WikiAccessErrorKind, type WikiViewRef } from "./wikiView";

export function WikiViewFolderPane({
  tabId,
  view,
  paused,
}: {
  tabId: string;
  view: WikiViewRef;
  paused: boolean;
}) {
  const t = useTranslate();
  const folderPath = view.path ?? "";
  const [state, setState] = useState<{
    status: "paused" | "loading" | "ready" | "error";
    listing?: WikiListing;
    access?: WikiAccessErrorKind;
    message?: string;
  }>({ status: paused ? "paused" : "loading" });

  useEffect(() => {
    if (paused || !privateReadsAllowed()) {
      setState({ status: "paused" });
      return;
    }
    let alive = true;
    setState({ status: "loading" });
    wiki
      .ls(folderPath)
      .then((listing) => {
        if (!alive) return;
        if (listing.kind && listing.kind !== "dir") {
          updateWikiView(tabId, { mode: "file", path: folderPath, title: baseName(folderPath) });
          return;
        }
        setState({ status: "ready", listing });
      })
      .catch((err: unknown) => {
        if (!alive) return;
        setState({
          status: "error",
          access: classifyWikiAccessError(err, folderPath),
          message: err instanceof Error ? err.message : String(err),
        });
      });
    return () => {
      alive = false;
    };
  }, [tabId, folderPath, paused]);

  if (state.status === "paused") {
    return (
      <div className="cv-wiki-notice">
        <IconLock size={14} />
        <span>{t("Sign in to browse this wiki folder.")}</span>
      </div>
    );
  }
  if (state.status === "loading") {
    return <div className="cv-wiki-loading">{t("Loading folder…")}</div>;
  }
  if (state.status === "error") {
    return (
      <div className="cv-wiki-notice" data-warn>
        <IconWarning size={14} />
        <div className="cv-wiki-errorstack">
          <p>
            {state.access === "denied"
              ? t("You don't have read access to this folder.")
              : state.access === "missing"
                ? t("This wiki folder does not exist or was removed.")
                : state.message}
          </p>
          <button
            type="button"
            className="btn btn-ghost"
            onClick={() => updateWikiView(tabId, { mode: "search", query: baseName(folderPath), title: t("Wiki search") })}
          >
            {t("Search similar in Wiki")}
          </button>
        </div>
      </div>
    );
  }

  const listing = state.listing!;
  const entries = listing.entries ?? [];
  const upPath = folderPath ? parentPath(folderPath) : null;

  return (
    <div className="cv-wiki-folderpane">
      <div className="cv-wiki-folderbar">
        <span className="cv-wiki-badge">
          {listing.locked || listing.writable === false ? (
            <><IconLock size={11} /> {t("Read-only")}</>
          ) : (
            t("Writable")
          )}
        </span>
        <span className="cv-wiki-muted num">{t("{n} items").replace("{n}", String(entries.length))}</span>
        <span className="cv-gap" />
        <button
          type="button"
          className="btn btn-ghost"
          onClick={() =>
            updateWikiView(tabId, {
              mode: "search",
              query: "",
              scope: folderPath || undefined,
              title: folderPath ? `Search ${baseName(folderPath)}` : t("Wiki search"),
            })
          }
        >
          <IconSearch size={13} /> {folderPath ? t("Search this folder") : t("Search wiki")}
        </button>
      </div>

      {upPath !== null || entries.length > 0 ? (
        <ul className="cv-wiki-entrylist" aria-label={t("Folder contents")}>
          {upPath !== null ? (
            <li key="..">
              <button
                type="button"
                className="cv-wiki-entryrow cv-wiki-uprow"
                data-wiki-up=""
                aria-label={upPath ? t("Up to {path}").replace("{path}", upPath) : t("Up to Wiki")}
                onClick={() =>
                  updateWikiView(tabId, {
                    mode: "folder",
                    path: upPath,
                    title: upPath ? `${baseName(upPath)}/` : t("Wiki"),
                  })
                }
              >
                <span className="cv-wiki-entryleft">
                  <svg
                    viewBox="0 0 16 16"
                    width="14"
                    height="14"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.6"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    aria-hidden
                  >
                    <path d="M6.5 3.5 3 7l3.5 3.5" />
                    <path d="M3 7h6.5a3.5 3.5 0 0 1 3.5 3.5V12" />
                  </svg>
                  <span className="cv-wiki-entryname">..</span>
                </span>
                <span className="cv-wiki-entrymeta">{upPath || t("Wiki")}</span>
              </button>
            </li>
          ) : null}
          {entries.map((entry) => (
            <li key={entry.path}>
              <button
                type="button"
                className="cv-wiki-entryrow"
                onClick={() =>
                  updateWikiView(tabId, {
                    mode: entry.kind === "dir" ? "folder" : "file",
                    path: entry.path,
                    title: entry.kind === "dir" ? `${entry.name}/` : entry.name,
                  })
                }
              >
                <span className="cv-wiki-entryleft">
                  <KindIcon kind={entry.kind} size={14} />
                  <span className="cv-wiki-entryname">{entry.name}</span>
                  {entry.locked ? <IconLock size={11} /> : null}
                </span>
                <span className="cv-wiki-entrymeta num">
                  {typeof entry.size === "number" ? <span>{fmtBytes(entry.size)}</span> : null}
                  {entry.mtime ? <span>{relTime(entry.mtime)}</span> : null}
                </span>
              </button>
            </li>
          ))}
        </ul>
      ) : null}

      {entries.length === 0 ? (
        <p className="cv-wiki-empty">{t("This folder is empty.")}</p>
      ) : null}
    </div>
  );
}
