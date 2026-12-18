/** Focus can move without a DOM mutation when a drawer restores its opener. */
export function waitForFocus(target: HTMLElement): Promise<void> {
  if (target === document.activeElement) return Promise.resolve();
  return new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => {
      target.removeEventListener("focus", focused);
      reject(new Error(`Expected focus on ${target.tagName}, got ${document.activeElement?.tagName}`));
    }, 2000);
    function focused() {
      clearTimeout(timer);
      resolve();
    }
    target.addEventListener("focus", focused, { once: true });
  });
}

/** Await a DOM assertion on mutations, retaining a deadline for missing updates. */
export function waitForDom(check: () => void, timeout: number): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    let lastError: unknown;
    const observer = new MutationObserver(run);
    const timer = setTimeout(() => {
      observer.disconnect();
      reject(lastError);
    }, timeout);
    function run() {
      try {
        check();
        observer.disconnect();
        clearTimeout(timer);
        resolve();
      } catch (error) {
        lastError = error;
      }
    }
    observer.observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
    run();
  });
}
