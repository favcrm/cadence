export interface IncomingDelivery {
  id: string;
  endpoint_id: string;
  event_id: string;
  kind: "email" | "webhook";
  endpoint_slug: string;
  target_kind: "routine" | "inbox" | null;
  sender: string;
  subject: string | null;
  outcome: "pending" | "admitted" | "held" | "refused" | "unconfirmed";
  auth_withheld: boolean;
  created_at: number;
  received_at?: number;
  routine_id: string | null;
  run_id: string | null;
  run_status: string | null;
}

export interface IncomingDeliveryRead {
  v: 1;
  delivery: IncomingDelivery;
  evidence: { state: "available" | "withheld" | "unavailable"; text: string | null; attachments: { name: string; size: number }[] };
  proposals?: { id: string }[];
}

const object = (value: unknown): Record<string, unknown> | null =>
  value !== null && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : null;
const nullableString = (value: unknown): value is string | null => value === null || typeof value === "string";

/** Select only the versioned public fields, never retaining unknown storage fields. */
export function parseIncomingDelivery(value: unknown): IncomingDelivery | null {
  const d = object(value);
  if (!d || typeof d.id !== "string" || !d.id || typeof d.endpoint_id !== "string" || !d.endpoint_id ||
      typeof d.event_id !== "string" || (d.kind !== "email" && d.kind !== "webhook") ||
      typeof d.endpoint_slug !== "string" || (d.target_kind !== null && d.target_kind !== "routine" && d.target_kind !== "inbox") ||
      typeof d.sender !== "string" || !nullableString(d.subject) ||
      typeof d.outcome !== "string" || !["pending", "admitted", "held", "refused", "unconfirmed"].includes(d.outcome) ||
      typeof d.auth_withheld !== "boolean" || typeof d.created_at !== "number" || !Number.isFinite(d.created_at) ||
      (d.received_at !== undefined && (typeof d.received_at !== "number" || !Number.isFinite(d.received_at))) ||
      !nullableString(d.routine_id) || !nullableString(d.run_id) || !nullableString(d.run_status)) return null;
  return { id: d.id, endpoint_id: d.endpoint_id, event_id: d.event_id, kind: d.kind,
    endpoint_slug: d.endpoint_slug, target_kind: d.target_kind, sender: d.sender, subject: d.subject,
    outcome: d.outcome as IncomingDelivery["outcome"], auth_withheld: d.auth_withheld, created_at: d.created_at,
    ...(d.received_at === undefined ? {} : { received_at: d.received_at }),
    routine_id: d.routine_id, run_id: d.run_id, run_status: d.run_status };
}

export function parseIncomingDeliveryRef(value: unknown): IncomingDelivery | null {
  const ref = object(value);
  return ref?.v === 1 ? parseIncomingDelivery(ref.delivery) : null;
}

export function parseIncomingDeliveryRead(value: unknown, endpointId: string, deliveryId: string): IncomingDeliveryRead | null {
  const result = object(value);
  const delivery = result?.v === 1 ? parseIncomingDelivery(result.delivery) : null;
  const evidence = object(result?.evidence);
  if (!result || !delivery || delivery.endpoint_id !== endpointId || delivery.id !== deliveryId || !evidence ||
      (evidence.state !== "available" && evidence.state !== "withheld" && evidence.state !== "unavailable") ||
      !nullableString(evidence.text) || !Array.isArray(evidence.attachments)) return null;
  const attachments: { name: string; size: number }[] = [];
  for (const item of evidence.attachments) {
    const attachment = object(item);
    if (!attachment || typeof attachment.name !== "string" || typeof attachment.size !== "number" || !Number.isFinite(attachment.size) || attachment.size < 0) return null;
    attachments.push({ name: attachment.name, size: attachment.size });
  }
  const proposals: { id: string }[] = [];
  if (result.proposals !== undefined) {
    if (!Array.isArray(result.proposals)) return null;
    for (const item of result.proposals) {
      const proposal = object(item);
      if (!proposal || typeof proposal.id !== "string" || !/^[a-f0-9]{32}$/.test(proposal.id)) return null;
      proposals.push({ id: proposal.id });
    }
  }
  // Withheld and unavailable evidence can never carry content into the view.
  return { v: 1, delivery, evidence: { state: evidence.state, text: evidence.state === "available" ? evidence.text : null, attachments: evidence.state === "available" ? attachments : [] }, ...(result.proposals === undefined ? {} : { proposals }) };
}
