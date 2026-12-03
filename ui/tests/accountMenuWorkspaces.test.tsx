export {};
/**
 * A hosted Account menu stays account-only, even when the workspace offers Settings and Security.
 */
import {
  assertCondition as assert,
  assertEqual as equal,
  installHostedDom,
} from "./hostedDom.fixture";
import type { Meta } from "../src/lib/types";

declare function require<T>(name: string): T;

installHostedDom("https://acme.cadencecloud.app/");

const React = require<typeof import("react")>("react");
const { createRoot } = require<typeof import("react-dom/client")>("react-dom/client");
const { LocaleProvider } = require<typeof import("../src/lib/locale")>("../src/lib/locale");
const { NavigationProvider } = require<typeof import("../screen-ui/src/navigation")>(
  "../screen-ui/src/navigation",
);
const AccountMenu = require<typeof import("../src/ui/AccountMenu")>("../src/ui/AccountMenu").default;

const adapter = {
  href: (path: string) => path,
  navigate: () => undefined,
  modifiedClicks: "browser" as const,
};

const baseHosted = {
  hosted: true,
  read_only: false,
  signed_in: true,
  actor: "Fable",
  platform_account_configured: true,
  settings_sections: ["preferences", "security", "support"],
  session: {
    id: "sess-ws-1",
    origin: "public",
    user: { name: "Fable", email: "fable@example.test", role: "owner", handle: "fable", sub: "u_1" },
  },
} as unknown as Meta;

async function main(): Promise<void> {
  const fetches: string[] = [];
  globalThis.fetch = (async (input: RequestInfo | URL) => {
    fetches.push(String(input));
    return new Response(null, { status: 404 });
  }) as typeof fetch;

  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  React.act(() => {
    root.render(
      React.createElement(NavigationProvider, {
        adapter,
        children: React.createElement(LocaleProvider, {
          children: React.createElement(AccountMenu, {
            meta: baseHosted,
            onChange: () => undefined,
            trigger: "row",
            placement: "above-start",
          }),
        }),
      }),
    );
  });
  const trigger = host.querySelector<HTMLButtonElement>("button[aria-haspopup=dialog]");
  assert(trigger, "hosted Account trigger renders");
  await React.act(async () => trigger.click());
  const panel = host.querySelector("[role=dialog]");
  assert(panel, "hosted Account menu opens");
  equal(
    Array.from(panel.querySelectorAll("a[href], button"), (action) => action.textContent?.trim()).join(", "),
    "Technical support, Sign out",
    "hosted Account menu has no workspace, Settings, Security or Billing shortcuts",
  );
  assert(!fetches.includes("/api/account/workspaces"), "opening Account does not load the workspace directory");
  React.act(() => root.unmount());
  host.remove();
  console.log("accountMenuWorkspaces checks passed");
}

declare const process: { exit: (code?: number) => void };
main().then(
  () => process.exit(0),
  (e) => {
    console.error(e);
    process.exit(1);
  },
);
