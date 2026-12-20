import { ApiError } from "../../../lib/api";
import { sessionHeaders } from "../../../lib/sessionKey";
import { displayEpoch, displayPlanKey, invalidateDisplay, observeRead, purgeDisplayCache } from "./screenDisplayCache";
import {
  LINKED_MEDIA_MAX_BYTES,
  LINKED_MEDIA_MAX_IMAGE_BYTES,
  MEDIA_ARTIFACT_MAX_BYTES,
  MEDIA_ARTIFACT_REF,
  RECORD_CALL_VERBS,
  RECORD_SLOT_VERBS,
  validLinkedMediaId,
  validMediaArtifactRef,
  type ActionArgs,
  type ActionRefusal,
  type ActionResult,
  type RecordCallVerb,
  type RecordSlotVerb,
} from "./screenProtocol";
import type { MountReceipt } from "./screenLifecycle";
import type { RecordCard, SlotPlan } from "./screenSlot";

import {
  ATTACHMENT_ID_RE,
  LINKED_MEDIA_KINDS,
  SAFE_MEDIA_ARTIFACT_MIMES,
  SHA256_HEX_RE,
  classifyConnectionRefusal,
  classifyNonFatalForbidden,
  exact,
  formatMediaBytes,
  normalizedSafeMime,
  object,
  parseDispositionFileName,
  refusal,
  sanitized,
  serverErrorCheck,
  serverErrorCode,
  serverErrorText,
  sha256Hex,
  type HostCommand,
  type LinkedMediaKind,
  type LinkedStagedAttachment,
  type RecordHost,
  type WhatsAppMediaDownloadResult,
} from "./screenServiceHelpers";
import { downloadWorksExportArtifact, plainCard, worksExportInput } from "./screenServiceCards";

export {
  exact,
  formatMediaBytes,
  hostedConnectCommandUrl,
  object,
  SCREEN_READ_VERBS,
} from "./screenServiceHelpers";
export type {
  HostCommand,
  LinkedMediaKind,
  LinkedStagedAttachment,
  RecordHost,
  ScreenRefusalReason,
  WhatsAppMediaDownloadResult,
} from "./screenServiceHelpers";

const TOKEN = /^[a-f0-9]{64}$/;
const WRITES = new Set([
  "records.create", "records.update", "records.batch", "records.merge", "segments.save", "exclusions.save",
  "suppressions.add", "audience.prepare", "content.save", "content.clone", "proposals.apply",
  "proposals.discard", "sender-bindings.save", "whatsapp.broadcast.draft", "whatsapp.handoff.set",
  "whatsapp.draft.discard", "whatsapp.ai_rules.upsert", "whatsapp.ai_rules.delete", "whatsapp.ai_pause.set",
  "works.create", "works.patch", "works.trash", "works.restore",
  "works.request_review", "campaign-work.save", "sends.cancel",
  "mcp.write", "mcp.connect",
]);

/** One admitted mount; no caller-selected native route or RPC. */
export function recordServices(receipt: MountReceipt, domain: string, host: RecordHost) {
  const csv = new Map<string, { token: string; expires: number }>();
  let retired = false;
  let previewRevision = 0;
  let latestShow: { id: string; revision: number } | null = null;
  // Only the latest open can be consumed, by this same mounted frame. The
  // frame first checks its own selection (which need not be in the board URL).
  let crmRevision = 0;
  let crmOpen: { receipt: string; href: string; location: string; expires: number } | null = null;
  const staleCrmOpen = (): ActionResult => ({
    ok: false, refusal: { code: "navigation_cancelled", text: "Open Customer 360 again from the current conversation." },
  });
  function resetCrmOpen(): void { crmRevision += 1; crmOpen = null; }
  const current = () => !retired && host.current();
  const permitted = (op: string) => current() && receipt.host_contract === "screen-records.v1" && receipt.operations?.includes(op) && receipt.action_token;
  async function post(path: "call" | "slot-prepare" | "slot-confirm" | "status", body: ActionArgs, catalog = false, signal?: AbortSignal): Promise<unknown> {
    if (!current()) throw new ApiError("Mount retired", 403);
    const target = catalog
      ? `/api/app-screen-catalog/${path === "slot-prepare" ? "prepare" : path === "slot-confirm" ? "confirm" : path}`
      : `/api/app-screen-services/${path}`;
    const response = await fetch(target, {
      method: "POST", credentials: "same-origin", cache: "no-store",
      headers: { "Content-Type": "application/json", "X-Cadence-Board": "1", ...sessionHeaders() },
      body: JSON.stringify({ action_token: receipt.action_token, ...body }),
      signal,
    });
    if (!current()) throw new ApiError("Mount retired", 403);
    const text = await response.text();
    if (!current()) throw new ApiError("Mount retired", 403);
    if (new TextEncoder().encode(text).byteLength > 1048576) throw new ApiError("Reply exceeds budget", 502);
    let value: unknown;
    try { value = JSON.parse(text); } catch { throw new ApiError("Invalid service reply", 502); }
    if (!response.ok) {
      const code = serverErrorCode(value);
      const check = serverErrorCheck(value);
      throw new ApiError(
        serverErrorText(value) ?? "Service refused",
        response.status,
        code || check ? { ...(code ? { code } : {}), ...(check ? { check } : {}) } : undefined,
      );
    }
    return value;
  }
  function catalogArgs(args: ActionArgs): ActionArgs {
    if (!exact(args, ["slot", "request_id", "input"]) || typeof args.slot !== "string" ||
        typeof args.request_id !== "string" || !object(args.input))
      throw new ApiError("Invalid app tool request", 400);
    return { slot: args.slot, request_id: args.request_id, input: args.input };
  }
  function failed(error: unknown, operation?: RecordCallVerb | RecordSlotVerb): ActionRefusal {
    csv.clear();
    if (
      current() &&
      error instanceof ApiError &&
      classifyConnectionRefusal(error, operation) === null &&
      (error.status === 401 || (error.status === 403 && classifyNonFatalForbidden(error, operation) === null))
    ) {
      retired = true;
      resetCrmOpen();
      purgeDisplayCache();
      host.refused({ status: error.status, code: error.code ?? null });
    }
    return refusal(error, operation);
  }
  function deliver(raw: unknown, executeCommand = true): unknown {
    if (!current()) throw new ApiError("Mount retired", 403);
    if (object(raw) && raw.host_command !== undefined) {
      const c = raw.host_command;
      if (!object(c) || !exact(c, ["operation", "args", "conversation_id"]) || typeof c.operation !== "string" || !object(c.args) || (c.conversation_id !== undefined && c.conversation_id !== null && (typeof c.conversation_id !== "string" || !/^[A-Za-z0-9_-]{1,128}$/.test(c.conversation_id)))) throw new ApiError("Invalid host command", 502);
      if (c.operation === "crm.customer.open") throw new ApiError("Missing CRM navigation receipt", 502);
      if (executeCommand) host.command(c as unknown as HostCommand);
    }
    return sanitized(raw);
  }
  async function readMediaArtifact(args: ActionArgs, signal?: AbortSignal): Promise<ActionResult> {
    if (Object.keys(args).length !== 1 || !validMediaArtifactRef(args.media_ref)) {
      return { ok: false, refusal: { code: "validation_failed", text: "Invalid media reference." } };
    }
    const mediaRef = args.media_ref;
    const expectedHex = MEDIA_ARTIFACT_REF.exec(mediaRef)![2];
    if (signal?.aborted) {
      return { ok: false, refusal: { code: "cancelled", text: "Download was cancelled." } };
    }
    let response: Response;
    try {
      response = await fetch("/api/app-screen-services/media-artifact/download", {
        method: "POST",
        credentials: "same-origin",
        cache: "no-store",
        headers: { "Content-Type": "application/json", "X-Cadence-Board": "1", ...sessionHeaders() },
        body: JSON.stringify({ action_token: receipt.action_token, media_ref: mediaRef }),
        ...(signal ? { signal } : {}),
      });
    } catch {
      return {
        ok: false,
        refusal: signal?.aborted
          ? { code: "cancelled", text: "Download was cancelled." }
          : { code: "failed", text: "Could not download media clip." },
      };
    }
    if (!current()) return { ok: false, refusal: { code: "forbidden", text: "Mount retired." } };
    if (!response.ok) {
      let value: unknown = null;
      try {
        value = await response.json();
      } catch {
        value = null;
      }
      const code = serverErrorCode(value);
      const text = serverErrorText(value) ?? "Media clip is unavailable.";
      if (response.status === 401 || response.status === 403) {
        return {
          ok: false,
          refusal: failed(new ApiError(text, response.status, code ? { code } : undefined), "media.artifact.read"),
        };
      }
      return {
        ok: false,
        refusal: {
          code: code && /^[a-z][a-z0-9_]{0,63}$/.test(code) ? code : "media_unavailable",
          text,
        },
      };
    }
    const mimeType = normalizedSafeMime(response.headers.get("content-type"), SAFE_MEDIA_ARTIFACT_MIMES);
    const headerSha = (response.headers.get("x-media-artifact-sha256") ?? "").trim().toLowerCase();
    if (!mimeType || headerSha !== expectedHex) {
      return { ok: false, refusal: { code: "media_unavailable", text: "Media artifact metadata is invalid." } };
    }
    let bytes: ArrayBuffer;
    try {
      bytes = await response.arrayBuffer();
    } catch {
      return {
        ok: false,
        refusal: signal?.aborted
          ? { code: "cancelled", text: "Download was cancelled." }
          : { code: "failed", text: "Could not read media clip." },
      };
    }
    if (signal?.aborted) {
      return { ok: false, refusal: { code: "cancelled", text: "Download was cancelled." } };
    }
    if (!current() || bytes.byteLength < 1 || bytes.byteLength > MEDIA_ARTIFACT_MAX_BYTES) {
      return { ok: false, refusal: { code: "too_large", text: "Media clip exceeds size limit." } };
    }
    if (typeof globalThis.crypto?.subtle?.digest !== "function") {
      return { ok: false, refusal: { code: "media_unavailable", text: "Media integrity verification is unavailable." } };
    }
    if ((await sha256Hex(bytes)) !== expectedHex) {
      return { ok: false, refusal: { code: "media_corrupt", text: "Media clip failed integrity verification." } };
    }
    if (signal?.aborted || !current()) {
      return { ok: false, refusal: { code: signal?.aborted ? "cancelled" : "forbidden", text: "Media request aborted." } };
    }
    return { ok: true, data: { bytes, mime_type: mimeType, sha256: expectedHex } };
  }
  return {
    retire() { retired = true; csv.clear(); resetCrmOpen(); },
    async call(operation: RecordCallVerb, args: ActionArgs, ui?: { signal?: AbortSignal }): Promise<ActionResult> {
      if (!permitted(operation) || !(RECORD_CALL_VERBS as readonly string[]).includes(operation)) return { ok: false, refusal: { code: "forbidden", text: "This operation is unavailable." } };
      if (operation === "mcp.connect" && host.onMcpConnect) {
        try {
          const handled = await host.onMcpConnect(args, ui?.signal);
          if (handled !== undefined) return handled;
        } catch (error) {
          if (ui?.signal?.aborted) return { ok: false, refusal: { code: "cancelled", text: "Request was cancelled." } };
          return { ok: false, refusal: failed(error, operation) };
        }
      }
      if (operation === "media.artifact.read") return readMediaArtifact(args, ui?.signal);
      const crmLinkage = (operation === "records.show" || operation === "records.update") && Object.hasOwn(args, "waba_crm");
      const crm = crmLinkage && object(args.waba_crm) ? args.waba_crm : null;
      const crmNavigation = host.crmNavigation;
      const crmLocation = crmLinkage ? crmNavigation?.location() : null;
      if (crmLinkage && (!crmLocation || !crm || !exact(args, ["waba_crm"]))) return staleCrmOpen();
      if (crm?.action === "navigate") {
        const open = crmOpen;
        if (operation !== "records.show" || !exact(crm, ["action", "navigation_receipt"]) || !open ||
            crm.navigation_receipt !== open.receipt || Date.now() >= open.expires ||
            crmLocation !== open.location || !crmNavigation) return staleCrmOpen();
        resetCrmOpen(); // Consume before invoking the normal navigation guard.
        return crmNavigation.open(open.href) ? { ok: true, data: { state: "opened" } } : staleCrmOpen();
      }
      const openingCrm = operation === "records.show" && crm?.action === "open";
      if (openingCrm || operation === "screen.route.patch" || (crmLinkage && operation === "records.update")) resetCrmOpen();
      const openRevision = crmRevision;
      const openLocation = openingCrm ? crmLocation : null;
      const epoch = displayEpoch(domain);
      const previewId = (operation === "screen.preview.show" || operation === "screen.preview.clear") && typeof args.preview_id === "string" && /^[A-Za-z0-9_-]{1,128}$/.test(args.preview_id) ? args.preview_id : null;
      let revision = previewRevision;
      if (previewId && operation === "screen.preview.show") {
        revision = ++previewRevision;
        latestShow = { id: previewId, revision };
      } else if (previewId && operation === "screen.preview.clear" && latestShow?.id === previewId) latestShow = null;
      try {
        const raw = operation === "catalog.call" || operation === "catalog.status"
          ? await post(operation === "catalog.status" ? "status" : "call", catalogArgs(args), true, ui?.signal)
          : await post("call", { operation, args }, false, ui?.signal);
        if (ui?.signal?.aborted) return { ok: false, refusal: { code: "cancelled", text: "Request was cancelled." } };
        if (crmLinkage && object(raw) && Object.hasOwn(raw, "host_command")) {
          const hostCommand = raw.host_command;
          if (!object(hostCommand) || hostCommand.operation !== "crm.customer.open" ||
              !openingCrm || !openLocation || openRevision !== crmRevision ||
              crmNavigation?.location() !== openLocation || !current()) return staleCrmOpen();
          const target = object(hostCommand.args) ? hostCommand.args : null;
          if (!crm || typeof crm.conversation_id !== "string" || !crm.conversation_id ||
              raw.state !== "opening" || !exact(raw, ["state", "host_command"]) ||
              !exact(hostCommand, ["operation", "args", "conversation_id"]) ||
              hostCommand.conversation_id !== crm.conversation_id ||
              !target || !exact(target, ["install_id", "customer_id"]) ||
              typeof target.install_id !== "string" || !/^[A-Za-z0-9_-]{1,128}$/.test(target.install_id) ||
              typeof target.customer_id !== "string" || !/^[a-z0-9_-]{1,64}$/.test(target.customer_id)) return staleCrmOpen();
          const token = crypto.randomUUID();
          const href = `/apps/crm?install=${target.install_id}&record=${target.customer_id}`;
          crmOpen = { receipt: token, href, location: openLocation, expires: Date.now() + 10_000 };
          return { ok: true, data: { state: "opening", navigation_receipt: token } };
        }
        const stalePreview = !!previewId && ((operation === "screen.preview.show" && (latestShow?.id !== previewId || latestShow.revision !== revision)) || (operation === "screen.preview.clear" && latestShow?.id === previewId && latestShow.revision > revision));
        let data = deliver(raw, !stalePreview);
        if (operation === "catalog.status" && object(data) && (data.state === "not_started" || data.state === "review_required")) {
          if (!exact(data, ["state"])) throw new ApiError("Invalid app tool status", 502);
          data = { state: "uncertain" };
        }
        // CRM observations belong to the current thread and current CRM ACL;
        // never put them in WABA's display cache or its next frame's PUSH.
        if (!crmLinkage) {
          if (operation === "minutes.review") {
            // Drafts and approval receipts are private responses, not display observations.
            if (object(data) && data.state === "applied") invalidateDisplay(domain);
          } else if (WRITES.has(operation)) invalidateDisplay(domain);
          else if (
            operation !== "catalog.status" &&
            operation !== "connections.connect" &&
            operation !== "connections.ads.campaigns" &&
            operation !== "connections.ads.report.accounts" &&
            operation !== "connections.ads.report.read" &&
            operation !== "mcp.connections.list" &&
            operation !== "mcp.connect" &&
            operation !== "mcp.call" &&
            receipt.display_scope_key
          ) observeRead(receipt.display_scope_key, receipt.display_session_key!, domain, operation, args, data, epoch);
        }
        return { ok: true, data };
      } catch (error) {
        if (ui?.signal?.aborted) return { ok: false, refusal: { code: "cancelled", text: "Request was cancelled." } };
        if (crmLinkage && error instanceof ApiError && error.status === 409 && error.code === "record_access_unavailable")
          return { ok: false, refusal: { code: "record_access_unavailable", text: "Current CRM record access is unavailable." } };
        const refusal = failed(error, operation);
        if (current() && previewId && operation === "screen.preview.show" && latestShow?.id === previewId && latestShow.revision === revision) host.command({ operation: "screen.preview.clear", args: { preview_id: previewId } });
        return { ok: false, refusal };
      }
    },
    async planner(operation: RecordSlotVerb, args: ActionArgs): Promise<SlotPlan | ActionRefusal> {
      if (!permitted(operation) || !(RECORD_SLOT_VERBS as readonly string[]).includes(operation)) return { code: "forbidden", text: "This operation is unavailable." };
      if (operation === "ads.investigation.start" && (!exact(args, ["campaign_id"]) || typeof args.campaign_id !== "string" || !args.campaign_id.trim())) return { code: "validation_failed", text: "Invalid campaign reference." };
      try {
        const raw = operation === "catalog.confirm"
          ? await post("slot-prepare", catalogArgs(args), true)
          : await post("slot-prepare", { operation, args });
        if (!object(raw) || !exact(raw, ["confirmation_token", "card"]) || typeof raw.confirmation_token !== "string" || !TOKEN.test(raw.confirmation_token) || !object(raw.card) || !exact(raw.card, operation === "whatsapp.broadcast.stop" || operation === "whatsapp.handoff.release" ? ["operation", "facts", "live"] : ["operation", "facts"]) || raw.card.operation !== operation || !object(raw.card.facts)) throw new ApiError("Invalid confirmation card", 502);
        const facts = raw.card.facts;
        const card = recordCard(operation, facts, object(raw.card.live) ? raw.card.live : undefined);
        let used = false;
        const expires = Date.now() + 60000;
        return { label: card.confirm ?? "Confirm", records: true, recordCard: card, run: async input => {
          if (used || !current() || Date.now() >= expires) return { ok: false, refusal: { code: "expired", text: "This confirmation has expired." } };
          used = true; // Never retry a confirmation, including an uncertain network outcome.
          try {
            const confirmation: ActionArgs = { confirmed: true };
            if (card.input) {
              const field = card.input.field;
              if (field === "brief" && input !== card.input.value) throw new ApiError("Brief changed; request a new card", 400);
              if (card.input.choices && !card.input.choices.some(c => c.value === input)) throw new ApiError("Select a current host choice", 400);
              confirmation[field] = field === "unsubscribe_origin" && !input?.trim() ? null : input ?? "";
            }
            if (operation === "records.csv.import") {
              const key = displayPlanKey(args), held = csv.get(key);
              csv.delete(key);
              if (!held || Date.now() >= held.expires) throw new ApiError("Confirm this exact CSV plan first", 409);
              confirmation.csv_confirm_token = held.token;
            }
            const result = await post("slot-confirm", { confirmation_token: raw.confirmation_token, confirmation }, operation === "catalog.confirm");
            if (operation === "works.export" && object(result)) downloadWorksExportArtifact(result);
            if (operation === "records.csv.confirm") {
              if (!object(result) || typeof result.confirm_token !== "string" || !/^confirm-[a-f0-9]{32}$/.test(result.confirm_token)) throw new ApiError("Missing private CSV receipt", 502);
              for (const [key, held] of csv) if (Date.now() >= held.expires) csv.delete(key);
              if (csv.size >= 4) csv.clear();
              csv.set(displayPlanKey(args), { token: result.confirm_token, expires: Date.now() + 60000 });
            }
            const data = deliver(operation === "records.csv.confirm" && object(result)
              ? { ...result, confirmation_required: result.state === "open" } : result);
            if (!["smtp.manage", "chat.campaign.open", "chat.campaign.brief", "chat.whatsapp.brief", "records.csv.confirm"].includes(operation)) invalidateDisplay(domain);
            return { ok: true, data };
          } catch (error) { return { ok: false, refusal: failed(error, operation) }; }
        } };
      } catch (error) { return failed(error, operation); }
    },
    async stageWhatsAppMedia(
      file: File,
      provider: "linked" | "official" = "linked",
    ): Promise<{ ok: true; data: LinkedStagedAttachment } | { ok: false; refusal: ActionRefusal }> {
      if (!permitted("whatsapp.reply.prepare") || !permitted("whatsapp.reply.send")) {
        return { ok: false, refusal: { code: "forbidden", text: "This operation is unavailable." } };
      }
      const actionToken = receipt.action_token!;
      const form = new FormData();
      form.set("action_token", actionToken);
      form.set("provider", provider);
      form.set("file", file);
      let response: Response;
      try {
        response = await fetch("/api/app-screen-services/whatsapp-media/stage", {
          method: "POST",
          credentials: "same-origin",
          cache: "no-store",
          headers: { "X-Cadence-Board": "1", ...sessionHeaders() },
          body: form,
        });
      } catch {
        return { ok: false, refusal: { code: "failed", text: "Could not upload attachment." } };
      }
      if (!current()) return { ok: false, refusal: { code: "forbidden", text: "Mount retired." } };
      if (response.status === 404) {
        return {
          ok: false,
          refusal: {
            code: "unsupported_host",
            text: "Attachment uploads are not supported by this workspace host yet.",
          },
        };
      }
      let value: unknown = null;
      try {
        const text = await response.text();
        value = text ? JSON.parse(text) : null;
      } catch {
        value = null;
      }
      if (!response.ok) {
        const code = serverErrorCode(value);
        const message = serverErrorText(value) ?? "Could not upload attachment.";
        if (response.status === 401 || response.status === 403) {
          return {
            ok: false,
            refusal: failed(new ApiError(message, response.status, code ? { code } : undefined), "whatsapp.reply.prepare"),
          };
        }
        if (response.status === 413) {
          return { ok: false, refusal: { code: "payload_too_large", text: message } };
        }
        if (response.status === 415) {
          return { ok: false, refusal: { code: "unsupported_media_type", text: message } };
        }
        return {
          ok: false,
          refusal: {
            code: code && /^[a-z][a-z0-9_]{0,63}$/.test(code) ? code : "failed",
            text: message,
          },
        };
      }
      if (
        !object(value) ||
        !exact(value, ["attachment_id", "kind", "mime_type", "file_name", "byte_length", "sha256", "expires_at"]) ||
        typeof value.attachment_id !== "string" || !ATTACHMENT_ID_RE.test(value.attachment_id) ||
        typeof value.kind !== "string" || !LINKED_MEDIA_KINDS.has(value.kind) ||
        typeof value.mime_type !== "string" || !normalizedSafeMime(value.mime_type) ||
        (value.file_name !== null && typeof value.file_name !== "string") ||
        typeof value.byte_length !== "number" || !Number.isSafeInteger(value.byte_length) || value.byte_length < 1 ||
        typeof value.sha256 !== "string" || !SHA256_HEX_RE.test(value.sha256) ||
        typeof value.expires_at !== "string"
      ) {
        return { ok: false, refusal: { code: "failed", text: "Invalid staged attachment receipt." } };
      }
      return {
        ok: true,
        data: {
          attachment_id: value.attachment_id,
          kind: value.kind as LinkedMediaKind,
          mime_type: value.mime_type,
          file_name: value.file_name,
          byte_length: value.byte_length,
          sha256: value.sha256,
          expires_at: value.expires_at,
        },
      };
    },
    async readStagedWhatsAppMedia(
      attachmentId: string,
      provider: "linked" | "official" = "linked",
    ): Promise<{ ok: true; blob: Blob; mimeType: string; sha256: string } | { ok: false; refusal: ActionRefusal }> {
      if (!permitted("whatsapp.reply.prepare") || !ATTACHMENT_ID_RE.test(attachmentId)) {
        return { ok: false, refusal: { code: "forbidden", text: "This operation is unavailable." } };
      }
      let response: Response;
      try {
        response = await fetch("/api/app-screen-services/whatsapp-media/stage/content", {
          method: "POST",
          credentials: "same-origin",
          cache: "no-store",
          headers: { "Content-Type": "application/json", "X-Cadence-Board": "1", ...sessionHeaders() },
          body: JSON.stringify({ action_token: receipt.action_token, provider, attachment_id: attachmentId }),
        });
      } catch {
        return { ok: false, refusal: { code: "failed", text: "Could not read staged attachment." } };
      }
      if (!current()) return { ok: false, refusal: { code: "forbidden", text: "Mount retired." } };
      if (!response.ok) {
        let value: unknown = null;
        try {
          value = await response.json();
        } catch {
          value = null;
        }
        const code = serverErrorCode(value);
        const message = serverErrorText(value) ?? "Could not read staged attachment.";
        if (response.status === 401 || response.status === 403) {
          return {
            ok: false,
            refusal: failed(new ApiError(message, response.status, code ? { code } : undefined), "whatsapp.reply.prepare"),
          };
        }
        return {
          ok: false,
          refusal: { code: code && /^[a-z][a-z0-9_]{0,63}$/.test(code) ? code : "failed", text: message },
        };
      }
      const mimeType = normalizedSafeMime(response.headers.get("content-type"));
      const expectedSha = (response.headers.get("x-linked-media-sha256") ?? "").trim().toLowerCase();
      if (!mimeType || !SHA256_HEX_RE.test(expectedSha)) {
        return { ok: false, refusal: { code: "failed", text: "Invalid attachment metadata." } };
      }
      const maxBytes = mimeType.startsWith("image/") ? LINKED_MEDIA_MAX_IMAGE_BYTES : LINKED_MEDIA_MAX_BYTES;
      const buf = await response.arrayBuffer();
      if (!current() || buf.byteLength < 1 || buf.byteLength > maxBytes) {
        return { ok: false, refusal: { code: "failed", text: "Attachment exceeds size limit." } };
      }
      if ((await sha256Hex(buf)) !== expectedSha) {
        return { ok: false, refusal: { code: "failed", text: "Attachment integrity check failed." } };
      }
      return { ok: true, blob: new Blob([buf], { type: mimeType }), mimeType, sha256: expectedSha };
    },
    async deleteStagedWhatsAppMedia(
      attachmentId: string,
      provider: "linked" | "official" = "linked",
    ): Promise<{ ok: true } | { ok: false; refusal: ActionRefusal }> {
      if (!permitted("whatsapp.reply.prepare") || !ATTACHMENT_ID_RE.test(attachmentId)) {
        return { ok: false, refusal: { code: "forbidden", text: "This operation is unavailable." } };
      }
      let response: Response;
      try {
        response = await fetch("/api/app-screen-services/whatsapp-media/stage/delete", {
          method: "POST",
          credentials: "same-origin",
          cache: "no-store",
          headers: { "Content-Type": "application/json", "X-Cadence-Board": "1", ...sessionHeaders() },
          body: JSON.stringify({ action_token: receipt.action_token, provider, attachment_id: attachmentId }),
        });
      } catch {
        return { ok: false, refusal: { code: "failed", text: "Could not remove attachment." } };
      }
      if (!current()) return { ok: false, refusal: { code: "forbidden", text: "Mount retired." } };
      if (!response.ok) {
        let value: unknown = null;
        try {
          value = await response.json();
        } catch {
          value = null;
        }
        const code = serverErrorCode(value);
        const message = serverErrorText(value) ?? "Could not remove attachment.";
        if (response.status === 401 || response.status === 403) {
          return {
            ok: false,
            refusal: failed(new ApiError(message, response.status, code ? { code } : undefined), "whatsapp.reply.prepare"),
          };
        }
        return {
          ok: false,
          refusal: { code: code && /^[a-z][a-z0-9_]{0,63}$/.test(code) ? code : "failed", text: message },
        };
      }
      return { ok: true };
    },
    async downloadWhatsAppMedia(
      conversationId: string,
      messageId: string,
      signal?: AbortSignal,
      provider: "linked" | "official" = "linked",
    ): Promise<WhatsAppMediaDownloadResult> {
      if (!permitted("whatsapp.messages")) {
        return { ok: false, refusal: { code: "forbidden", text: "This operation is unavailable." } };
      }
      if (!validLinkedMediaId(conversationId) || !validLinkedMediaId(messageId)) {
        return { ok: false, refusal: { code: "validation_failed", text: "Invalid media request." } };
      }
      if (signal?.aborted) {
        return { ok: false, refusal: { code: "cancelled", text: "Download was cancelled." } };
      }
      let response: Response;
      try {
        response = await fetch("/api/app-screen-services/whatsapp-media/download", {
          method: "POST",
          credentials: "same-origin",
          cache: "no-store",
          headers: { "Content-Type": "application/json", "X-Cadence-Board": "1", ...sessionHeaders() },
          body: JSON.stringify({
            action_token: receipt.action_token,
            provider,
            conversation_id: conversationId,
            message_id: messageId,
          }),
          ...(signal ? { signal } : {}),
        });
      } catch {
        return {
          ok: false,
          refusal: signal?.aborted
            ? { code: "cancelled", text: "Download was cancelled." }
            : { code: "failed", text: "Could not download attachment." },
        };
      }
      if (!current()) return { ok: false, refusal: { code: "forbidden", text: "Mount retired." } };
      if (!response.ok) {
        let value: unknown = null;
        try {
          value = await response.json();
        } catch {
          value = null;
        }
        const code = serverErrorCode(value);
        const message = serverErrorText(value) ?? "Attachment is unavailable.";
        if (response.status === 401 || response.status === 403) {
          return {
            ok: false,
            refusal: failed(new ApiError(message, response.status, code ? { code } : undefined), "whatsapp.messages"),
          };
        }
        return {
          ok: false,
          refusal: {
            code: code && /^[a-z][a-z0-9_]{0,63}$/.test(code) ? code : "media_unavailable",
            text: message,
          },
        };
      }
      const mimeType = normalizedSafeMime(response.headers.get("content-type"));
      const expectedSha = (response.headers.get("x-linked-media-sha256") ?? "").trim().toLowerCase();
      if (!mimeType || !SHA256_HEX_RE.test(expectedSha)) {
        return { ok: false, refusal: { code: "media_unavailable", text: "Attachment metadata is invalid." } };
      }
      const maxBytes = mimeType.startsWith("image/") ? LINKED_MEDIA_MAX_IMAGE_BYTES : LINKED_MEDIA_MAX_BYTES;
      let buf: ArrayBuffer;
      try {
        buf = await response.arrayBuffer();
      } catch {
        return {
          ok: false,
          refusal: signal?.aborted
            ? { code: "cancelled", text: "Download was cancelled." }
            : { code: "failed", text: "Could not read attachment." },
        };
      }
      if (signal?.aborted) {
        return { ok: false, refusal: { code: "cancelled", text: "Download was cancelled." } };
      }
      if (!current() || buf.byteLength < 1 || buf.byteLength > maxBytes) {
        return { ok: false, refusal: { code: "too_large", text: "Attachment exceeds size limit." } };
      }
      if ((await sha256Hex(buf)) !== expectedSha) {
        return { ok: false, refusal: { code: "media_unavailable", text: "Attachment integrity check failed." } };
      }
      if (signal?.aborted) {
        return { ok: false, refusal: { code: "cancelled", text: "Download was cancelled." } };
      }
      const fileName = parseDispositionFileName(response.headers.get("content-disposition"));
      return { ok: true, bytes: buf, mimeType, fileName, sha256: expectedSha };
    },
  };
}

function recordCard(operation: RecordSlotVerb, facts: ActionArgs, live?: ActionArgs): RecordCard {
  const rows: RecordCard["facts"] = [];
  if (operation === "ads.investigation.start") {
    if (!exact(facts, ["account", "campaign", "since", "until", "specialist", "mode"]) ||
        !["account", "campaign", "specialist"].every(key => typeof facts[key] === "string" && (facts[key] as string).trim().length > 0) ||
        typeof facts.since !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(facts.since) ||
        typeof facts.until !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(facts.until) ||
        facts.mode !== "read_only") throw new ApiError("Invalid investigation confirmation", 502);
    return {
      operation, title: "Start this investigation?", confirm: "Start investigation",
      note: "Reads the reviewed Meta scope and starts an existing read-only specialist investigation; no ad change.",
      facts: [
        { label: "Account", value: facts.account as string }, { label: "Campaign", value: facts.campaign as string },
        { label: "Start date", value: facts.since }, { label: "End date", value: facts.until },
        { label: "Specialist", value: facts.specialist as string }, { label: "Mode", value: facts.mode },
      ],
    };
  }
  if (operation === "catalog.confirm") {
    const price = object(facts.price) ? facts.price : null;
    if (!exact(facts, ["tool", "slug", "effect", "price", "input", "account"]) ||
        typeof facts.tool !== "string" || !facts.tool || facts.tool.length > 120 ||
        typeof facts.slug !== "string" || !/^[a-z][a-z0-9_.-]{0,63}$/.test(facts.slug) ||
        (facts.effect !== "read" && facts.effect !== "draft") || !price ||
        !exact(price, ["currency", "scale", "amount"]) || price.currency !== "USD" || price.scale !== 6 ||
        typeof price.amount !== "string" || !/^(0|[1-9]\d{0,9})\.\d{6}$/.test(price.amount) || !object(facts.input) ||
        (facts.account !== undefined && (typeof facts.account !== "string" || !/^[A-Za-z0-9][A-Za-z0-9_.-]{0,159}$/.test(facts.account))))
      throw new ApiError("Invalid app tool confirmation", 502);
    return { operation, title: "Run this app tool?", confirm: "Run tool",
      note: "The listed input is sent to the selected tool. Charges use the workspace balance.",
      retry: "If the outcome is uncertain, check it before requesting another call.",
      facts: [{ label: "Tool", value: facts.tool }, { label: "Effect", value: facts.effect === "read" ? "Read" : "Draft" },
        ...(typeof facts.account === "string" ? [{ label: "Connected account", value: facts.account }] : []),
        { label: "Price", value: `USD ${price.amount}` }, { label: "Input", value: JSON.stringify(facts.input) }] };
  }
  const show = (label: string, value: unknown) => { if (value !== undefined && value !== null) rows.push({ label, value: typeof value === "object" ? JSON.stringify(value) : String(value) }); };
  const contentOuter = object(facts.content) ? facts.content : facts;
  const content = object(contentOuter.content) ? contentOuter.content : contentOuter;
  for (const [label, key] of [["Campaign", "campaign_id"], ["Subject", "subject"], ["Revision", "revision"], ["Name", "name"]]) show(label, content[key]);
  show("Send", facts.send_id); show("Customer", facts.customer_id); show("Recipient", facts.email); show("State", facts.state);
  show("Content revision", facts.content_revision); show("Content digest", facts.content_digest); show("CSV rows", facts.row_count); show("CSV plan", facts.summary);
  const audience = object(facts.audience) ? facts.audience : null;
  const freeze = audience && object(audience.freeze) ? audience.freeze : null;
  if (freeze) { show("Audience", freeze.freeze_id); show("Recipients", freeze.final_count); show("Recipient ceiling", freeze.max_recipients); show("Audience digest", freeze.digest); }
  if (operation === "sends.approve" && freeze?.final_count === 0) throw new ApiError("No recipients", 400, { code: "no_recipients" });
  if (operation === "sends.approve" && (!freeze || !Number.isSafeInteger(freeze.final_count) || Number(freeze.final_count) < 1 || typeof facts.content_revision !== "number" || typeof facts.send_digest !== "string")) throw new ApiError("Incomplete frozen send facts", 502);
  if (operation === "sends.approve" || operation === "content.approve" || operation === "smtp.test-send") return plainCard(operation, facts, content, freeze);
  show("Frozen send digest", facts.send_digest);
  const outer = object(facts.binding) ? facts.binding : null;
  const binding = outer && object(outer.binding) ? outer.binding : outer;
  if (binding) for (const [label, key] of [["SMTP connection", "connection_id"], ["Binding revision", "link_revision"], ["Binding state", "state"], ["Binding digest", "digest"]]) show(label, binding[key]);
  if (operation === "whatsapp.reply.send") {
    // CAD-1562: recipient, window and text come from the daemon's
    // host-computed card for the prepared digest, never from the frame.
    const recipient = object(facts.recipient) ? facts.recipient : null;
    if (!recipient || typeof facts.text !== "string" || typeof facts.digest !== "string" || typeof facts.conversation_id !== "string") throw new ApiError("Incomplete reply facts", 502);
    let attachments: { kind: LinkedMediaKind; mime_type: string; file_name: string | null; byte_length: number; sha256: string }[] | null = null;
    if (facts.attachments !== undefined) {
      if (!Array.isArray(facts.attachments) || facts.attachments.length !== 1 || !object(facts.attachments[0])) {
        throw new ApiError("Incomplete reply facts", 502);
      }
      const item = facts.attachments[0];
      if (
        typeof item.attachment_id !== "string" || !ATTACHMENT_ID_RE.test(item.attachment_id) ||
        typeof item.kind !== "string" || !LINKED_MEDIA_KINDS.has(item.kind) ||
        typeof item.mime_type !== "string" || !item.mime_type ||
        (item.file_name !== null && (typeof item.file_name !== "string" || !item.file_name)) ||
        typeof item.byte_length !== "number" || !Number.isSafeInteger(item.byte_length) || item.byte_length < 1 ||
        typeof item.sha256 !== "string" || !SHA256_HEX_RE.test(item.sha256)
      ) {
        throw new ApiError("Incomplete reply facts", 502);
      }
      attachments = [item as { kind: LinkedMediaKind; mime_type: string; file_name: string | null; byte_length: number; sha256: string }];
    }
    show("To", [recipient.name, recipient.phone].filter(v => typeof v === "string" && v).join(" · ") || facts.conversation_id);
    show("Conversation", facts.conversation_id);
    if (!attachments || facts.text !== "") show("Message", facts.text);
    show("Reply to message", facts.reply_to_message_id);
    if (attachments) {
      const att = attachments[0];
      show("Attachment", `${att.file_name ?? att.kind} (${att.kind}, ${att.mime_type}, ${formatMediaBytes(att.byte_length)})`);
      show("Attachment SHA-256", att.sha256);
    }
    show("Free-text window open until", facts.freeform_until); show("Reply digest", facts.digest);
  }
  if (operation === "whatsapp.template.send") {
    // CAD-1590: recipient from the live conversation; template, revision
    // and rendered body from the live approved template under the host digest.
    const recipient = object(facts.recipient) ? facts.recipient : null;
    const template = object(facts.template) ? facts.template : null;
    if (!recipient || !template || typeof facts.rendered_body !== "string" || typeof facts.digest !== "string") throw new ApiError("Incomplete template facts", 502);
    show("To", [recipient.name, recipient.phone].filter(v => typeof v === "string" && v).join(" · ") || facts.conversation_id);
    show("Number", facts.connection_id); show("Template", `${template.name} (${template.language})`); show("Template revision", template.revision);
    show("Variables", facts.variables); show("Message", facts.rendered_body);
    show("Reply window", facts.reply_mode === "freeform" ? "Open" : "Closed — approved templates may still be sent");
    show("Send digest", facts.digest);
  }
  if (operation === "whatsapp.broadcast.test.send") {
    const template = object(facts.template) ? facts.template : null;
    if (typeof facts.to !== "string" || typeof facts.digest !== "string") throw new ApiError("Incomplete test facts", 502);
    show("Test number", facts.to);
    if (template) { show("Template", `${template.name} (${template.language})`); show("Template revision", template.revision); }
    show("Sample message", facts.rendered_sample); show("Limit", facts.limit_note); show("Send digest", facts.digest);
  }
  if (operation === "whatsapp.broadcast.send") {
    // CAD-1590: the snapshot FavCRM froze at review; nothing from the frame.
    const snap = object(facts.snapshot) ? facts.snapshot : null;
    const template = snap && object(snap.template) ? snap.template : null;
    const audience = snap && object(snap.audience) ? snap.audience : null;
    if (!snap || !template || !audience || !Number.isSafeInteger(facts.eligible) || !Number.isSafeInteger(facts.excluded) || typeof facts.digest !== "string") throw new ApiError("Incomplete broadcast facts", 502);
    const connection = object(snap.connection) ? snap.connection : {};
    show("Number", connection.connectionId);
    show("Template", `${template.name} (${template.language})`); show("Template revision", template.revision);
    show("Variables", facts.body_parameters); show("Header media", facts.header_media_url);
    show("Audience", audience.source === "segment" ? `Segment ${audience.segmentId}` : `${audience.accounts} selected contacts`);
    show("Eligible recipients", facts.eligible); show("Excluded", facts.excluded); show("Exclusion breakdown", snap.counts);
    show("Send time", typeof facts.send_at === "string" ? facts.send_at : "Now, after a 60-second undo window");
    show("Opt-outs", "Rechecked at send; the recipient count can only fall, never grow.");
    show("Messaging limit", "Numbers above your Meta messaging limit fail and appear in results.");
    show("Billing", "Meta charges your WhatsApp Business Account per delivered marketing message.");
    show("Review expires", snap.expires_at); show("Snapshot digest", snap.snapshotDigest); show("Send digest", facts.digest);
  }
  if (operation === "whatsapp.broadcast.stop") {
    const template = object(facts.template) ? facts.template : null;
    const stats = live && object(live.delivery_stats) ? live.delivery_stats : null;
    if (template) { show("Template", `${template.name} (${template.language})`); show("Template revision", template.revision); }
    show("Scheduled for", facts.scheduled_at);
    if (live) { show("Status (approximate, as of this card)", live.status); show("Delivery so far (approximate, still changing)", stats); }
    show("Effect", "Stops unsent recipients only. Messages already sent cannot be recalled. A stopped broadcast cannot resume; inside the undo window it returns to a draft instead.");
  }
  if (operation === "works.review" || operation === "works.export") {
    // CAD-1662: the card draws the doc's current revision the host re-proved;
    // the reviewer or exporter confirms that exact revision, nothing else.
    show("Title", facts.title); show("Kind", facts.kind); show("Revision", facts.revision); show("Author", facts.author); show("Digest", facts.contentDigest);
    if (operation === "works.review") show("Decision", "Approve this revision, or request changes.");
    if (operation === "works.export") show("Format", "Export receipt for this approved revision only.");
  }
  if (operation === "whatsapp.handoff.release") {
    // CAD-1651: the takeover time is the bound fact; the contact is live and unbound.
    const contact = live && object(live.contact) ? live.contact : null;
    if (contact) show("Contact", [contact.name, contact.phone].filter(v => typeof v === "string" && v).join(" · "));
    show("Conversation", facts.conversation_id); show("Taken over since", facts.handoff_at);
    show("Effect", "FavCRM's AI may reply automatically again on this conversation.");
  }
  if (typeof facts.state === "string" && facts.state === "pending" && operation.startsWith("whatsapp.")) show("Approval", "Awaiting the workspace owner's approval; tapping again after approval sends it once.");
  show("Scope", facts.scope); show("Unsubscribe origin", facts.unsubscribe_origin ?? (operation === "origin.manage" ? "Not configured" : undefined));
  const card: RecordCard = { operation, facts: rows };
  if (operation === "works.review") card.input = { field: "choice", label: "Your decision on this exact revision", choices: [{ value: "approve", label: "Approve this revision" }, { value: "changes", label: "Request changes" }] };
  if (operation === "works.export") card.input = worksExportInput(facts.kind);
  if (operation === "sends.resolve") card.input = { field: "resolution", label: "Resolve uncertain outcome — this does not resend", choices: [{ value: "accepted", label: "Accepted by the server" }, { value: "failed", label: "Failed" }] };
  if (operation === "origin.manage") card.input = { field: "unsubscribe_origin", label: "Daemon-global unsubscribe origin (blank clears it)", value: typeof facts.unsubscribe_origin === "string" ? facts.unsubscribe_origin : "" };
  if (operation === "chat.campaign.brief") { show("Effect", facts.effect); card.input = { field: "brief", label: "Send this brief to the assistant", value: typeof facts.brief === "string" ? facts.brief : "" }; }
  if (operation === "chat.whatsapp.brief") {
    // CAD-1636: the host names the contact, the bound and the model; the guidance is shown read-only.
    if (typeof facts.bound !== "string" || typeof facts.model !== "string") throw new ApiError("Incomplete brief facts", 502);
    show("Contact", facts.contact ?? "Unknown contact"); show("What the assistant reads", facts.bound); show("Model", facts.model); show("Effect", facts.effect);
    card.input = { field: "brief", label: "Your guidance for the assistant", value: typeof facts.guidance === "string" ? facts.guidance : "" };
  }
  if (operation === "smtp.bind" || operation === "smtp.rebind") {
    const choices = Array.isArray(facts.connections) ? facts.connections.filter(object).filter(c => typeof c.connection_id === "string").map(c => ({ value: c.connection_id as string, label: `${c.connection_id} — ${JSON.stringify(c.sender)}` })) : [];
    card.input = { field: "connection_id", label: "Admitted SMTP connection", choices };
  }
  return card;
}
