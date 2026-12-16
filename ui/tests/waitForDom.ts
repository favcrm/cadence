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
