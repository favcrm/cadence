import { workspaceApps, type PublishDestination } from "../workspaceApps";
import { accountLabel, bindingToUse, destinationBindings, isPublishToolkit, sendSlot, type PublishToolkit } from "../socialConnect";
import { TOOL_ALIAS, type ActionRefusal, type ActionResult, type CallVerb } from "./screenProtocol";
import type { SlotPlan } from "./screenSlot";
import { CONSENT_DESTINATION, exact, plainRefusal, randomRequest, readConsent, type ActionContext } from "./screenActionCore";

/** The `destination_id` (and optional `toolkit`) a destination verb names, or null when malformed. */
function namedDestination(args: Record<string, unknown>): { id: string; toolkit?: string } | null {
  if (exact(args, ["destination_id"]) && typeof args.destination_id === "string") return { id: args.destination_id };
  if (exact(args, ["destination_id", "toolkit"]) && typeof args.destination_id === "string" && isPublishToolkit(args.toolkit))
    return { id: args.destination_id, toolkit: args.toolkit };
  return null;
}

/** One listed account for a named destination: exactly one row must match. */
function listedDestination(rows: PublishDestination[], named: { id: string; toolkit?: string }): PublishDestination | null {
  const found = rows.filter(value => value.destination_id === named.id && (named.toolkit === undefined || value.toolkit === named.toolkit));
  return found.length === 1 ? found[0] : null;
}

/** `publish.destination.use`: add (or update) the install's publication binding for one of the
 *  company's accounts; another destination's binding is left as it is (CAD-1939). The account
 *  comes from the company's list, never from the frame. */
export async function planUseDestination(ctx: ActionContext, args: Record<string, unknown>): Promise<SlotPlan | ActionRefusal> {
  const named = namedDestination(args);
  if (!named) return { code: "bad_args", text: "That request is not valid." };
  const slot = sendSlot(ctx.installation);
  if (!slot) return { code: "unknown_slot", text: "That isn't available." };
  const destination = named.id;
  try {
    const listed = await workspaceApps.destinations(ctx.installId);
    const chosen = listedDestination(listed.destinations, named);
    if (!chosen) return { code: "unknown_destination", text: "That account isn't connected." };
    const contextId = ctx.contextId;
    const binding = bindingToUse(await workspaceApps.bindings(ctx.installId, contextId || undefined), slot, contextId || null,
      ctx.installation.digest, destination, chosen.toolkit);
    const request = randomRequest();
    return { label: `Use ${accountLabel(chosen.label || destination)} for publishing`, run: async (): Promise<ActionResult> => {
      try {
        await workspaceApps.useDestination(ctx.installId, { destination_id: destination, toolkit: chosen.toolkit,
          ...(contextId ? { context_id: contextId } : {}),
          ...(binding ? { expected_revision: binding.revision } : { request_id: request }) });
        ctx.onChanged();
        return { ok: true, data: {} };
      } catch (error) { return { ok: false, refusal: plainRefusal(error) }; }
    } };
  } catch (error) { return plainRefusal(error); }
}

export async function planSavePublishSettings(ctx: ActionContext, args: Record<string, unknown>): Promise<SlotPlan | ActionRefusal> {
  if (!exact(args, ["destination_id", "timezone"]) || typeof args.destination_id !== "string" ||
      typeof args.timezone !== "string" || args.timezone.length === 0 || args.timezone.length > 64)
    return { code: "bad_args", text: "That request is not valid." };
  try { new Intl.DateTimeFormat("en", { timeZone: args.timezone }); }
  catch { return { code: "bad_timezone", text: "Choose a valid time zone." }; }
  const slot = sendSlot(ctx.installation);
  if (!slot) return { code: "unknown_slot", text: "That isn't available." };
  try {
    const listed = await workspaceApps.destinations(ctx.installId);
    const chosen = listedDestination(listed.destinations, { id: args.destination_id });
    if (!chosen || listed.unavailable) return { code: "unknown_destination", text: "That publishing account isn't available." };
    const binding = bindingToUse(await workspaceApps.bindings(ctx.installId, ctx.contextId || undefined), slot,
      ctx.contextId || null, ctx.installation.digest, chosen.destination_id, chosen.toolkit);
    const body = { destination_id: chosen.destination_id, toolkit: chosen.toolkit, timezone: args.timezone,
      ...(ctx.contextId ? { context_id: ctx.contextId } : {}),
      ...(binding ? { expected_revision: binding.revision } : { request_id: randomRequest() }) };
    return { label: `Save time zone · ${accountLabel(chosen.label || chosen.destination_id)} · ${args.timezone}`, run: async (): Promise<ActionResult> => {
      try {
        await workspaceApps.useDestination(ctx.installId, body);
        await ctx.onChanged();
        return { ok: true, data: {} };
      } catch (error) { return { ok: false, refusal: plainRefusal(error) }; }
    } };
  } catch (error) { return plainRefusal(error); }
}

/** `publish.destination.remove` (CAD-1939): retire one destination's binding for the active context
 *  at the revision the host read. The last destination is never removed here, so this cannot put the
 *  app back into preview mode (the same rule as the Settings panel). */
export async function planRemoveDestination(ctx: ActionContext, args: Record<string, unknown>): Promise<SlotPlan | ActionRefusal> {
  const named = namedDestination(args);
  if (!named) return { code: "bad_args", text: "That request is not valid." };
  const slot = sendSlot(ctx.installation);
  if (!slot) return { code: "unknown_slot", text: "That isn't available." };
  try {
    const bindings = await workspaceApps.bindings(ctx.installId, ctx.contextId || undefined);
    const live = destinationBindings(bindings, slot, ctx.contextId || null, ctx.installation.digest);
    const found = live.filter(value => value.config.publish?.destination_id === named.id && (named.toolkit === undefined || value.config.publish?.toolkit === named.toolkit));
    if (found.length !== 1) return { code: "unknown_destination", text: "This app doesn't publish to that account here." };
    if (live.length < 2) return { code: "last_destination", text: "Choose another account first — publishing needs at least one." };
    const binding = found[0];
    const label = accountLabel(binding.config.publish?.destination_label || named.id);
    return { label: `Stop publishing to ${label}`, run: async (): Promise<ActionResult> => {
      try {
        await workspaceApps.revokeBinding(ctx.installId, binding.id, binding.revision);
        await ctx.onChanged();
        return { ok: true, data: {} };
      } catch (error) { return { ok: false, refusal: plainRefusal(error) }; }
    } };
  } catch (error) { return plainRefusal(error); }
}

/** `publish.draft.confirm`: the human confirmed the frozen draft's publish in the app.
 *  The human's own authenticated action is the approval, so this sends the board's frozen effect
 *  directly — no operator card and no second approval round. */
export async function planConfirmPublish(ctx: ActionContext, args: Record<string, unknown>, actionToken?: string): Promise<SlotPlan | ActionRefusal> {
  if (typeof actionToken !== "string" || !/^[a-f0-9]{64}$/.test(actionToken)) return { code: "denied", text: "That draft action is unavailable." };
  if (!exact(args, ["alias", "effect_id"]) || typeof args.alias !== "string" || typeof args.effect_id !== "string" || !TOOL_ALIAS.test(args.alias))
    return { code: "bad_args", text: "That request is not valid." };
  return { label: "Publish now", run: async (): Promise<ActionResult> => {
    try {
      const sent = await workspaceApps.socialDraftAction("confirm", { action_token: actionToken, alias: args.alias as string, effect_id: args.effect_id as string });
      await ctx.onChanged();
      // The board answers 200 with the effect it settled; only a posted effect is success.
      const effect = (sent as { effect?: { state?: unknown } }).effect;
      const state = typeof effect?.state === "string" ? effect.state : "";
      if (state === "posted") return { ok: true, data: sent };
      if (state === "failed") return { ok: false, refusal: { code: "refused", text: "The account didn't take that post." } };
      return { ok: false, refusal: { code: "unconfirmed", text: "That isn't confirmed yet. Check before trying again." } };
    } catch (error) { return { ok: false, refusal: plainRefusal(error) }; }
  } };
}

const MAX_DRAFT_SCHEDULE_SECONDS = 366 * 24 * 60 * 60;

/** Schedule controls name a board draft effect and execute on the human's own action: the app's
 *  time picker already chose the time, so no second confirmation card is shown. */
export async function planDraftEffectChange(ctx: ActionContext, verb: CallVerb, args: Record<string, unknown>, actionToken?: string): Promise<SlotPlan | ActionRefusal> {
  if (typeof actionToken !== "string" || !/^[a-f0-9]{64}$/.test(actionToken)) return { code: "denied", text: "That draft action is unavailable." };
  const hasDue = verb !== "publish.draft.cancel";
  const expectedKeys = hasDue ? ["alias", "due_epoch", "effect_id"] : ["alias", "effect_id"];
  if (!exact(args, expectedKeys) || typeof args.alias !== "string" || !TOOL_ALIAS.test(args.alias) ||
      typeof args.effect_id !== "string" || !/^[A-Za-z0-9_-]{1,128}$/.test(args.effect_id) ||
      (hasDue && (!Number.isSafeInteger(args.due_epoch) || (args.due_epoch as number) <= 0)))
    return { code: "bad_args", text: "That request is not valid." };
  const dueEpoch = hasDue ? args.due_epoch as number : undefined;
  const now = Math.floor(Date.now() / 1000);
  if (dueEpoch !== undefined && (dueEpoch <= now || dueEpoch > now + MAX_DRAFT_SCHEDULE_SECONDS))
    return { code: "bad_due_epoch", text: "Choose a future time within 366 days." };
  const operation = verb === "publish.draft.schedule" ? "schedule" : verb === "publish.draft.reschedule" ? "reschedule" : "cancel";
  const label = verb === "publish.draft.schedule" ? "Schedule post" : verb === "publish.draft.reschedule" ? "Reschedule post" : "Cancel scheduled post";
  return { label, run: async (): Promise<ActionResult> => {
    try {
      const changed = await workspaceApps.socialDraftAction(operation, { action_token: actionToken, alias: args.alias as string, effect_id: args.effect_id as string, ...(dueEpoch !== undefined ? { due_epoch: dueEpoch } : {}) });
      await ctx.onChanged();
      return { ok: true, data: changed };
    } catch (error) { return { ok: false, refusal: plainRefusal(error) }; }
  } };
}

const CONSENT_TOOLKIT: Record<PublishToolkit, string> = { instagram: "Instagram", facebook: "Facebook Page" };

/** `publish.consent.allow`: the owner's per-account publishing consent. The frame names one
 *  destination; the host re-reads the current tenant list and requires exactly one match, so a
 *  stale, forged or ambiguous id cannot pick another account. Every word on the card — the
 *  account, what it may receive, billing and revocation — comes from the host and the verified
 *  server read, never from the frame, and the write runs only from a tap on that host-drawn
 *  card. A not-ready account is refused before any card. Success is the authoritative read after
 *  the write, never the write's own answer; the reply then carries no receipt and the app
 *  re-reads the status. */
export async function planConsentAllow(ctx: ActionContext, args: Record<string, unknown>): Promise<SlotPlan | ActionRefusal> {
  const toolkit = args.toolkit;
  const destination = args.destination_id;
  if (!exact(args, ["destination_id", "toolkit"]) || typeof destination !== "string" ||
      !CONSENT_DESTINATION.test(destination) || !isPublishToolkit(toolkit))
    return { code: "bad_args", text: "That request is not valid." };
  const status = await readConsent(ctx.installId);
  if (!status.available)
    return { code: "unavailable", text: "Publishing consent can't be given here yet. Open the account's settings on AgenticOS." };
  if (status.not_ready.includes(destination))
    return { code: "not_ready", text: "That account is still connecting. Try again once it is ready." };
  // The account must have exactly one authoritative status row for this destination AND toolkit.
  // An available answer that does not attest this account is incomplete authority, never eligible.
  if (status.consents.filter(row => row.destination_id === destination && row.toolkit === toolkit).length !== 1)
    return { code: "unavailable", text: "Couldn't confirm this account's consent status. Try again." };
  let listed: { unavailable: boolean; destinations: { destination_id: string; label: string; toolkit: string }[] };
  try { listed = await workspaceApps.destinations(ctx.installId); }
  catch { return { code: "unavailable", text: "Couldn't check your accounts right now. Try again." }; }
  const matched = listed.destinations.filter(row => row.destination_id === destination && row.toolkit === toolkit);
  if (listed.unavailable || matched.length !== 1)
    return { code: "not_found", text: "That account is no longer connected. Check the accounts and try again." };
  const account = accountLabel(matched[0].label || destination);
  const say = ctx.say ?? ((english: string) => english);
  return {
    label: say("Authorize this account"),
    card: {
      title: say("Authorize linked-device publishing to {account}?").replace("{account}", () => account),
      target: `${account} · ${say(CONSENT_TOOLKIT[toolkit])}`,
      caption: "",
      image: null,
      disclosure: [
        say("Standing authorization for linked-device publishing to the named account. Withdraw it any time in AgenticOS."),
        say("Separately approved hosted posts still send without it. Each send uses your AgenticOS balance."),
      ].join("\n"),
    },
    run: async (): Promise<ActionResult> => {
      try {
        await workspaceApps.consentAllow(ctx.installId, { destination_id: destination });
      } catch (error) { return { ok: false, refusal: plainRefusal(error) }; }
      // A 2xx from the write is not the fact. The status read decides.
      const after = await readConsent(ctx.installId);
      const granted = after.available && after.consents.some(row =>
        row.destination_id === destination && row.toolkit === toolkit && row.state === "allowed");
      return granted
        ? { ok: true, data: {} }
        : { ok: false, refusal: { code: "unconfirmed", text: "Cadence couldn't confirm that consent. Check the account before trying again." } };
    },
  };
}
