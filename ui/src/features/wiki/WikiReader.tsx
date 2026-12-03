import { useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslate } from "../../lib/locale";
import { NAVIGATED } from "../../lib/useLocation";
import Link from "../../ui/Link";
import Md from "../../ui/Md";
import { splitFrontmatter } from "./citations";
import { HEADING_ID_PREFIX, headingSlug, issueHeadingId } from "./headingSlug";

type Heading = { id: string; text: string; level: number };
type ReaderInfo = { title?: Heading; headings: Heading[] };
type ReaderNode = {
  type: string;
  depth?: number;
  tagName?: string;
  value?: string;
  position?: { start: { offset?: number } };
  properties?: Record<string, unknown>;
  children?: ReaderNode[];
};
const nodeText = (node: ReaderNode): string => node.type === "text" || node.type === "raw"
  ? node.value ?? "" : (node.children ?? []).map(nodeText).join("");

function readerPlugins(title: string | undefined) {
  let authoredTitleOffset: number | undefined;
  const result = { info: { headings: [] } as ReaderInfo };
  const remark = () => (tree: ReaderNode) => {
    // Match the authored node by position: automatic links are not authored formatting.
    authoredTitleOffset = tree.children?.find((node) =>
      node.type === "heading" && node.depth === 1 && node.children?.every((child) => child.type === "text"),
    )?.position?.start.offset;
  };
  const rehype = () => (tree: ReaderNode) => {
    const first = tree.children?.find((node) => node.type !== "text" || node.value?.trim());
    const plainTitle = first?.tagName === "h1" && authoredTitleOffset !== undefined &&
      first.position?.start.offset === authoredTitleOffset ? nodeText(first).trim() : "";
    const promote = !!plainTitle && (title === undefined || plainTitle === title);
    const issued = new Set<string>();
    const headings: Heading[] = [];
    let promoted: Heading | undefined;
    const visit = (node: ReaderNode) => {
      const match = /^h([1-6])$/.exec(node.tagName ?? "");
      // GFM adds a generated footnote label, not an authored section.
      if (match && node.position) {
        const text = nodeText(node);
        const id = issueHeadingId(text, issued);
        if (id) {
          const heading = { id, text, level: Number(match[1]) };
          if (node === first && promote) promoted = heading;
          else {
            node.properties = { ...node.properties, id, tabIndex: -1 };
            headings.push(heading);
          }
        }
        if (node === first && promote && !promoted) promoted = { id: "", text: plainTitle, level: 1 };
      }
      node.children?.forEach(visit);
    };
    visit(tree);
    if (promote && tree.children) tree.children = tree.children.filter((node) => node !== first);
    result.info = { title: promoted, headings };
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
  useLayoutEffect(() => { setState({ source: result, info: result.info }); }, [result]);
  useLayoutEffect(() => {
    const scroll = () => {
      let target: string;
      try { target = headingSlug(decodeURIComponent(location.hash.slice(1))); } catch { return; }
      if (!target) return;
      const element = document.getElementById(HEADING_ID_PREFIX + target);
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
    {header(info.title?.text, info.title?.id || undefined)}
    {outline && <details className="wk-outline-mobile"><summary>{t("On this page")}</summary><Outline headings={info.headings} /></details>}
    <div className="wk-reader-layout">
      <article className="md wk-md issue-reader">
        {meta.length > 0 && <dl className="wk-front">{meta.map(([key, value], index) => <div key={index}><dt>{key}</dt><dd>{value}</dd></div>)}</dl>}
        {body.trim() ? <Md text={body} wikiPage={path} remarkPlugins={remark} rehypePlugins={rehype} /> : empty}
      </article>
      {outline && <aside className="wk-outline"><div>{t("On this page")}</div><Outline headings={info.headings} /></aside>}
    </div>
  </div>;
}
