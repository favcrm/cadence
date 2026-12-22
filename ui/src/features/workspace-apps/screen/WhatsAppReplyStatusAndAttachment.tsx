import Button from "../../../ui/Button";
import { formatMediaBytes, type LinkedStagedAttachment } from "./screenServices";
import type { WhatsAppReplyAvailability } from "./screenProtocol";
import type { Recipient, StatusTone } from "./whatsappReplyStore";

export function WhatsAppReplyStatusBanner({
  note,
  statusTone,
  statusAlert,
  canCheckAction,
  checking,
  busy,
  zh,
  onCheck,
}: {
  note: string;
  statusTone: StatusTone | undefined;
  statusAlert: boolean;
  canCheckAction: boolean;
  checking: boolean;
  busy: boolean;
  zh: boolean;
  onCheck: () => void;
}) {
  return <div className="wa-reply-status" data-tone={statusTone}>
    <p role={statusAlert ? "alert" : "status"}>
      <span>{note}</span>
    </p>
    {canCheckAction && <Button size="sm" loading={checking} disabled={busy} onClick={onCheck}>
      {zh ? "檢查狀態" : "Check status"}
    </Button>}
  </div>;
}

export function WhatsAppReplyRecipientBar({
  recipient,
  group,
  hasAnnounceAvailability,
  availability,
  showCheckingHint,
  zh,
}: {
  recipient: Recipient | null | undefined;
  group: boolean;
  hasAnnounceAvailability: boolean;
  availability: WhatsAppReplyAvailability;
  showCheckingHint: boolean;
  zh: boolean;
}) {
  const verifyingLabel = zh ? "正在核對收件人…" : "Verifying recipient…";
  return <p className="wa-reply-to" role={!recipient && !hasAnnounceAvailability ? "status" : undefined}>
    {recipient ? <>{zh ? "收件人：" : "To: "}<bdi>{recipient.label || (group ? (zh ? "WhatsApp 群組" : "WhatsApp group") : (zh ? "未有電話號碼" : "Phone not available"))}</bdi>
      {recipient.reference && <> · {zh ? "對話編號：" : "Chat ID: "}<bdi>{recipient.reference}</bdi></>}</>
      : hasAnnounceAvailability ? (zh ? "WhatsApp 回覆" : "WhatsApp reply")
      : availability === "checking" ? (showCheckingHint ? <span className="wa-reply-hint-busy"><span className="wa-reply-spinner" aria-hidden="true" />{verifyingLabel}</span> : (zh ? "WhatsApp 回覆" : "WhatsApp reply"))
      : (zh ? "此對話暫時無法回覆，你仍可查看訊息。" : "Replies are unavailable for this chat. You can still read messages.")}
  </p>;
}

export function WhatsAppReplyAttachmentCard({
  attachment,
  previewUrl,
  badge,
  canRemove,
  zh,
  onRemove,
}: {
  attachment: LinkedStagedAttachment;
  previewUrl: string | null;
  badge: string;
  canRemove: boolean;
  zh: boolean;
  onRemove: () => void;
}) {
  return <div className="wa-reply-attachment">
    {previewUrl
      ? <img className="wa-reply-thumb" src={previewUrl} alt={attachment.file_name ?? attachment.kind} />
      : <span className="wa-reply-badge" aria-hidden="true">{badge}</span>}
    <span className="wa-reply-att-meta">
      <span className="wa-reply-att-name">{attachment.file_name ?? attachment.kind}</span>
      <span className="wa-reply-att-size">{formatMediaBytes(attachment.byte_length)}</span>
    </span>
    {canRemove && <button type="button" className="wa-reply-att-remove" aria-label={zh ? "移除附件" : "Remove attachment"}
      onClick={onRemove}>×</button>}
  </div>;
}

export function WhatsAppReplyToolbar({
  isOfficial,
  staging,
  readOnly,
  hasAttachment,
  canClearDraft,
  canRetryVerification,
  checking,
  sending,
  resolvingConfirm,
  sendLabel,
  sendSpinning,
  disabled,
  pointerRef,
  zh,
  onAttachClick,
  onClearDraft,
  onRetryVerification,
  onSend,
}: {
  isOfficial: boolean;
  staging: boolean;
  readOnly: boolean;
  hasAttachment: boolean;
  canClearDraft: boolean;
  canRetryVerification: boolean;
  checking: boolean;
  sending: boolean;
  resolvingConfirm: boolean;
  sendLabel: string;
  sendSpinning: boolean;
  disabled: boolean;
  pointerRef: { current: boolean };
  zh: boolean;
  onAttachClick: () => void;
  onClearDraft: () => void;
  onRetryVerification: () => void;
  onSend: () => void;
}) {
  return <div className="app-chat-composer-tools wa-reply-tools">
    {!isOfficial && <button type="button" className="wa-reply-attach" aria-label={zh ? "附加檔案" : "Attach file"}
      data-loading={staging ? "true" : undefined} aria-busy={staging || undefined}
      disabled={readOnly || staging || hasAttachment}
      onClick={onAttachClick}>
      {staging
        ? <span className="wa-reply-spinner" aria-hidden="true" />
        : <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48" /></svg>}
    </button>}
    {canClearDraft && <Button size="sm" variant="ghost" onClick={onClearDraft}>{zh ? "清除草稿" : "Clear draft"}</Button>}
    {canRetryVerification && <Button size="sm" variant="ghost" onClick={onRetryVerification}>{zh ? "重新核對" : "Retry verification"}</Button>}
    <span className="wa-reply-hint" aria-live="polite">
      {staging ? <span className="wa-reply-hint-busy"><span className="wa-reply-spinner" aria-hidden="true" />{zh ? "正在上傳附件…" : "Uploading attachment…"}</span>
        : checking ? (zh ? "正在檢查狀態…" : "Checking status…")
        : sending || resolvingConfirm ? null
        : !readOnly && <span className="wa-reply-shortcut">{zh ? "Enter 傳送 · Shift+Enter 換行" : "Enter to send · Shift+Enter for a new line"}</span>}
    </span>
    <button type="submit" className="wa-reply-send" aria-label={sendLabel}
      data-loading={sendSpinning ? "true" : undefined} aria-busy={sendSpinning || undefined}
      disabled={disabled}
      onPointerDown={e => { pointerRef.current = e.nativeEvent.isTrusted && e.button === 0; }}
      onPointerCancel={() => { pointerRef.current = false; }}
      onClick={e => {
        e.preventDefault();
        const deliberate = e.nativeEvent.isTrusted && (e.detail === 0 || pointerRef.current);
        pointerRef.current = false;
        if (deliberate) onSend();
      }}>
      {sendSpinning
        ? <span className="wa-reply-spinner" aria-hidden="true" />
        : <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="M12 19V5m-6 6 6-6 6 6" /></svg>}
    </button>
  </div>;
}
