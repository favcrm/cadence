import { Window } from "happy-dom";
import React from "react";
import { createRoot } from "react-dom/client";
import CustomerSharing from "../src/features/workspace-apps/screen/CustomerSharing";
import { LocaleProvider } from "../src/lib/locale";

const win = new Window({ url: "http://localhost/" });
for (const name of ["window", "document", "Node", "Element", "HTMLElement", "SVGElement", "Event", "MouseEvent", "KeyboardEvent", "MutationObserver", "sessionStorage"]) {
  Object.defineProperty(globalThis, name, { value: name === "window" ? win : Reflect.get(win, name), configurable: true, writable: true });
}
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
Object.defineProperty(globalThis, "requestAnimationFrame", { value: (callback: FrameRequestCallback) => setTimeout(callback, 0), configurable: true });

function assert(value: unknown, message: string): asserts value { if (!value) throw new Error(message); }
const digest = `sha256:${"c".repeat(64)}`;
const policyId = "a".repeat(32);
const customer = "b".repeat(32);
const record = { id: customer, display_name: "Acme" };
const policy = { id: policyId, revision: 1, visibility: "private" };
let bindingRevision = 1;
let stale = false;
let mismatchedGrant = false;
const prepares: { target: { kind: string; id: string }; permission: string }[] = [];
const confirmations: { confirmed: boolean }[] = [];

globalThis.fetch = async (input, init) => {
  const url = String(input);
  const body = init?.body ? JSON.parse(String(init.body)) : {};
  let result: unknown;
  if (url === "/api/team/members") result = { members: [{ userId: "user-1", name: "Alice", role: "member", joinedAt: "today" }] };
  else if (url === "/api/app-installations/install-1/agent") result = {
    install_id: "install-1", digest, revision: bindingRevision, stale,
    agent: stale ? null : { profile_id: "profile-1", profile_revision: 1, profile: { id: "profile-1", name: "Agent One", revision: 1, status: "active" } },
  };
  else if (url.endsWith("/inspect")) result = { record, policy, grants: [], next_cursor: null };
  else if (url.endsWith("/grant-prepare")) {
    prepares.push(body);
    result = { confirmation_token: "d".repeat(64), record, policy, grant: { kind: "agent", subject_id: mismatchedGrant ? "app-profile/other" : "app-profile/profile-1", permission: "read" } };
  } else if (url.endsWith("/grant-confirm")) {
    confirmations.push(body);
    result = { policy: { id: policyId, revision: 2 } };
  } else throw new Error(`Unexpected request ${url}`);
  return new Response(JSON.stringify(result), { headers: { "Content-Type": "application/json" } });
};

async function main() {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const flush = () => React.act(async () => { await new Promise<void>(resolve => setTimeout(resolve, 0)); });
  const button = (label: string) => Array.from(host.querySelectorAll("button")).find(item => item.textContent?.trim() === label);
  const escape = async () => {
    const dialog = host.querySelector("dialog[open]");
    assert(dialog, "an open dialog receives the browser's Escape cancel event");
    // happy-dom does not synthesize the native dialog cancel event from keydown.
    await React.act(async () => dialog.dispatchEvent(new Event("cancel", { cancelable: true })));
    await flush();
  };
  const click = async (label: string) => { const item = button(label); assert(item, `missing ${label}`); await React.act(async () => item.click()); await flush(); };
  const open = async () => {
    await React.act(async () => root.render(<LocaleProvider><CustomerSharing actionToken="token" recordId={customer} installId="install-1" installedDigest={digest} /></LocaleProvider>));
    button("Customer sharing")?.focus();
    await click("Customer sharing");
    assert(document.activeElement === host.querySelector("dialog[open]"), "opening the dialog moves focus inside");
    await click("Add or edit access");
    const type = Array.from(host.querySelectorAll("select")).find(item => Array.from(item.options).some(option => option.value === "agent"));
    assert(type, "recipient type is offered");
    await React.act(async () => { type.value = "agent"; type.dispatchEvent(new Event("change", { bubbles: true })); });
    await flush();
  };
  await open();
  assert(host.textContent?.includes("Agent One"), "current selected app agent is shown");
  assert(host.querySelector<HTMLSelectElement>('select[id$="-permission"]')?.value === "read", "view is the default permission");
  await click("Review change");
  assert(prepares.length === 1 && JSON.stringify(prepares[0].target) === JSON.stringify({ kind: "agent", id: "app-profile/profile-1" }) && prepares[0].permission === "read", "prepare uses explicit selected profile and view permission");
  assert(host.textContent?.includes("Review access change"), "canonical grant is presented for review");
  assert(document.activeElement === button("Cancel"), "review focuses the non-mutating decision first");
  await escape();
  assert(confirmations.length === 1 && confirmations[0].confirmed === false, "Escape cancels and never applies the prepared change");
  assert(document.activeElement === button("Review change"), "cancelling returns focus to the review trigger");
  await click("Review change");
  await click("Confirm access change");
  assert(Number(confirmations.length) === 2 && confirmations[1].confirmed === true, "confirmation uses the ordinary confirmation flow");
  await escape();
  assert(!host.querySelector("dialog") && document.activeElement === button("Customer sharing"), "Escape closes sharing and restores opener focus");
  await React.act(async () => root.unmount());

  const second = createRoot(host);
  stale = true;
  await React.act(async () => second.render(<LocaleProvider><CustomerSharing actionToken="token" recordId={customer} installId="install-1" installedDigest={digest} /></LocaleProvider>));
  await click("Customer sharing"); await click("Add or edit access");
  const type = Array.from(host.querySelectorAll("select")).find(item => Array.from(item.options).some(option => option.value === "agent"));
  assert(type, "recipient selector exists");
  await React.act(async () => { type.value = "agent"; type.dispatchEvent(new Event("change", { bubbles: true })); });
  assert(host.textContent?.includes("No current app agent is available"), "stale selection refuses grant");
  assert(!button("Review change"), "stale selection cannot be reviewed");
  stale = false;
  await click("Reload");
  bindingRevision = 2;
  await click("Review change");
  assert(Number(prepares.length) === 2 && host.textContent?.includes("could not be verified"), "changed selection is refused before prepare");
  await click("Add or edit access");
  const typeAgain = Array.from(host.querySelectorAll("select")).find(item => Array.from(item.options).some(option => option.value === "agent"));
  assert(typeAgain, "recipient selector is restored");
  await React.act(async () => { typeAgain.value = "agent"; typeAgain.dispatchEvent(new Event("change", { bubbles: true })); });
  await flush();
  mismatchedGrant = true;
  await click("Review change");
  assert(Number(prepares.length) === 3 && !button("Confirm access change"), "mismatched canonical grant cannot be confirmed");
  await React.act(async () => second.unmount());
}
void main();
