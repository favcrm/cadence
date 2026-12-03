// Preserve the Wiki citation fragment rules, including non-Latin characters.
export const headingSlug = (text: string) => text.trim().toLowerCase().replace(/[^\p{L}\p{N}\s_-]/gu, "").replace(/\s/g, "-");
