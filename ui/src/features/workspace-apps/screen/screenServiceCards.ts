import type { ActionArgs } from "./screenProtocol";
import { object } from "./screenServiceHelpers";
import type { RecordCard } from "./screenSlot";

/** The subject as an owner reads it: the merge tag shows as "{first name}", never its fallback. */
const plainSubject = (subject: string) => subject.replace(/\{\{\s*first_name\s*(?:\|[^}]*)?\}\}/g, "{first name}");

/**
 * CAD-2146: send approval, content approval and test send in plain words, the
 * values an owner decides on first and the ids, digests and revisions collapsed.
 * Native and hosted prepare replies carry different facts, so every row is
 * optional except what recordCard already requires; a missing fact is omitted.
 */
const PLAIN_RETRY = "If the result is unclear, check its status before trying again.";
export function plainCard(operation: "sends.approve" | "content.approve" | "smtp.test-send", facts: ActionArgs, content: ActionArgs, freeze: ActionArgs | null): RecordCard {
  const facts_: RecordCard["facts"] = [], details: NonNullable<RecordCard["details"]> = [];
  const add = (rows: { label: string; value: string }[], label: string, value: unknown) => { if (value !== undefined && value !== null && value !== "") rows.push({ label, value: typeof value === "object" ? JSON.stringify(value) : String(value) }); };
  const subject = typeof facts.subject === "string" ? facts.subject : typeof content.subject === "string" ? content.subject : undefined;
  const outer = object(facts.binding) ? facts.binding : null;
  const binding = outer && object(outer.binding) ? outer.binding : outer;
  const sender = binding && object(binding.sender) ? binding.sender : object(facts.sender) ? facts.sender : null;
  const address = sender && typeof sender.address === "string" ? sender.address : undefined;
  const from = address ? (typeof sender?.name === "string" && sender.name ? `${sender.name} <${address}>` : address) : undefined;
  const bindingDetails = () => { if (binding) for (const [label, key] of [["SMTP connection", "connection_id"], ["Binding revision", "link_revision"], ["Binding state", "state"], ["Binding digest", "digest"]]) add(details, label, binding[key]); };
  if (subject !== undefined) add(facts_, operation === "content.approve" ? "Subject" : "Email", plainSubject(subject));
  if (operation === "content.approve") {
    add(facts_, "Version", content.revision ?? facts.revision);
    add(details, "Campaign", content.campaign_id ?? facts.campaign_id); add(details, "Name", content.name); add(details, "Content digest", content.content_digest ?? facts.content_digest);
    return { operation, title: "Approve this email?", note: "Nothing is sent yet.", retry: PLAIN_RETRY, confirm: "Approve", facts: facts_, details };
  }
  if (operation === "smtp.test-send") {
    add(facts_, "From", from);
    add(details, "Version", content.revision); add(details, "Name", content.name);
    add(details, "Campaign", content.campaign_id ?? facts.campaign_id); bindingDetails();
    return { operation, title: "Send one test email?", note: "Sends this email to one address.", retry: PLAIN_RETRY, confirm: "Send test", facts: facts_, details, input: { field: "to_email", label: "Send to" } };
  }
  const count = Number(freeze?.final_count), people = `${count.toLocaleString("en")} ${count === 1 ? "person" : "people"}`;
  const base = freeze && object(freeze.base) ? freeze.base : null;
  const excluded = freeze?.exclusion_list_id !== undefined && freeze?.exclusion_list_id !== null;
  let audience: string | undefined;
  if (base?.mode === "all") audience = excluded ? "Everyone who can be emailed, except an exclusion list" : "Everyone who can be emailed";
  else if (base?.mode === "segment") audience = typeof base.segment_name === "string" && base.segment_name ? base.segment_name : "A saved segment";
  else if (base?.mode === "custom") {
    const chosen = Array.isArray(base.customer_ids) ? base.customer_ids.length : base.customer_count;
    if (typeof chosen === "number" && Number.isSafeInteger(chosen)) audience = chosen === 1 ? "1 chosen customer" : `${chosen.toLocaleString("en")} chosen customers`;
  }
  if (audience && excluded && base?.mode !== "all") audience += ", except an exclusion list";
  add(facts_, "Audience", audience); facts_.push({ label: "Recipients", value: count.toLocaleString("en"), strong: true }); add(facts_, "From", from);
  add(details, "Send", facts.send_id); add(details, "State", facts.state); add(details, "Campaign", facts.campaign_id); add(details, "Content version", facts.content_revision); add(details, "Content digest", facts.content_digest);
  add(details, "Send digest", facts.send_digest); add(details, "Audience id", freeze?.freeze_id); add(details, "Segment", base?.mode === "segment" ? base.segment_id : undefined); add(details, "Exclusion list", freeze?.exclusion_list_id); add(details, "Audience digest", freeze?.digest); add(details, "Recipient limit", freeze?.max_recipients);
  bindingDetails(); add(details, "Unsubscribe origin", facts.unsubscribe_origin);
  return { operation, title: `Send to ${people}?`, note: "This can't be undone.", retry: PLAIN_RETRY, confirm: `Send to ${people}`, facts: facts_, details };
}

export function worksExportInput(kind: unknown): NonNullable<RecordCard["input"]> {
  if (kind === "doc") {
    return {
      field: "choice",
      label: "Export format for this approved revision",
      value: "docx",
      choices: [
        { value: "docx", label: "Word (.docx)" },
        { value: "pdf", label: "PDF (.pdf)" },
        { value: "md", label: "Markdown (.md)" },
        { value: "html", label: "HTML (.html)" },
      ],
    };
  }
  if (kind === "sheet") {
    return {
      field: "choice",
      label: "Export format for this approved revision",
      value: "xlsx",
      choices: [
        { value: "xlsx", label: "Excel (.xlsx)" },
        { value: "csv", label: "CSV (.csv)" },
        { value: "pdf", label: "PDF (.pdf)" },
        { value: "html", label: "HTML (.html)" },
      ],
    };
  }
  if (kind === "deck") {
    return {
      field: "choice",
      label: "Export format for this approved revision",
      value: "pptx",
      choices: [
        { value: "pptx", label: "PowerPoint (.pptx)" },
        { value: "pdf", label: "PDF (.pdf)" },
        { value: "html", label: "HTML (.html)" },
      ],
    };
  }
  return {
    field: "choice",
    label: "Export format for this approved revision",
    choices: [{ value: "html", label: "HTML" }, { value: "markdown", label: "Markdown" }],
  };
}

export function downloadWorksExportArtifact(result: ActionArgs): void {
  if (
    typeof result.download_url !== "string" ||
    !/^\/api\/artifacts\/[A-Za-z0-9._-]+\/[1-9]\d*$/.test(result.download_url)
  ) {
    return;
  }
  if (typeof document === "undefined" || typeof URL === "undefined" || typeof URL.createObjectURL !== "function") {
    return;
  }
  const rawName =
    typeof result.filename === "string" && result.filename.trim()
      ? result.filename.trim()
      : `${String(result.id ?? "export")}-r${String(result.revision ?? 1)}.${String(result.format ?? "bin")}`;
  const safeFilename = rawName.replaceAll("/", "-").replaceAll("\\", "-").replace(/[\u0000-\u001f\u007f]/g, "");
  void fetch(result.download_url, { credentials: "same-origin", cache: "no-store" })
    .then(async (response) => {
      if (!response.ok) return;
      const blob = await response.blob();
      const url = URL.createObjectURL(blob);
      try {
        const anchor = document.createElement("a");
        anchor.href = url;
        anchor.download = safeFilename || "export";
        document.body.appendChild(anchor);
        try {
          anchor.click();
        } finally {
          anchor.remove();
        }
      } finally {
        setTimeout(() => URL.revokeObjectURL(url), 0);
      }
    })
    .catch(() => {});
}
