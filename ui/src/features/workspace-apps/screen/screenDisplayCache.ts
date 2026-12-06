import { Resource } from "../../../lib/cache";
import { onPrivateSessionReset } from "../../../lib/privateSession";
import { PUSH_BYTES_MAX, pushBytes, type ActionArgs, type ReadObservation, type ScreenPush } from "./screenProtocol";

const READS = new Set([
  "records.list",
  "records.show",
  "segments.list",
  "segments.show",
  "content.list",
  "content.show",
  "whatsapp.conversations.list",
  "whatsapp.messages",
]);

const DB_NAME = "cadence.screen.display.v1";
const STORE = "entries";
const MAX_ENTRY_BYTES = 65536;
const MAX_TOTAL_BYTES = 4 * 1024 * 1024;
const MAX_ENTRIES = 32;
const MAX_PER_SCOPE = 16;
const MAX_AGE_MS = 24 * 60 * 60 * 1000;
const HYDRATE_TIMEOUT_MS = 120;

function canonical(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (value && typeof value === "object") return `{${Object.entries(value).sort(([a], [b]) => a.localeCompare(b)).map(([k, v]) => `${JSON.stringify(k)}:${canonical(v)}`).join(",")}}`;
  return JSON.stringify(value);
}

interface Entry {
  scope: string;
  domain: string;
  operation: string;
  args: ActionArgs;
  size: number;
  savedAt: number;
  resource: Resource<unknown>;
}

interface PersistedEntry {
  key: string;
  session: string;
  scope: string;
  domain: string;
  operation: string;
  args: ActionArgs;
  data: unknown;
  size: number;
  savedAt: number;
}

const entries = new Map<string, Entry>();
const epochs = new Map<string, number>();
let session: string | null = null;
let epochCounter = 0;
let epochFloor = 0;
let purgeGen = 0;
let hydratedSession: string | null = null;
let hydrateInFlight: { key: string; promise: Promise<void> } | null = null;
let dbConnection: { factory: IDBFactory; promise: Promise<IDBDatabase | null> } | null = null;
let pendingPersist: Promise<void> = Promise.resolve();

function trackPersist(task: Promise<void>): void {
  pendingPersist = pendingPersist.then(() => task, () => task);
}

function awaitTx(tx: IDBTransaction): Promise<void> {
  return new Promise((resolve) => {
    tx.oncomplete = () => resolve();
    tx.onerror = () => resolve();
    tx.onabort = () => resolve();
  });
}

function openDatabase(): Promise<IDBDatabase | null> {
  if (typeof indexedDB === "undefined") return Promise.resolve(null);
  if (dbConnection && dbConnection.factory === indexedDB) return dbConnection.promise;
  const factory = indexedDB;
  const promise = new Promise<IDBDatabase | null>((resolve) => {
    let request: IDBOpenDBRequest;
    try {
      request = factory.open(DB_NAME, 1);
    } catch {
      resolve(null);
      return;
    }
    request.onupgradeneeded = () => {
      const db = request.result;
      if (!db.objectStoreNames.contains(STORE)) {
        db.createObjectStore(STORE, { keyPath: "key" });
      }
    };
    request.onsuccess = () => {
      const db = request.result;
      db.onversionchange = () => {
        db.close();
        if (dbConnection?.factory === factory) dbConnection = null;
      };
      resolve(db);
    };
    request.onerror = () => resolve(null);
    request.onblocked = () => resolve(null);
  });
  dbConnection = { factory, promise };
  return promise;
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return !!v && typeof v === "object" && !Array.isArray(v);
}

function parsePersistedEntry(raw: unknown): PersistedEntry | null {
  if (!isPlainObject(raw)) return null;
  if (
    typeof raw.key !== "string" ||
    typeof raw.session !== "string" ||
    typeof raw.scope !== "string" ||
    typeof raw.domain !== "string" ||
    typeof raw.operation !== "string" ||
    !READS.has(raw.operation) ||
    !isPlainObject(raw.args) ||
    !("data" in raw) ||
    typeof raw.size !== "number" ||
    !Number.isSafeInteger(raw.size) ||
    raw.size <= 0 ||
    raw.size > MAX_ENTRY_BYTES ||
    typeof raw.savedAt !== "number" ||
    !Number.isFinite(raw.savedAt)
  ) {
    return null;
  }
  return raw as unknown as PersistedEntry;
}

function insertMemoryEntry(
  key: string,
  scope: string,
  domain: string,
  operation: string,
  args: ActionArgs,
  data: unknown,
  size: number,
  savedAt: number,
): string[] {
  const evicted: string[] = [];
  const resource = entries.get(key)?.resource ?? new Resource<unknown>(async () => { throw new Error("Display observations never fetch"); });
  resource.write(() => data);
  entries.delete(key);
  entries.set(key, { scope, domain, operation, args, size, savedAt, resource });
  const scoped = [...entries].filter(([, e]) => e.scope === scope);
  for (const [old] of scoped.slice(0, Math.max(0, scoped.length - MAX_PER_SCOPE))) {
    entries.delete(old);
    evicted.push(old);
  }
  while (entries.size > MAX_ENTRIES || [...entries.values()].reduce((n, e) => n + e.size, 0) > MAX_TOTAL_BYTES) {
    const oldest = entries.keys().next().value;
    if (oldest === undefined) break;
    entries.delete(oldest);
    evicted.push(oldest);
  }
  return evicted;
}

async function persistPutAndEvict(row: PersistedEntry, evicted: string[], expectedGen: number): Promise<void> {
  const db = await openDatabase();
  if (!db || purgeGen !== expectedGen) return;
  try {
    const tx = db.transaction(STORE, "readwrite");
    const done = awaitTx(tx);
    const store = tx.objectStore(STORE);
    store.put(row);
    for (const k of evicted) {
      if (k !== row.key) store.delete(k);
    }
    await done;
  } catch {
    // Best-effort host display persistence; memory cache remains authoritative.
  }
}

async function persistDeleteKeys(keys: string[], expectedGen: number): Promise<void> {
  if (!keys.length) return;
  const db = await openDatabase();
  if (!db || purgeGen !== expectedGen) return;
  try {
    const tx = db.transaction(STORE, "readwrite");
    const done = awaitTx(tx);
    const store = tx.objectStore(STORE);
    for (const k of keys) store.delete(k);
    await done;
  } catch {
    // Ignore IDB failures.
  }
}

async function persistDeleteDomain(domain: string, expectedGen: number): Promise<void> {
  const db = await openDatabase();
  if (!db || purgeGen !== expectedGen) return;
  try {
    const tx = db.transaction(STORE, "readwrite");
    const done = awaitTx(tx);
    const store = tx.objectStore(STORE);
    const req = store.getAll();
    req.onsuccess = () => {
      if (purgeGen !== expectedGen) return;
      const rows = Array.isArray(req.result) ? req.result : [];
      for (const raw of rows) {
        if (isPlainObject(raw) && raw.domain === domain && typeof raw.key === "string") {
          store.delete(raw.key);
        }
      }
    };
    await done;
  } catch {
    // Ignore IDB failures.
  }
}

async function persistClear(): Promise<void> {
  const db = await openDatabase();
  if (!db) return;
  try {
    const tx = db.transaction(STORE, "readwrite");
    const done = awaitTx(tx);
    tx.objectStore(STORE).clear();
    await done;
  } catch {
    // Ignore IDB failures.
  }
}

/** Host memory + bounded host IndexedDB SWR store. Neither a Resource snapshot nor its partition grants permission. */
export function admitDisplaySession(key: string): void {
  if (session === key) return;
  if (session !== null) {
    // Live switch from one authenticated session to another: wipe memory + IndexedDB.
    purgeDisplayCache();
  } else {
    // First admission in a fresh tab/reload: reset memory only so hydrateDisplaySession
    // can read same-session entries from IndexedDB (wrong-session rows are swept there).
    entries.clear();
    epochs.clear();
    hydratedSession = null;
    hydrateInFlight = null;
    epochFloor = ++epochCounter;
  }
  session = key;
}

export function purgeDisplayCache(): void {
  purgeGen++;
  entries.clear();
  epochs.clear();
  session = null;
  hydratedSession = null;
  hydrateInFlight = null;
  epochFloor = ++epochCounter;
  trackPersist(persistClear());
}

onPrivateSessionReset(purgeDisplayCache);

export async function hydrateDisplaySession(key: string, operations?: readonly string[]): Promise<void> {
  admitDisplaySession(key);
  // A frame that cannot receive cached observations need not wait for IndexedDB.
  if (operations && !operations.some((operation) => READS.has(operation))) return;
  if (hydratedSession === key) return;
  if (typeof indexedDB === "undefined") {
    hydratedSession = key;
    return;
  }
  if (hydrateInFlight?.key === key) return hydrateInFlight.promise;

  const startGen = purgeGen;
  const startFloor = epochFloor;
  const readTask = (async () => {
    const db = await openDatabase();
    if (!db || purgeGen !== startGen || session !== key) return;
    const rawRows = await new Promise<unknown[]>((resolve) => {
      try {
        const tx = db.transaction(STORE, "readonly");
        const req = tx.objectStore(STORE).getAll();
        req.onsuccess = () => resolve(Array.isArray(req.result) ? req.result : []);
        req.onerror = () => resolve([]);
        tx.onabort = () => resolve([]);
      } catch {
        resolve([]);
      }
    });
    if (purgeGen !== startGen || session !== key) return;

    const now = Date.now();
    const valid: PersistedEntry[] = [];
    const staleKeys: string[] = [];
    for (const raw of rawRows) {
      const parsed = parsePersistedEntry(raw);
      if (!parsed || parsed.session !== key || now - parsed.savedAt > MAX_AGE_MS || parsed.savedAt > now + 60_000) {
        if (isPlainObject(raw) && typeof raw.key === "string") staleKeys.push(raw.key);
        continue;
      }
      valid.push(parsed);
    }

    // Restore oldest -> newest so newest reads land at the tail of the LRU map.
    valid.sort((a, b) => a.savedAt - b.savedAt);
    for (const item of valid) {
      if (entries.has(item.key)) continue;
      if ((epochs.get(item.domain) ?? epochFloor) !== startFloor) continue;
      insertMemoryEntry(item.key, item.scope, item.domain, item.operation, item.args, item.data, item.size, item.savedAt);
    }
    if (staleKeys.length) trackPersist(persistDeleteKeys(staleKeys, startGen));
    hydratedSession = key;
  })();

  const bounded = Promise.race([
    readTask,
    new Promise<void>((resolve) => { setTimeout(resolve, HYDRATE_TIMEOUT_MS); }),
  ]).finally(() => {
    if (hydrateInFlight?.key === key) hydrateInFlight = null;
  });
  hydrateInFlight = { key, promise: bounded };
  return bounded;
}

export function displayEpoch(domain: string): number {
  return epochs.get(domain) ?? epochFloor;
}

export function invalidateDisplay(domain: string): void {
  // All digest buckets, including rollback. In-flight pre-write reads cannot repopulate.
  epochs.set(domain, ++epochCounter);
  for (const [key, entry] of entries) if (entry.domain === domain) entries.delete(key);
  if (epochs.size > 32) {
    entries.clear();
    epochs.clear();
    epochFloor = ++epochCounter;
    trackPersist(persistClear());
    return;
  }
  trackPersist(persistDeleteDomain(domain, purgeGen));
}

export function observeRead(scope: string, sessionKey: string, domain: string, operation: string, args: ActionArgs, data: unknown, epoch: number): void {
  if (!session || session !== sessionKey || !READS.has(operation) || epoch !== displayEpoch(domain)) return;
  const row = { operation, args, data };
  const text = JSON.stringify(row);
  const size = new TextEncoder().encode(text).byteLength;
  if (size > MAX_ENTRY_BYTES) return;
  const copy = JSON.parse(text) as ReadObservation;
  const key = canonical([scope, operation, args]);
  const savedAt = Date.now();
  const evicted = insertMemoryEntry(key, scope, domain, operation, copy.args, copy.data, size, savedAt);
  trackPersist(persistPutAndEvict(
    { key, session: sessionKey, scope, domain, operation, args: copy.args, data: copy.data, size, savedAt },
    evicted,
    purgeGen,
  ));
}

export function withReadObservations(push: ScreenPush, scope: string, rights: readonly string[]): ScreenPush {
  const out: ScreenPush = { ...push, read_observations: [] };
  for (const entry of [...entries.values()].reverse()) {
    if (entry.scope !== scope || !rights.includes(entry.operation)) continue;
    const row = { operation: entry.operation, args: entry.args, data: entry.resource.get().data };
    const candidate = { ...out, read_observations: [...out.read_observations!, row] };
    if (pushBytes(candidate) <= PUSH_BYTES_MAX) out.read_observations!.push(row);
  }
  return out;
}

export const displayPlanKey = (args: ActionArgs): string =>
  canonical({ csv_text: args.csv_text, preview_token: args.preview_token, request_id: args.request_id, decisions: args.decisions ?? [] });

/** Test-only helper to await in-flight IndexedDB persistence transactions deterministically. */
export function flushDisplayPersistenceForTests(): Promise<void> {
  return pendingPersist;
}

/** Test-only helper to simulate a browser reload while preserving IndexedDB contents. */
export function resetDisplayCacheMemoryForTests(): void {
  entries.clear();
  epochs.clear();
  session = null;
  hydratedSession = null;
  hydrateInFlight = null;
  epochFloor = ++epochCounter;
  dbConnection = null;
  pendingPersist = Promise.resolve();
}
