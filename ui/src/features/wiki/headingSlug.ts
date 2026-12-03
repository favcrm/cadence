// Preserve the Wiki citation fragment rules, including non-Latin characters.
export const headingSlug = (text: string) => text.trim().toLowerCase().replace(/[^\p{L}\p{N}\s_-]/gu, "").replace(/\s/g, "-");

export const HEADING_ID_PREFIX = "user-content-";

export function issueHeadingId(text: string, issued: Set<string>): string | undefined {
  const base = headingSlug(text);
  if (!base) return undefined;
  let id = base;
  for (let n = 1; issued.has(id); n++) id = `${base}-${n}`;
  issued.add(id);
  return HEADING_ID_PREFIX + id;
}
