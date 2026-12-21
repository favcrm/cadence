import { ApiError } from "../../../lib/api";
import type { ActionArgs, RecordSlotVerb } from "./screenProtocol";
import { plainCard, worksExportInput } from "./screenServiceCards";
import {
  ATTACHMENT_ID_RE,
  LINKED_MEDIA_KINDS,
  SHA256_HEX_RE,
  exact,
  formatMediaBytes,
  object,
  type LinkedMediaKind,
} from "./screenServiceHelpers";
import type { RecordCard } from "./screenSlot";

export function recordCard(operation: RecordSlotVerb, facts: ActionArgs, live?: ActionArgs): RecordCard {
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
