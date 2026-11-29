import type * as FakeIndexedDB from "fake-indexeddb";
declare function require<T>(name: string): T;
import {
  admitDisplaySession,
  displayEpoch,
  hydrateDisplaySession,
  invalidateDisplay,
  observeRead,
  purgeDisplayCache,
  resetDisplayCacheMemoryForTests,
  withReadObservations,
} from "../src/features/workspace-apps/screen/screenDisplayCache";
import type { ScreenPush } from "../src/features/workspace-apps/screen/screenProtocol";

const { indexedDB: fakeIndexedDB } = require<typeof FakeIndexedDB>("fake-indexeddb");

const assert = {
  equal(actual: unknown, expected: unknown, why = "values must match"): void {
    if (actual !== expected) throw new Error(`${why}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  },
  ok(value: unknown, why = "condition must hold"): void {
    if (!value) throw new Error(why);
  },
};

const flushMicrotasks = async () => {
  await new Promise((resolve) => setTimeout(resolve, 25));
};

const digest = `sha256:${"a".repeat(64)}`;
const basePush: ScreenPush = {
  v: 1,
  op: "screen",
  install_id: "inst-waba",
  digest,
  tag: "waba",
  context_id: "ctx-1",
  installation: { install_id: "inst-waba", digest, title: "WhatsApp Business", name: "waba", version: "0.5.9", summary: "" },
  contexts: [{ id: "ctx-1", label: "Workspace" }],
  runs: [],
  outbox: [],
  now: 1,
};

async function run(): Promise<void> {
  const savedIndexedDB = globalThis.indexedDB;
  Object.defineProperty(globalThis, "indexedDB", { value: fakeIndexedDB, configurable: true });
  try {
    const scopeA = "scope-a".padEnd(64, "0");
    const sessionA = "session-a".padEnd(64, "1");
    const sessionB = "session-b".padEnd(64, "2");
    const domain = JSON.stringify(["inst-waba", "ctx-1"]);

    // 1. Tier 1: WABA read verbs enter display cache and replay only when caller rights include them.
    await hydrateDisplaySession(sessionA);
    const ep = displayEpoch(domain);
    observeRead(scopeA, sessionA, domain, "whatsapp.conversations.list", { limit: 25 }, { conversations: [{ conversationId: "c1" }], cursor: null }, ep);
    observeRead(scopeA, sessionA, domain, "whatsapp.messages", { conversation_id: "c1", limit: 50 }, { messages: [{ id: "m1" }], cursor: null }, ep);
    observeRead(scopeA, sessionA, domain, "records.show", { record_id: "waba_settings" }, { record: { id: "waba_settings" } }, ep);
    await flushMicrotasks();

    const full = withReadObservations(basePush, scopeA, ["whatsapp.conversations.list", "whatsapp.messages", "records.show"]);
    assert.equal(full.read_observations?.length, 3, "Tier 1 replays WABA conversations, messages, and settings");
    const restricted = withReadObservations(basePush, scopeA, ["records.show"]);
    assert.equal(restricted.read_observations?.length, 1, "Rights filter strips ungranted WABA read observations");
    assert.equal(restricted.read_observations?.[0]?.operation, "records.show");

    // 2. Tier 2: Simulated reload restores persisted observations for the same session.
    resetDisplayCacheMemoryForTests();
    assert.equal(withReadObservations(basePush, scopeA, ["whatsapp.conversations.list"]).read_observations?.length, 0, "Memory is empty before hydration");
    await hydrateDisplaySession(sessionA);
    const restored = withReadObservations(basePush, scopeA, ["whatsapp.conversations.list", "whatsapp.messages", "records.show"]);
    assert.equal(restored.read_observations?.length, 3, "Tier 2 restores persisted WABA observations across reload for same session");

    // 3. Domain invalidation removes entries from both memory and IndexedDB.
    invalidateDisplay(domain);
    await flushMicrotasks();
    resetDisplayCacheMemoryForTests();
    await hydrateDisplaySession(sessionA);
    assert.equal(withReadObservations(basePush, scopeA, ["whatsapp.conversations.list"]).read_observations?.length, 0, "Invalidated domain does not resurrect from IndexedDB");

    // 4. Cold-boot under a different session returns 0 entries AND sweeps prior session's rows from IndexedDB.
    observeRead(scopeA, sessionA, domain, "whatsapp.conversations.list", { limit: 25 }, { conversations: [{ conversationId: "c2" }], cursor: null }, displayEpoch(domain));
    await flushMicrotasks();
    resetDisplayCacheMemoryForTests();
    await hydrateDisplaySession(sessionB);
    assert.equal(withReadObservations(basePush, scopeA, ["whatsapp.conversations.list"]).read_observations?.length, 0, "Cold-boot sessionB never sees sessionA IndexedDB entries");
    await flushMicrotasks();
    resetDisplayCacheMemoryForTests();
    await hydrateDisplaySession(sessionA);
    assert.equal(withReadObservations(basePush, scopeA, ["whatsapp.conversations.list"]).read_observations?.length, 0, "sessionB hydration swept sessionA rows from IndexedDB");

    // 4b. Live session switch wipes IndexedDB immediately.
    await hydrateDisplaySession(sessionA);
    observeRead(scopeA, sessionA, domain, "whatsapp.conversations.list", { limit: 25 }, { conversations: [{ conversationId: "c2b" }], cursor: null }, displayEpoch(domain));
    await flushMicrotasks();
    admitDisplaySession(sessionB);
    await flushMicrotasks();
    resetDisplayCacheMemoryForTests();
    await hydrateDisplaySession(sessionA);
    assert.equal(withReadObservations(basePush, scopeA, ["whatsapp.conversations.list"]).read_observations?.length, 0, "Live session switch purged prior IndexedDB entries");

    // 5. Explicit purgeDisplayCache clears IndexedDB.
    await hydrateDisplaySession(sessionB);
    observeRead(scopeA, sessionB, domain, "whatsapp.conversations.list", { limit: 25 }, { conversations: [{ conversationId: "c3" }], cursor: null }, displayEpoch(domain));
    await flushMicrotasks();
    purgeDisplayCache();
    await flushMicrotasks();
    resetDisplayCacheMemoryForTests();
    await hydrateDisplaySession(sessionB);
    assert.equal(withReadObservations(basePush, scopeA, ["whatsapp.conversations.list"]).read_observations?.length, 0, "purgeDisplayCache cleared IndexedDB");

    // 6. Missing indexedDB fails open without throwing.
    Object.defineProperty(globalThis, "indexedDB", { value: undefined, configurable: true });
    resetDisplayCacheMemoryForTests();
    await hydrateDisplaySession(sessionB);
    observeRead(scopeA, sessionB, domain, "whatsapp.conversations.list", { limit: 25 }, { conversations: [{ conversationId: "c4" }], cursor: null }, displayEpoch(domain));
    assert.equal(withReadObservations(basePush, scopeA, ["whatsapp.conversations.list"]).read_observations?.length, 1, "Memory cache keeps working when indexedDB is unavailable");
  } finally {
    Object.defineProperty(globalThis, "indexedDB", { value: savedIndexedDB, configurable: true });
  }
  console.log("screen display cache Tier 1 + Tier 2 checks passed");
}

void run();
