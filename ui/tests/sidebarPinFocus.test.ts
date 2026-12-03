export {};
import type * as ProjectPinModule from "../src/features/projects/ProjectPin";
import type * as SidebarPrefsModule from "../src/features/app-shell/sidebarPrefs";
/** A pin action updates the shortcuts without moving focus away from its project menu. */
declare function require(name: string): any;

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(why);
}

async function main() {
const { Window } = require("happy-dom");
const win = new Window({ url: "http://localhost/" });
for (const name of ["window", "document", "Node", "Element", "HTMLElement", "HTMLButtonElement", "SVGElement", "navigator", "MutationObserver", "Event", "MouseEvent", "KeyboardEvent", "location", "history", "localStorage", "CSS"])
  Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true, writable: true });
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
const loader = require("module"), originalRequire = loader.prototype.require;
loader.prototype.require = function (this: unknown, id: string) {
  if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
  if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
  return originalRequire.apply(this, arguments);
};
const React = require("react") as typeof import("react");
const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
const { LocaleProvider, useLocale } = require("../src/lib/locale") as typeof import("../src/lib/locale");
const { ProjectList } = require("../src/ui/NavList") as typeof import("../src/ui/NavList");
const { ProjectPinMenu } = require("../src/features/projects/ProjectPin") as typeof ProjectPinModule;
const { noteProjectVisit } = require("../src/features/app-shell/sidebarPrefs") as typeof SidebarPrefsModule;
const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof import("../screen-ui/src/navigation");
const { hostNavigation } = require("../src/ui/hostNavigation") as typeof import("../src/ui/hostNavigation");

const projects = ["alpha", "beta", "gamma"].map((key) => ({ key }));
function SwitchLanguage() {
  const { setPreference } = useLocale();
  return React.createElement("button", { onClick: () => void setPreference("user", "zh-TW") }, "Switch language");
}

win.localStorage.clear();
const host = document.createElement("div");
document.body.append(host);
const root = createRoot(host);
await React.act(async () => {
  noteProjectVisit("gamma");
  root.render(React.createElement(LocaleProvider, null, React.createElement(NavigationProvider, { adapter: hostNavigation, children:
    React.createElement(React.Fragment, null,
      React.createElement(SwitchLanguage),
      React.createElement(ProjectPinMenu, { projectKey: "gamma", name: "Gamma" }),
      React.createElement(ProjectList, { project: "beta", projectHref: (key) => `/p/${key}`, projects })) })));
});

const trigger = host.querySelector<HTMLButtonElement>('button[aria-label="Actions for Gamma"]')!;
const shortcutNames = () => Array.from(host.querySelectorAll("a"), (a) => a.getAttribute("aria-label") ?? a.textContent);
const choose = async (label: string) => {
  trigger.focus();
  await React.act(async () => { trigger.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true })); });
  const item = host.querySelector<HTMLButtonElement>('button[role="menuitem"]');
  assert(item?.textContent === label && document.activeElement === item, `the keyboard reaches ${label}`);
  await React.act(async () => { item!.click(); });
  assert(document.activeElement === trigger, "the project action returns focus to its trigger");
};
await choose("Pin to sidebar");
assert(shortcutNames().join(",") === "gamma (Pinned),beta", "pin moves the visited project ahead of the active recent project, without a duplicate");
await choose("Unpin from sidebar");
assert(shortcutNames().join(",") === "beta,gamma", "unpin moves the project back to recent visits");

const language = Array.from(host.querySelectorAll("button")).find((item) => item.textContent === "Switch language")!;
await React.act(async () => { language.click(); });
await choose("釘選至側邊欄");
await choose("取消側邊欄釘選");

await React.act(async () => { root.unmount(); });
console.log("sidebar pin focus checks passed");
}
void main();
