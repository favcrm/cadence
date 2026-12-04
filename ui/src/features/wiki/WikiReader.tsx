import { useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslate } from "../../lib/locale";
import { NAVIGATED } from "../../lib/useLocation";
import { IconCaret } from "../../ui/icons";
import Link from "../../ui/Link";
import Md from "../../ui/Md";
import { splitFrontmatter } from "./citations";
import { HEADING_ID_PREFIX, headingSlug, issueHeadingId } from "./headingSlug";

type Heading = { id: string; element: HTMLElement; text: string; level: number };
type Footnotes = { section: Element; targets: Map<string, Element>; collisions?: Set<string> };
type ReaderInfo = {
  title?: { text: string; id: string | undefined };
  headings: Heading[];
  footnotes?: Footnotes;
  legacyFootnoteId?: string;
};
const EMPTY_INFO: ReaderInfo = { headings: [] };
// Keep generated DOM targets out of the authored-heading namespace.
const FOOTNOTE_FRAGMENT_PREFIX = "footnote:";
const GFM_FOOTNOTE_ID = /^user-content-fn(?:ref)?-.+$/;
type ReaderNode = {
  type: string;
  depth?: number;
  tagName?: string;
  value?: string;
  properties?: Record<string, unknown>;
  position?: { start: { offset?: number } };
  children?: ReaderNode[];
};

function decodeFragment(raw: string): string | undefined {
  try { return decodeURIComponent(raw); } catch { return undefined; }
}

function prepareFootnotes(tree: ReaderNode, collisions: ReadonlySet<string> | undefined) {
  const footer = tree.children?.find((node) => node.tagName === "section" && node.properties?.dataFootnotes === true);
  if (!footer) return;
  function visit(node: ReaderNode, inFooter: boolean) {
    const inside = inFooter || node === footer;
    const props = node.properties;
    if (props) {
      const reference = node.tagName === "a" && props.dataFootnoteRef === true;
      if ((reference || (inside && node.tagName === "li")) && typeof props.id === "string" && GFM_FOOTNOTE_ID.test(props.id)) {
        props.id = FOOTNOTE_FRAGMENT_PREFIX + props.id;
      }
      if ((reference || (inside && node.tagName === "a" && props.dataFootnoteBackref !== undefined)) &&
          typeof props.href === "string" && props.href.startsWith("#")) {
        props.dataWikiFootnoteLink = true;
        const id = props.href.slice(1);
        if (collisions?.has(id)) props.href = `#${encodeURIComponent(FOOTNOTE_FRAGMENT_PREFIX + id)}`;
      }
    }
    if (node.children) for (const child of node.children) visit(child, inside);
  }
  visit(tree, false);
}

function collectFootnotes(article: HTMLElement | null, issued: ReadonlySet<string>): Footnotes | undefined {
  const section = article?.querySelector("[data-footnotes]");
  if (!article || !section) return undefined;
  const targets = new Map<string, Element>();
  let collisions: Set<string> | undefined;
  for (const element of article.querySelectorAll("[data-footnotes] #footnote-label, [data-footnotes] li[id], a[data-footnote-ref][id]")) {
    const id = element.id.startsWith(FOOTNOTE_FRAGMENT_PREFIX) ? element.id.slice(FOOTNOTE_FRAGMENT_PREFIX.length) : element.id;
    targets.set(id, element);
    // GFM IDs can contain literal percent escapes; decode only for the legacy slug comparison.
    const decoded = decodeFragment(id);
    if (decoded !== undefined && issued.has(headingSlug(decoded))) (collisions ??= new Set()).add(id);
  }
  return { section, targets, collisions };
}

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
  const rehype = (collisions: ReadonlySet<string> | undefined) => () => (tree: ReaderNode) => {
    const first = tree.children?.find((node) => node.type !== "text" || node.value?.trim());
    const plainTitle = first?.tagName === "h1" && authoredTitleOffset !== undefined &&
      first.position?.start.offset === authoredTitleOffset ? authoredTitle : undefined;
    result.title = plainTitle && (title === undefined || plainTitle === title) ? plainTitle : undefined;
    if (result.title && tree.children) tree.children = tree.children.filter((node) => node !== first);
    prepareFootnotes(tree, collisions);
  };
  return { result, remark: [remark], rehype };
}

function Outline({ headings, activeHeading }: { headings: Heading[]; activeHeading: string | undefined }) {
  const t = useTranslate();
  return <nav aria-label={t("On this page")}><ul>{headings.map((heading) => (
    <li key={heading.id} style={{ paddingInlineStart: `${Math.max(0, heading.level - 2) * 12}px` }}>
      <Link href={`${location.pathname}${location.search}#${encodeURIComponent(heading.id.slice(HEADING_ID_PREFIX.length))}`} aria-current={heading.id === activeHeading ? "location" : undefined} onClick={(event) => {
        if (event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey) {
          heading.element.focus({ preventScroll: true });
          const disclosure = event.currentTarget.closest<HTMLDetailsElement>("details.wk-outline-mobile");
          if (disclosure) disclosure.open = false;
        }
      }}>{heading.text}</Link>
    </li>
  ))}</ul></nav>;
}

/** A Wiki-only reader; the editor and other Markdown previews retain their own rendering. */
export default function WikiReader({ text, path, managedTitle, header, fallback }: {
  text: string | null;
  path?: string;
  managedTitle?: string;
  header: (title: string | undefined, id: string | undefined) => ReactNode;
  fallback?: ReactNode;
}) {
  const t = useTranslate();
  const { meta, body } = useMemo(() => path === undefined || text === null ? { meta: [], body: text } : splitFrontmatter(text), [path, text]);
  const plugins = useMemo(() => body === null ? null : readerPlugins(managedTitle), [body, path, managedTitle]);
  const result = plugins?.result;
  const [state, setState] = useState<{ source: ReturnType<typeof readerPlugins>["result"]; info: ReaderInfo } | null>(null);
  const [activeHeading, setActiveHeading] = useState<string>();
  const info = state && state.source === result ? state.info : EMPTY_INFO;
  const collisions = info.footnotes?.collisions;
  const rehype = plugins?.rehype;
  const rehypePlugins = useMemo(() => rehype && [rehype(collisions)], [rehype, collisions]);
  const root = useRef<HTMLDivElement>(null);
  const article = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    if (!result) return;
    const issued = new Set<string>();
    const title = result.title === undefined ? undefined : { text: result.title, id: issueHeadingId(result.title, issued) };
    const headings: Heading[] = [];
    let legacyFootnoteId: string | undefined;
    // Use rendered text, including Md's policy-controlled fallback text, as existing fragments do.
    article.current?.querySelectorAll<HTMLElement>("h1,h2,h3,h4,h5,h6").forEach((heading) => {
      if (heading.id === "footnote-label") {
        // Keep the legacy #footnotes target without showing its generated label in the outline.
        legacyFootnoteId = issueHeadingId(heading.textContent ?? "", issued);
        return;
      }
      const text = heading.textContent ?? "";
      const id = issueHeadingId(text, issued);
      if (id) {
        heading.id = id;
        heading.tabIndex = -1;
        headings.push({ id, element: heading, text, level: Number(heading.tagName[1]) });
      } else {
        heading.removeAttribute("id");
        heading.removeAttribute("tabindex");
      }
    });
    const footnotes = collectFootnotes(article.current, issued);
    setState({ source: result, info: { title, headings, footnotes, legacyFootnoteId } });
  }, [result]);
  useLayoutEffect(() => {
    if (info === EMPTY_INFO) return;
    const syncFragment = () => {
      const hash = location.hash;
      if (!hash && !location.href.endsWith("#")) {
        setActiveHeading(info.headings[0]?.id);
        return;
      }
      const raw = hash.slice(1);
      const fragment = decodeFragment(raw);
      const footnotes = info.footnotes;
      const noteId = fragment?.startsWith(FOOTNOTE_FRAGMENT_PREFIX) ? fragment.slice(FOOTNOTE_FRAGMENT_PREFIX.length) : undefined;
      // Reserve only generated note URLs; e.g. #footnote:%20setup still names "Footnote: setup".
      if (noteId && GFM_FOOTNOTE_ID.test(noteId)) {
        setActiveHeading(undefined);
        footnotes?.targets.get(noteId)?.scrollIntoView();
        return;
      }
      // Old bookmarks keep the authored target when a generated footnote used the same URL.
      const slug = fragment ? headingSlug(fragment) : "";
      const id = slug ? HEADING_ID_PREFIX + slug : undefined;
      const heading = id ? info.headings.find((entry) => entry.id === id) : undefined;
      setActiveHeading(heading?.id);
      let element: Element | null | undefined = heading?.element;
      if (!element && id) {
        if (id === info.title?.id) element = document.getElementById(id);
        else if (id === info.legacyFootnoteId) element = footnotes?.section;
      }
      if (!element && footnotes) {
        element = footnotes.targets.get(raw);
        if (!element && fragment !== undefined && fragment !== raw) element = footnotes.targets.get(fragment);
      }
      if (element && root.current?.contains(element)) element.scrollIntoView();
    };
    syncFragment();
    window.addEventListener("popstate", syncFragment);
    window.addEventListener("hashchange", syncFragment);
    window.addEventListener(NAVIGATED, syncFragment);
    return () => {
      window.removeEventListener("popstate", syncFragment);
      window.removeEventListener("hashchange", syncFragment);
      window.removeEventListener(NAVIGATED, syncFragment);
    };
  }, [info]);
  const outline = info.headings.length >= 2;
  return <div ref={root} className="wk-reader">
    {header(info.title?.text, info.title?.id)}
    {outline && <details className="wk-outline-mobile">
      <summary>{t("On this page")}<IconCaret size={12} /></summary>
      <Outline headings={info.headings} activeHeading={activeHeading} />
    </details>}
    <div className="wk-reader-layout">
      {body === null ? fallback : <article ref={article} className="md issue-reader wk-reader-prose">
        {meta.length > 0 && <dl className="wk-front">{meta.map(([key, value], index) => <div key={index}><dt>{key}</dt><dd>{value}</dd></div>)}</dl>}
        {body.trim() ? <Md text={body} wikiPage={path} remarkPlugins={plugins?.remark} rehypePlugins={rehypePlugins} /> : fallback}
      </article>}
      {outline && <aside className="wk-outline">
        <div className="wk-outline-label">{t("On this page")}</div>
        <Outline headings={info.headings} activeHeading={activeHeading} />
      </aside>}
    </div>
  </div>;
}
