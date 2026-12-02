declare function require(name: string): unknown;
export {};
function ok(value: unknown, why: string): asserts value {
  if (!value) throw new Error(why);
}

async function main() {
  const { Window } = require("happy-dom") as {
    Window: new (options: { url: string }) => Record<string, unknown>;
  };
  const win = new Window({ url: "http://localhost/" });
  for (const name of ["window", "document", "Node", "Element", "HTMLElement", "HTMLInputElement", "SVGElement", "Event", "navigator"])
    Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true, writable: true });
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

  class FakeApiError extends Error {
    status: number;
    code: string;
    constructor(status: number, code: string, message: string) {
      super(message);
      this.status = status;
      this.code = code;
    }
  }

  let failNextSelect = false;
  const calls: Array<{ id: string; body: { site_url: string } }> = [];
  const clearCalls: string[] = [];
  const fakeApi = {
    protectedEntry: async () => ({
      configured: false,
      protected: false,
      origin: null,
      board_origin: "http://localhost",
    }),
    connectionSites: async () => ({
      sites: [
        { site_url: "sc-domain:example.test", permission_level: "siteOwner" },
        { site_url: "https://www.example.test/", permission_level: "siteFullUser" },
        { site_url: "https://legacy.example.test/", permission_level: "siteRestrictedUser" },
        { site_url: "https://unverified.example.test/", permission_level: "siteUnverifiedUser" },
        { site_url: "sc-domain:extra.example.test", permission_level: "siteOwner" },
      ],
      selected: null,
    }),
    connectionSelectSite: async (id: string, body: { site_url: string }) => {
      calls.push({ id, body });
      if (failNextSelect) {
        failNextSelect = false;
        throw new FakeApiError(500, "internal_error", "Transient save failure");
      }
      const perm = body.site_url.includes("legacy") ? "siteRestrictedUser" : "siteFullUser";
      return { site: { site_url: body.site_url, permission_level: perm } };
    },
    connectionClearSite: async (id: string) => {
      clearCalls.push(id);
      return { site: null };
    },
  };

  const loader = require("module") as {
    prototype: { require: (id: string) => unknown };
  };
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id.endsWith("/lib/api")) return { api: fakeApi, ApiError: FakeApiError };
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.call(this, id);
  };

  const React = require("react") as typeof import("react");
  const { act } = require("react") as typeof import("react");
  const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
  const { ConnectionDetail, ConnectionsGroupedList } = require("../src/features/settings/Connections") as {
    ConnectionDetail: React.ComponentType<Record<string, unknown>>;
    ConnectionsGroupedList: React.ComponentType<Record<string, unknown>>;
  };

  const mount = document.createElement("div");
  document.body.appendChild(mount);
  const root = createRoot(mount);
  const flush = async () => {
    await act(async () => {});
    await act(async () => {});
  };

  const row = {
    id: "con_synthetic",
    provider: "google_search_console",
    account: "owner@example.test",
    kind: "enrolled",
    revision: 3,
    registration_digest: null,
    scopes: ["webmasters.readonly"],
    read: { slug: "search_console_report", qualified: true, pinned: true, projected: true },
    status: {
      adapter_registered: true,
      descriptor_available: false,
      custody_available: true,
      manifest_status: "missing",
      reviewed_pin: null,
      reported_pin: null,
      execution_authority: true,
      network_checked: false,
    },
  };

  let changedCalls = 0;
  const changedCount = () => changedCalls;
  await act(async () => {
    root.render(
      React.createElement(
        React.Fragment,
        null,
        React.createElement(ConnectionsGroupedList, {
          rows: [
            {
              ...row,
              hosted: {
                label: "Search Console",
                visibility: "shared",
                connected_by_you: true,
                connected_at: 1,
                last_used_at: null,
                can_change_visibility: true,
                tools: [],
                default_target: "sc-domain:example.test",
              },
            },
          ],
          groups: [{ provider: "google_search_console", label: "Search Console" }],
          onOpen: () => {},
        }),
        React.createElement(ConnectionDetail, {
          row,
          provider: null,
          capabilities: null,
          canWrite: true,
          hostedBoard: true,
          onChanged: () => {
            changedCalls += 1;
          },
          onRevoked: () => {},
        }),
      ),
    );
  });
  await flush();

  const text = () => mount.textContent ?? "";
  const defaultChip = mount.querySelector('[data-default-target="sc-domain:example.test"]');
  ok(defaultChip?.textContent?.includes("sc-domain:example.test"), "list row shows default property chip");
  ok(text().includes("Search Console property"), "property section renders");
  ok(text().includes("sc-domain:example.test"), "exact property identifier renders");
  ok(text().includes("search_console_report"), "qualified read names its capability");
  const radios = Array.from(mount.querySelectorAll('input[type="radio"]')) as HTMLInputElement[];
  ok(radios.length === 5, `five property radios render: ${radios.length}`);
  ok(!radios[2]!.disabled, "a restricted property can be set as default");
  ok(radios[3]!.disabled, "an unverified property cannot be selected");
  const filterInput = mount.querySelector('input[type="search"]') as HTMLInputElement | null;
  ok(filterInput, "property filter renders when > 4 properties exist");

  const setInputValue = (el: HTMLInputElement, value: string) => {
    const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
    desc?.set?.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  };
  await act(async () => {
    setInputValue(filterInput!, "zzz-no-match");
  });
  ok(text().includes("No matching properties."), "empty filter message renders");
  ok(mount.querySelectorAll('input[type="radio"]').length === 0, "no radios shown when filter matches none");

  await act(async () => {
    setInputValue(filterInput!, "legacy");
  });
  const filteredRadios = Array.from(mount.querySelectorAll('input[type="radio"]')) as HTMLInputElement[];
  ok(filteredRadios.length === 1 && filteredRadios[0]!.value === "https://legacy.example.test/", "filter narrows to restricted property");
  ok(text().includes("Showing 1 of 5"), "filtered count renders");

  failNextSelect = true;
  await act(async () => {
    filteredRadios[0]!.click();
  });
  const setErrBtn = Array.from(mount.querySelectorAll("button")).find((button) =>
    button.textContent?.includes("Set default"),
  ) as HTMLButtonElement | undefined;
  ok(setErrBtn && !setErrBtn.disabled, "Set default enabled for restricted property");
  await act(async () => {
    setErrBtn!.click();
  });
  await flush();
  ok(text().includes("Transient save failure"), "mutation error alert renders");
  ok(mount.querySelectorAll('input[type="radio"]').length === 1, "mutation error keeps radio list visible");

  await act(async () => {
    setInputValue(filterInput!, "");
  });
  const restoredRadios = Array.from(mount.querySelectorAll('input[type="radio"]')) as HTMLInputElement[];
  ok(restoredRadios.length === 5, "clearing filter restores all five radios");
  await act(async () => {
    restoredRadios[2]!.click();
  });
  const setDefault = Array.from(mount.querySelectorAll("button")).find((button) =>
    button.textContent?.includes("Set default"),
  ) as HTMLButtonElement | undefined;
  ok(setDefault && !setDefault.disabled, "choosing restricted property enables Set default");
  await act(async () => {
    setDefault!.click();
  });
  await flush();

  ok(calls.length === 2, `two selection requests (1 failed + 1 ok): ${calls.length}`);
  ok(calls[1]!.id === "con_synthetic", "selection targets the connection");
  ok(calls[1]!.body.site_url === "https://legacy.example.test/", "selection sends the restricted property");
  ok(changedCount() === 1, "onChanged fires after saving default");
  ok(text().includes("Default updated. Search Console reports without site_url now use https://legacy.example.test/."), "success is explicit");
  ok(text().includes("Used when site_url is omitted"), "default line updates");

  const clearBtn = Array.from(mount.querySelectorAll("button")).find((button) =>
    button.textContent?.includes("Clear default"),
  ) as HTMLButtonElement | undefined;
  ok(clearBtn, "Clear default button renders when a default is set");
  await act(async () => {
    clearBtn!.click();
  });
  await flush();
  ok(clearCalls.length === 1 && clearCalls[0] === "con_synthetic", "Clear default calls DELETE endpoint");
  ok(changedCount() === 2, "onChanged fires after clearing default");
  ok(text().includes("No default property"), "default cleared in UI");

  await act(async () => {
    const firstRadio = mount.querySelector('input[type="radio"]') as HTMLInputElement | null;
    firstRadio!.click();
  });
  const cancelBtn = Array.from(mount.querySelectorAll("button")).find(
    (button) => button.textContent?.trim() === "Cancel",
  ) as HTMLButtonElement | undefined;
  ok(cancelBtn !== undefined, "dirty Search Console save bar renders Cancel");
  await act(async () => {
    cancelBtn!.click();
  });
  ok(
    !Array.from(mount.querySelectorAll("button")).some((button) =>
      button.textContent?.includes("Set default"),
    ),
    "Cancel hides dirty Search Console save bar",
  );

  await act(async () => {
    root.unmount();
  });
  console.log("Search Console property checks passed");
}

main().catch((e) => {
  setTimeout(() => {
    throw e;
  });
});
