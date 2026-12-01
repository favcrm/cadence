import { useTranslate } from "../../lib/locale";
import { TurnCard, type CardDensity } from "../../ui/TurnCard";
import { openIncomingDelivery } from "../canvas/canvasStore";
import { parseIncomingDeliveryRef } from "../canvas/incomingDelivery";
import type { ThreadEntry } from "./thread";

export function IncomingDeliveryCard({ entry, density = "full" }: { entry: ThreadEntry; density?: CardDensity }) {
  const t = useTranslate();
  const delivery = parseIncomingDeliveryRef(entry.payload);
  if (!delivery) return <p className="text-micro text-ink-500">{t("Incoming delivery unavailable.")}</p>;
  const title = delivery.subject || (delivery.kind === "email" ? t("Incoming email") : t("Incoming webhook"));
  const status = delivery.auth_withheld
    ? t("Evidence withheld")
    : t(delivery.outcome === "unconfirmed" ? "Delivery unconfirmed" : delivery.outcome);
  const tone = delivery.outcome === "refused"
    ? "fail"
    : delivery.auth_withheld || delivery.outcome === "held" || delivery.outcome === "unconfirmed" ? "warn" : "muted";
  return (
    <TurnCard kind="incoming_delivery" className="card chatcard" bodyClassName="chatcard-body" density={density}
      data-kind="incoming_delivery_ref" label={t("Incoming delivery")}
      kindLabel={delivery.kind === "email" ? t("Incoming email") : t("Incoming webhook")}
      subject={<span className="break-words">{title}</span>}
      status={{ text: status, tone }}
      footer={<button type="button" className="btn btn-ghost" onClick={() => openIncomingDelivery(delivery)}>{t("Open delivery")}</button>}>
      <div className="chatcard-line break-words">{t("From")}: {delivery.sender}</div>
      <div className="chatcard-line break-words">{t("Endpoint")}: {delivery.endpoint_slug}{delivery.target_kind && <> · {t(delivery.target_kind)}</>}</div>
      <div className="chatcard-line">{t("View evidence and delivery trace in Canvas")}</div>
    </TurnCard>
  );
}
