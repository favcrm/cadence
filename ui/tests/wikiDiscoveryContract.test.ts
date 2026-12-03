import type * as ApiModule from "../src/features/wiki/api";
import type * as DiscoveryModule from "../src/features/wiki/discovery";
import type * as PrivateSessionModule from "../src/lib/privateSession";
import type { WikiDiscoveryRow } from "../src/features/wiki/api";

declare function require(name: string): unknown;
const { wiki } = require("../src/features/wiki/api") as typeof ApiModule;
const { discoveryRoute } = require("../src/features/wiki/discovery") as typeof DiscoveryModule;
const { allowPrivateReads, pausePrivateReads, withPrivateOperation } = require("../src/lib/privateSession") as typeof PrivateSessionModule;
const fs = require("fs") as { readFileSync(path: string, encoding: string): string };
const process = require("process") as { cwd(): string; exitCode: number };
const fixture = JSON.parse(fs.readFileSync(`${process.cwd()}/../tests/fixtures/agenticos/wiki-discovery.contract.json`, "utf8")) as {
  recent: { rows: WikiDiscoveryRow[] };
  file_lookup: { rows: WikiDiscoveryRow[] };
};
function assert(value: unknown, message: string): asserts value { if (!value) throw new Error(message); }
const originalFetch = globalThis.fetch;
const requests: string[] = [];
// The UI targets ES2023, before Promise.withResolvers.
let release!: (value: Response) => void;
let markStarted!: () => void;
const held = new Promise<Response>((resolve) => { release = resolve; });
const started = new Promise<void>((resolve) => { markStarted = resolve; });
const json = (value: unknown) => new Response(JSON.stringify(value), { headers: { "content-type": "application/json" } });
globalThis.fetch = (async (input: RequestInfo | URL) => {
  requests.push(String(input));
  if (String(input).includes("q=held")) { markStarted(); return held; }
  return json(fixture.recent);
}) as typeof fetch;
async function run() {
  try {
    allowPrivateReads();
    const recent = await wiki.discovery("");
    assert(requests[0] === "/api/wiki/discovery", "blank lookup uses the recency endpoint");
    assert(recent.rows.map((row) => row.title).join("|") === fixture.recent.rows.map((row) => row.title).join("|"), "server recency order is preserved");
    const file = fixture.file_lookup.rows[0];
    const target = discoveryRoute(file);
    assert(file.kind === "file" && target.screen === "wiki" && target.file === file.id && target.version === file.version, "file lookup preserves its exact id and version");
    const result = withPrivateOperation((operation) => wiki.discovery("held", operation)).then(() => true, () => false);
    await started;
    pausePrivateReads();
    release(json(fixture.file_lookup));
    assert(!(await result), "a response held across a private-session pause is rejected");
  } finally {
    globalThis.fetch = originalFetch;
    allowPrivateReads();
  }
}
void run().catch((error) => { console.error(error); process.exitCode = 1; });
