import { citationsIn, isWikiRevisionHref, sharedCollectionCitations, splitFrontmatter, wikiLinkHref, wikiRevisionHref } from "../src/features/wiki/citations";

function equal(actual: unknown, expected: unknown, what: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${what}: expected ${e}, got ${a}`);
}

// CAD-1917 item 1: only a block with at least one `key: value` pair is metadata.
const noPairs = "---\njust a note\n---\nBody\n";
equal(splitFrontmatter(noPairs), { meta: [], body: noPairs }, "a block without pairs stays in the body");
// A YAML list under a key keeps its items.
equal(
  splitFrontmatter("---\ntitle: T\ntags:\n  - a\n  - b\n---\nBody\n"),
  { meta: [["title", "T"], ["tags", "a, b"]], body: "Body\n" },
  "list items join under their key",
);

// Item 3: a relative link keeps its fragment, query and hash.
equal(wikiLinkHref("global/a/b.md", "c.md#heading"), "/wiki/global/a/c.md#heading", "fragment kept");
equal(wikiLinkHref("global/a/b.md", "c.md?at=" + "a".repeat(40) + "#h"), "/wiki/global/a/c.md?at=" + "a".repeat(40) + "#h", "query and hash kept");

// Both citation formats preserve the complete revision and its locators.
const fnv = "fnv1a:0123456789abcdef";
const sha1 = "1".repeat(40);
const sha256 = "ab".repeat(32);
const citation = (text: string) => citationsIn(text).map(({ citation }) => citation);
equal(citation(`global/a.md @ ${fnv} #Cleanup`), [{ path: "global/a.md", revision: fnv, section: "Cleanup" }], "legacy native content citation keeps the heading");
equal(citation(`projects/demo/b.md @ rev ${sha1} page 12`), [{ path: "projects/demo/b.md", revision: sha1, page: 12 }], "documented native commit citation keeps the page");
equal(citation(`See global/overview.md and projects/demo/Café guide.md @ rev ${sha256}.`), [], "an ambiguous candidate never links a root-like suffix");
equal(citation(`projects/demo/Café guide.md @ rev ${sha256}`), [
  { path: "projects/demo/Café guide.md", revision: sha256 },
], "an unambiguous filename retains its space");
equal(citation(`"projects/demo/Team global/guide.md" @ rev ${sha256}`), [
  { path: "projects/demo/Team global/guide.md", revision: sha256 },
], "quoting preserves an exact path with a root-like segment");
equal(citation(`global/c.md @ rev ${sha256} #Source page 9.`), [{ path: "global/c.md", revision: sha256, section: "Source", page: 9 }], "hosted citation keeps all 64 hex digits and both locators");
equal(citation(`global/c.md @ ${sha256}`), [{ path: "global/c.md", revision: sha256 }], "the legacy syntax also keeps the whole SHA-256");
equal(citation(`global/c.md @ rev ${sha256}0`), [], "an overlong revision is not a citation to its prefix");
const pinned = wikiRevisionHref("global/c.md", { at: sha256, section: "Source", page: 9 });
equal(pinned, `/wiki/global/c.md?at=${sha256}&section=Source&page=9`, "router carries the whole hosted revision");
equal(isWikiRevisionHref(pinned), true, "the Markdown link guard accepts the full hosted revision");
equal(isWikiRevisionHref(`/wiki/global/c.md#pin?at=${sha256}`), false, "a fragment cannot supply the revision query");
equal(isWikiRevisionHref(`/wiki/global/unsafe%2falias.md?at=${sha256}`), false, "encoded separators do not change the pinned path");
const reserved = wikiRevisionHref("global/Notes #1?.md", { at: sha256 });
equal(isWikiRevisionHref(reserved), true, "encoded delimiters are safe filename characters");
equal(isWikiRevisionHref(wikiRevisionHref("global", { at: sha256 })), true, "a restored root file can still open at its revision");
equal("error" in sharedCollectionCitations(`projects/demo/policy/source.md @ rev ${sha256}`), true, "a hosted pin does not offer the unsupported correction workflow");
equal("error" in sharedCollectionCitations(`projects/demo/policy/source.md @ rev ${fnv}`), false, "native correction evidence stays available");

// Item 7: the wiki root opens in place.
equal(wikiLinkHref("global/a/b.md", "/wiki"), "/wiki", "/wiki");
equal(wikiLinkHref("global/a/b.md", "/wiki/"), "/wiki", "/wiki/");
equal(wikiLinkHref("global/a/b.md", "../../"), "/wiki", "../../ to the wiki root");

// Confinement and item 6.
for (const bad of [
  "/", "/settings", "../../..", "..%2fsettings", "/wiki/..%2fsettings", "/wiki/%09../settings", "/wiki/a%5cb",
  "/wiki/a%2fb", "/wiki/a%00b", "/wikifoo", "https://x.test/wiki/a", "//evil.test/wiki/a", "javascript:alert(1)", "#top",
]) equal(wikiLinkHref("global/a/b.md", bad), null, `refused ${bad}`);
equal(wikiLinkHref("global/a/b.md", "%2e%2e/%2e%2e/%2e%2e/x"), null, "encoded dot segments cannot climb out");
