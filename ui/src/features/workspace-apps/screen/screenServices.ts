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
import type { SlotPlan } from "./screenSlot";

import {
  ATTACHMENT_ID_RE,
  LINKED_MEDIA_KINDS,
  SAFE_MEDIA_ARTIFACT_MIMES,
  SHA256_HEX_RE,
  classifyConnectionRefusal,
  classifyNonFatalForbidden,
  exact,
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
import { downloadWorksExportArtifact } from "./screenServiceCards";
import { recordCard } from "./screenRecordCards";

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
