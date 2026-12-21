import { ApiError } from "../../../lib/api";
import { workspaceApps, type CapabilityQuote } from "../workspaceApps";
import { SLOT_VERBS, originalDownloadArgs, parseRunSlotReceipt, RUN_REQUEST_ID, type ActionRefusal, type ActionResult, type SlotVerb } from "./screenProtocol";
import type { Planner, SlotPlan } from "./screenSlot";
import { isObject, plainRefusal, randomRequest, refuse, type ActionContext } from "./screenActionCore";
import { planConfirmPublish, planConsentAllow, planDraftEffectChange } from "./screenActionPublishPlans";

const LABEL_MAX = 40;
const INPUT_MAX = 16;
const VALUE_MAX = 8192;
/** CAD-1365 — a native start whose reply or outcome cannot be confirmed is
 *  honestly uncertain, never a claim that nothing started. */
const UNCONFIRMED: ActionRefusal = { code: "unconfirmed", text: "Cadence could not confirm this run. Check the library before trying again." };
/** One native quote's terms, checked before any confirmation or start and
 *  copied to primitives (never the SDK's mutable object): schema 1 USD,
 *  safe-integer non-negative micros, units >= 1, unit*units == total, and a
 *  bounded non-empty price_revision. `null` refuses — no label, no start. */
function checkedQuote(quote: CapabilityQuote["quote"]): CapabilityQuote["quote"] | null {
  if (!isObject(quote)) return null;
  const q = quote as Record<string, unknown>;
  if (q.schema !== 1 || q.currency !== "USD") return null;
  const { unit_price_micros: unit, units, total_price_micros: total, price_revision: revision } = q;
  if (typeof unit !== "number" || !Number.isSafeInteger(unit) || unit < 0) return null;
  if (typeof units !== "number" || !Number.isSafeInteger(units) || units < 1) return null;
  if (typeof total !== "number" || !Number.isSafeInteger(total) || total < 0 || unit * units !== total) return null;
  if (typeof revision !== "string" || revision.length === 0 || revision.length > 128) return null;
  return { schema: 1, currency: "USD", unit_price_micros: unit, units, total_price_micros: total, price_revision: revision };
}
/** Integer micros to `$d.cc` (or more fractional digits if non-zero past cents) —
 *  quotient and 6-digit remainder, never floating-point rounding. */
const usdLabel = (micros: number): string => {
  const whole = Math.floor(micros / 1_000_000);
  const frac = String(micros % 1_000_000).padStart(6, "0");
  const trimmed = frac.replace(/0+$/, "");
  const dec = trimmed.length <= 2 ? frac.slice(0, 2) : trimmed;
  return `$${whole}.${dec}`;
};
/** `run.start`: validate against the installed workflow, fetch the quotes the
 *  daemon will compare with the run's frozen ones, and name the work with the
 *  workflow's own label plus the quoted USD total (host label only — no
 *  amount or quote object ever reaches the frame). A frame-supplied
 *  `request_id` is the immutable-intent replay key; unlisted fields —
 *  actor, scope, approval, quote, token, run selectors — refuse outright. */
async function planRunStart(ctx: ActionContext, args: Record<string, unknown>): Promise<SlotPlan | ActionRefusal> {
  const keys = Object.keys(args).sort().join();
  if (!["inputs,workflow", "inputs,request_id,workflow", "inputs,selected_post_id,source_receipt_id,workflow",
       "inputs,request_id,selected_post_id,source_receipt_id,workflow"].includes(keys) ||
      typeof args.workflow !== "string" || !isObject(args.inputs)) return { code: "bad_args", text: "That request is not valid." };
  // A present request_id must meet the native identifier grammar; absent
  // keeps the host-generated id. `null` is present, not absent.
  if ("request_id" in args && (typeof args.request_id !== "string" || !RUN_REQUEST_ID.test(args.request_id)))
    return { code: "bad_args", text: "That request is not valid." };
  const flow = ctx.installation.workflows?.find(value => value.name === args.workflow);
  if (!flow) return { code: "unknown_workflow", text: "That isn't available." };
  const declared = new Set(flow.inputs.map(input => input.name));
  const entries = Object.entries(args.inputs);
  if (entries.length > INPUT_MAX || entries.some(([key, value]) => !declared.has(key) || typeof value !== "string" || value.length > VALUE_MAX))
    return { code: "bad_args", text: "That request is not valid." };
  const inputs = Object.fromEntries(entries as [string, string][]);
  const source = "source_receipt_id" in args
    ? (typeof args.source_receipt_id === "string" && typeof args.selected_post_id === "string"
      && args.source_receipt_id.length <= 128 && args.selected_post_id.length <= 128
      ? { source_receipt_id: args.source_receipt_id, selected_post_id: args.selected_post_id } : null)
    : {};
  if (!source) return { code: "bad_args", text: "That request is not valid." };
  // Freeze the intent BEFORE the first quote await: workflow name, request
  // id, install/context, the label base and a copy of the slot list, so a
  // mutable installation/context mid-await cannot change what was planned.
  const workflow = flow.name;
  const labelBase = (flow.label ?? "").replace(/\s+/g, " ").trim().slice(0, LABEL_MAX) || "Start";
  const slots = [...(flow.capability_slots ?? [])];
  const request = "request_id" in args ? args.request_id as string : randomRequest();
  const installId = ctx.installId;
  const contextId = ctx.contextId;
  const expected: Record<string, CapabilityQuote["quote"]> = {};
  const models: string[] = [];
  let totalMicros = 0;
  try {
    for (const slot of slots) {
      const requestedModel = slot === "image" && typeof inputs.model === "string" ? inputs.model.trim() : "";
      const quoted = await workspaceApps.bindingQuote(installId, slot, contextId || undefined, undefined, requestedModel || undefined);
      const quote = checkedQuote(quoted.quote);
      // A malformed or unsafe quote number refuses the slot itself — no
      // confirmation is drawn and no start can ever be attempted.
      if (!quote) return { code: "bad_quote", text: "That isn't available right now. Try again." };
      expected[slot] = quote;
      const model = typeof quoted.model === "string" ? quoted.model.trim() : "";
      if (model.length > 0 && model.length <= 80 && !models.includes(model)) models.push(model);
      totalMicros += quote.total_price_micros;
      if (!Number.isSafeInteger(totalMicros)) return { code: "bad_quote", text: "That isn't available right now. Try again." };
    }
  } catch (error) { return plainRefusal(error); }
  const modelSuffix = models.length > 0 ? ` · ${models.join(", ")}` : "";
  const label = labelBase + (slots.length > 0 ? ` · ${usdLabel(totalMicros)}${modelSuffix}` : "");
  // The frozen closure carries workflow name, inputs copy, request id,
  // install/context and the primitive quoted terms. The daemon's CAS on
  // expected_quotes refuses changed intent; the host never resubmits.
  return { label, run: async (): Promise<ActionResult> => {
    let run: unknown;
    try {
      run = await workspaceApps.startRun({ install_id: installId, workflow, inputs, request_id: request,
        expected_quotes: expected, ...(contextId ? { context_id: contextId } : {}), ...source });
    } catch {
      // The start call's outcome is ambiguous — it may have landed.
      return { ok: false, refusal: UNCONFIRMED };
    }
    // A non-object reply (null, primitive) cannot confirm a started run.
    if (!isObject(run)) return { ok: false, refusal: UNCONFIRMED };
    // Only id/state cross, pinned to the request id this tap planned; the
    // closed runtime check makes a malformed reply uncertain, never a claim.
    const receipt = parseRunSlotReceipt({ run_id: run.id, request_id: request, state: run.state });
    if (!receipt) return { ok: false, refusal: UNCONFIRMED };
    ctx.onChanged();
    return { ok: true, data: receipt };
  } };
}

/** CAD-1365 — the original download slot. The host label is static; the run
 *  captures install/context and the action token before its one await, then
 *  creates a Blob and a parent-owned link only while the slot is still current. */
const ORIGINAL_EXT: Record<string, string> = { "image/png": "png", "image/jpeg": "jpg", "image/webp": "webp" };
async function planOriginalDownload(get: () => ActionContext, args: Record<string, unknown>, ui?: { actionToken?: string; isCurrent?: () => boolean }): Promise<SlotPlan | ActionRefusal> {
  const checked = originalDownloadArgs(args);
  const actionToken = ui?.actionToken;
  if (!checked || typeof actionToken !== "string" || actionToken.length === 0 || actionToken.length > 256)
    return { code: "bad_args", text: "That request is not valid." };
  const assetId = checked.asset_id as string;
  const { installId, contextId, installation } = get();
  const digest = installation.digest;
  return { label: "Download original", run: async (isCurrent?: () => boolean): Promise<ActionResult> => {
    const current = () => (isCurrent ? isCurrent() : true) && (ui?.isCurrent ? ui.isCurrent() : true) &&
      get().installId === installId && get().contextId === contextId && get().installation.digest === digest;
    let image: { bytes: ArrayBuffer; mime: string };
    try {
      image = await workspaceApps.originalMedia({ action_token: actionToken, asset_id: assetId });
    } catch (error) {
      // A checked HTTP refusal is a refusal; a lost or aborted request is uncertain, never a claim.
      if (error instanceof ApiError) return { ok: false, refusal: plainRefusal(error) };
      return { ok: false, refusal: { code: "unconfirmed", text: "Cadence could not confirm this download. Check your downloads before trying again." } };
    }
    const ext = ORIGINAL_EXT[image.mime];
    if (!ext) return refuse("failed", "That didn't work. Nothing was started.");
    if (!current()) return refuse("stale", "That changed somewhere else. Reload and try again.");
    const url = URL.createObjectURL(new Blob([image.bytes], { type: image.mime }));
    try {
      const link = document.createElement("a");
      link.href = url;
      link.download = `${assetId}.${ext}`;
      document.body.appendChild(link);
      try { link.click(); } finally { link.remove(); }
    } finally {
      // Revoke after the browser has had its tick to start the download.
      setTimeout(() => URL.revokeObjectURL(url), 0);
    }
    return { ok: true, data: {} };
  } };
}

const DRAFT_ALIAS = "social.draft";

/** SOC-32: choose one local JPEG/PNG through a host-owned file control. The
 *  picker is opened synchronously from the host slot's tap; the bytes go to
 *  the board's multipart route, never through the screen port. The frame
 *  receives only the durable asset receipt and a host-minted preview ref. */
function chooseImageFile(): Promise<File | null> {
  return new Promise(resolve => {
    const input = document.createElement("input");
    input.type = "file";
    input.accept = "image/jpeg,image/png";
    input.style.position = "fixed";
    input.style.left = "-10000px";
    input.style.top = "0";
    let settled = false;
    const finish = (file: File | null) => {
      if (settled) return;
      settled = true;
      input.remove();
      resolve(file);
    };
    input.addEventListener("change", () => finish(input.files?.[0] ?? null), { once: true });
    input.addEventListener("cancel", () => finish(null), { once: true });
    // Browsers without the `cancel` event still fire window focus when the
    // dialog closes; a file selection has already populated `files` by then.
    window.addEventListener("focus", () => { setTimeout(() => { if (!input.files?.length) finish(null); }, 0); }, { once: true });
    document.body.appendChild(input);
    input.click();
  });
}

async function planImagePick(_args: Record<string, unknown>, ui?: { actionToken?: string; allowAssetRef?: (ref: string) => void }): Promise<SlotPlan | ActionRefusal> {
  const actionToken = ui?.actionToken;
  if (typeof actionToken !== "string" || !/^[a-f0-9]{64}$/.test(actionToken) || !ui?.allowAssetRef)
    return { code: "unavailable", text: "That photo control is unavailable." };
  const allowAssetRef = ui.allowAssetRef;
  return { label: "Choose image", run: async (): Promise<ActionResult> => {
    const file = await chooseImageFile();
    if (!file) return refuse("cancelled", "Cancelled. Nothing was uploaded.");
    if (!["image/jpeg", "image/png"].includes(file.type)) return refuse("image_type", "Use a JPEG or PNG photo.");
    if (file.size > 2 * 1024 * 1024 + 64 * 1024) return refuse("image_too_large", "That photo is too large. Use one under 2 MB.");
    let uploaded: { asset_id: string; mime: string; width: number; height: number; size_bytes: number; digest: string };
    try {
      uploaded = await workspaceApps.uploadSocialImage({ action_token: actionToken, alias: DRAFT_ALIAS, file });
    } catch (error) { return { ok: false, refusal: plainRefusal(error) }; }
    const image_ref = `upload-image:${uploaded.asset_id}:${DRAFT_ALIAS}`;
    allowAssetRef(image_ref);
    return { ok: true, data: { ...uploaded, image_ref } };
  } };
}

/** The spend/publish verbs. The set is closed in `screenProtocol`. */
export function makePlanner(get: () => ActionContext): Planner {
  return (verb: SlotVerb, args, ui) => {
    if (!(SLOT_VERBS as readonly string[]).includes(verb)) return Promise.resolve({ code: "forbidden", text: "This operation requires the records service." });
    const table: Record<(typeof SLOT_VERBS)[number], () => Promise<SlotPlan | ActionRefusal>> = {
      "run.start": () => planRunStart(get(), args),
      "publish.draft.confirm": () => planConfirmPublish(get(), args, ui?.actionToken),
      "publish.draft.schedule": () => planDraftEffectChange(get(), "publish.draft.schedule", args, ui?.actionToken),
      "publish.consent.allow": () => planConsentAllow(get(), args),
      "media.original.download": () => planOriginalDownload(get, args, ui),
      "social.image.pick": () => planImagePick(args, ui),
    };
    return table[verb as (typeof SLOT_VERBS)[number]]();
  };
}
