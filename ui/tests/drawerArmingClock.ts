/** Control the staged drawer's 400ms re-arming timer without delaying the test. */
export function drawerArmingClock(win: Window) {
  const setTimeout = win.setTimeout.bind(win);
  const clearTimeout = win.clearTimeout.bind(win);
  const now = Date.now;
  const pending = new Map<number, () => void>();
  let nextId = -1;
  let offset = 0;
  Date.now = () => now() + offset;
  win.setTimeout = ((handler: TimerHandler, delay?: number, ...args: unknown[]) => {
    if (delay !== 400 || typeof handler !== "function") return setTimeout(handler, delay, ...args);
    const id = nextId--;
    pending.set(id, () => handler(...args));
    return id;
  }) as typeof win.setTimeout;
  win.clearTimeout = ((id?: number) => {
    if (id !== undefined && pending.delete(id)) return;
    clearTimeout(id);
  }) as typeof win.clearTimeout;
  return {
    advance() {
      if (!pending.size) return;
      offset += 400;
      const callbacks = [...pending.values()];
      pending.clear();
      for (const callback of callbacks) callback();
    },
    restore() {
      win.setTimeout = setTimeout;
      win.clearTimeout = clearTimeout;
      Date.now = now;
      pending.clear();
    },
  };
}
