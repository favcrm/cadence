import { useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslate } from "../../lib/locale";
import { NAVIGATED } from "../../lib/useLocation";
import Link from "../../ui/Link";
import Md from "../../ui/Md";
import { splitFrontmatter } from "./citations";
import { HEADING_ID_PREFIX, headingSlug, issueHeadingId } from "./headingSlug";

type Heading = { id: string; text: string; level: number };
type ReaderInfo = { title?: { text: string; id: string | undefined }; headings: Heading[]; legacyFootnoteId?: string };
type ReaderNode = {
  type: string;
  depth?: number;
  tagName?: string;
  value?: string;
  position?: { start: { offset?: number } };
  children?: ReaderNode[];
};

function readerPlugins(title: string | undefined) {
  let authoredTitleOffset: number | undefined;
  let authoredTitle: string | undefined;
  const result: { title?: string } = {};
  const remark = () => (tree: ReaderNode) => {
    const node = tree.children?.find((node) =>
      node.type === "heading" && node.depth === 1 && node.children?.every((child) => child.type === "text"),
    );
    authoredTitleOffset = node?.position?.start.offset;
    authoredTitle = node?.children?.map((child) => child.value ?? "").join("").trim();
  };
  const rehype = () => (tree: ReaderNode) => {
    const first = tree.children?.find((node) => node.type !== "text" || node.value?.trim());
    const plainTitle = first?.tagName === "h1" && authoredTitleOffset !== undefined &&
      first.position?.start.offset === authoredTitleOffset ? authoredTitle : undefined;
    result.title = plainTitle && (title === undefined || plainTitle === title) ? plainTitle : undefined;
    if (result.title && tree.children) tree.children = tree.children.filter((node) => node !== first);
  };
  return { result, remark: [remark], rehype: [rehype] };
}

function Outline({ headings }: { headings: Heading[] }) {
  const t = useTranslate();
  return <nav aria-label={t("On this page")}><ul>{headings.map((heading) => (
    <li key={heading.id} style={{ paddingInlineStart: `${Math.max(0, heading.level - 2) * 12}px` }}>
      <Link href={`${location.pathname}${location.search}#${encodeURIComponent(heading.id.slice(HEADING_ID_PREFIX.length))}`} onClick={(event) => {
        if (event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey) {
          document.getElementById(heading.id)?.focus({ preventScroll: true });
        }
      }}>{heading.text}</Link>
    </li>
  ))}</ul></nav>;
}

/** A Wiki-only reader; the editor and other Markdown previews retain their own rendering. */
export default function WikiReader({ text, path, managedTitle, header, empty }: {
  text: string;
  path?: string;
  managedTitle?: string;
  header: (title: string | undefined, id: string | undefined) => ReactNode;
  empty?: ReactNode;
}) {
  const t = useTranslate();
  const { meta, body } = useMemo(() => path === undefined ? { meta: [], body: text } : splitFrontmatter(text), [path, text]);
  const { result, remark, rehype } = useMemo(() => readerPlugins(managedTitle), [body, path, managedTitle]);
  const [state, setState] = useState<{ source: typeof result; info: ReaderInfo } | null>(null);
  const info = state?.source === result ? state.info : { headings: [] };
  const root = useRef<HTMLDivElement>(null);
  const article = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    const issued = new Set<string>();
    const title = result.title === undefined ? undefined : { text: result.title, id: issueHeadingId(result.title, issued) };
    const headings: Heading[] = [];
    let legacyFootnoteId: string | undefined;
    // Use rendered text, including Md's policy-controlled fallback text, as existing fragments do.
    article.current?.querySelectorAll<HTMLElement>("h1,h2,h3,h4,h5,h6").forEach((heading) => {
      if (heading.id === "footnote-label") {
        // Preserve the old fragment without changing GFM's reference IDs or exposing the heading in the outline.
        legacyFootnoteId = issueHeadingId(heading.textContent ?? "", issued);
        return;
      }
      const text = heading.textContent ?? "";
      const id = issueHeadingId(text, issued);
      if (id) {
        heading.id = id;
        heading.tabIndex = -1;
        headings.push({ id, text, level: Number(heading.tagName[1]) });
      } else {
        heading.removeAttribute("id");
        heading.removeAttribute("tabindex");
      }
    });
    setState({ source: result, info: { title, headings, legacyFootnoteId } });
  }, [result]);
  useLayoutEffect(() => {
    const scroll = () => {
      let target: string;
      try { target = headingSlug(decodeURIComponent(location.hash.slice(1))); } catch { return; }
      if (!target) return;
      const id = HEADING_ID_PREFIX + target;
      const element = id === info.legacyFootnoteId
        ? article.current?.querySelector("[data-footnotes]")
        : document.getElementById(id);
      if (element && root.current?.contains(element)) element.scrollIntoView();
    };
    scroll();
    window.addEventListener("popstate", scroll);
    window.addEventListener("hashchange", scroll);
    window.addEventListener(NAVIGATED, scroll);
    return () => {
      window.removeEventListener("popstate", scroll);
      window.removeEventListener("hashchange", scroll);
      window.removeEventListener(NAVIGATED, scroll);
    };
  }, [info]);
  const outline = info.headings.length >= 2;
  return <div ref={root} className="wk-reader">
    {header(info.title?.text, info.title?.id)}
    {outline && <details className="wk-outline-mobile"><summary>{t("On this page")}</summary><Outline headings={info.headings} /></details>}
    <div className="wk-reader-layout">
      <article ref={article} className="md wk-md issue-reader">
        {meta.length > 0 && <dl className="wk-front">{meta.map(([key, value], index) => <div key={index}><dt>{key}</dt><dd>{value}</dd></div>)}</dl>}
        {body.trim() ? <Md text={body} wikiPage={path} remarkPlugins={remark} rehypePlugins={rehype} /> : empty}
      </article>
      {outline && <aside className="wk-outline"><div>{t("On this page")}</div><Outline headings={info.headings} /></aside>}
    </div>
  </div>;
}
