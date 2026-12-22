import type { LinkedStagedAttachment } from "./screenServices";
import {
  LINKED_MEDIA_MAX_BYTES,
  LINKED_MEDIA_MAX_IMAGE_BYTES,
  type WhatsAppReplyAvailability,
} from "./screenProtocol";
import {
  classifyLocalAttachment,
  type Outcome,
  type StatusTone,
} from "./whatsappReplyStore";

export interface ReplyStatusInput {
  zh: boolean;
  audioHasCaption: boolean;
  windowClosed: boolean;
  attachError: string | null;
  staleRecipient: boolean;
  sending: boolean;
  resolvingConfirm: boolean;
  locked: boolean;
  attempt: { effectId: string | null; outcome: Outcome } | null;
}

export interface DerivedReplyStatus {
  note: string | null;
  statusTone: StatusTone | undefined;
  statusAlert: boolean;
  canCheckAction: boolean;
  sendSpinning: boolean;
  sendLabel: string;
}

export interface ReplyPlaceholderInput {
  zh: boolean;
  isAudio: boolean;
  text: string;
  windowClosed: boolean;
  overlay: boolean;
  availability: WhatsAppReplyAvailability;
  showCheckingHint: boolean;
}

export function validateLocalAttachment(file: File, zh: boolean): string | null {
  if (file.size < 1) {
    return zh ? "請選擇非空白檔案。" : "Select a non-empty file.";
  }
  const localKind = classifyLocalAttachment(file);
  if (localKind === null) {
    return zh ? "WhatsApp 回覆不支援此檔案格式。" : "That file type is not supported for WhatsApp replies.";
  }
  if (localKind === "image" && file.size > LINKED_MEDIA_MAX_IMAGE_BYTES) {
    return zh ? "圖片大小不得超過 5 MB。" : "Images must be 5 MB or smaller.";
  }
  if (file.size > LINKED_MEDIA_MAX_BYTES) {
    return zh ? "檔案大小不得超過 10 MB。" : "Files must be 10 MB or smaller.";
  }
  return null;
}

export function stageRefusalMessage(code: string | undefined, fallback: string, zh: boolean): string {
  return code === "unsupported_host"
    ? (zh ? "此工作區主機尚未支援附件上傳。" : "Attachment uploads are not supported on this workspace host yet.")
    : code === "payload_too_large"
      ? (zh ? "所選檔案超過大小限制。" : "That attachment exceeds the size limit.")
      : code === "unsupported_media_type"
        ? (zh ? "WhatsApp 回覆不支援此檔案格式。" : "That file type is not supported for WhatsApp replies.")
        : fallback;
}

export function attachmentBadge(attachment: LinkedStagedAttachment | null): string {
  return attachment
    ? attachment.kind === "document"
      ? attachment.mime_type === "application/pdf" ? "PDF" : "DOC"
      : attachment.kind.toUpperCase()
    : "";
}

export function deriveReplyStatus({
  zh,
  audioHasCaption,
  windowClosed,
  attachError,
  staleRecipient,
  sending,
  resolvingConfirm,
  locked,
  attempt,
}: ReplyStatusInput): DerivedReplyStatus {
  const audioNote = audioHasCaption
    ? (zh ? "音訊回覆不可包含說明文字。請清除文字或移除音訊。" : "Audio replies can’t include a caption. Clear the text or remove the audio.")
    : null;
  const windowClosedNote = windowClosed
    ? (zh ? "24 小時自由回覆視窗已關閉，請改用已核准的範本訊息。" : "24-hour free-form reply window is closed. Send an approved template instead.")
    : null;
  const settledAttempt = sending || resolvingConfirm ? null : attempt;
  const note = staleRecipient
    ? (zh ? "未有傳送。請清除草稿並重新開啟對話，以再次核對收件人。" : "Nothing sent. Clear the draft and reopen the conversation to verify the recipient again.")
    : windowClosedNote ?? attachError ?? audioNote
    ?? (settledAttempt?.outcome === "sent" || settledAttempt?.outcome === "accepted" ? null
    : settledAttempt?.outcome === "uncertain" ? (zh ? "未能確認是否已傳送。請檢查狀態，不要重新傳送。" : "Send not confirmed. Check the status; don’t resend this reply.")
    : settledAttempt ? (zh ? "未傳送。請檢查對話及連線後再試。" : "Not sent. Check the conversation and connection before trying again.") : null);
  const statusTone: StatusTone | undefined = staleRecipient || windowClosed || !!attachError || audioHasCaption
    ? "failed"
    : settledAttempt?.outcome === "uncertain" ? "uncertain"
    : settledAttempt?.outcome === "failed" ? "failed" : undefined;
  const statusAlert = staleRecipient || windowClosed || !!attachError || audioHasCaption
    || settledAttempt?.outcome === "uncertain" || settledAttempt?.outcome === "failed";
  const canCheckAction = !windowClosed && !attachError && !audioHasCaption && !sending && !resolvingConfirm && locked;
  const sendSpinning = sending || resolvingConfirm;
  const sendLabel = sending
    ? (zh ? "正在傳送" : "Sending")
    : resolvingConfirm
      ? (zh ? "正在確認傳送狀態" : "Confirming send")
      : (zh ? "傳送" : "Send");
  return { note, statusTone, statusAlert, canCheckAction, sendSpinning, sendLabel };
}

export function replyTextareaPlaceholder({
  zh,
  isAudio,
  text,
  windowClosed,
  overlay,
  availability,
  showCheckingHint,
}: ReplyPlaceholderInput): string {
  const verifyingLabel = zh ? "正在核對收件人…" : "Verifying recipient…";
  return isAudio && text === ""
    ? (zh ? "音訊回覆不可包含說明文字" : "Audio replies can’t include a caption")
    : windowClosed
      ? (zh ? "24 小時自由回覆視窗已關閉" : "24-hour reply window closed")
      : overlay && availability === "blocked"
        ? (zh ? "此對話暫時無法回覆" : "Can’t reply in this conversation")
        : overlay && availability === "checking" && showCheckingHint
          ? verifyingLabel
          : (zh ? "輸入回覆…" : "Write a reply…");
}
