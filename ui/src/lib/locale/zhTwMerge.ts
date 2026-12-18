/** Merge translation maps with last-write-wins semantics matching `Object.assign`. */
export function assignAll(
  target: Record<string, string>,
  ...sources: readonly Record<string, string>[]
): Record<string, string> {
  for (const source of sources) {
    Object.assign(target, source);
  }
  return target;
}

/** Merge translation maps with first-write-wins precedence (`Object.hasOwn`). */
export function fillMissing(
  target: Record<string, string>,
  ...sources: readonly Record<string, string>[]
): Record<string, string> {
  for (const source of sources) {
    for (const [key, value] of Object.entries(source)) {
      if (!Object.hasOwn(target, key)) target[key] = value;
    }
  }
  return target;
}
