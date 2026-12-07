import {
  formatCredits,
  formatUsdFromMinor,
  formatUsdFromScaled,
  safeStripeCheckoutUrl,
} from "./accountDisplay";

export { formatCredits, formatUsdFromMinor, formatUsdFromScaled, safeStripeCheckoutUrl };

export type SeatPoolProvider = "stripe" | "apple" | "google" | "none" | "unknown";
export type SeatPoolBillingStatus = "active" | "past_due" | "trial" | "inactive" | "none" | "unknown";
export type SeatPoolBlockedCode =
  | "billing_past_due"
  | "billing_required"
  | "seat_limit_reached"
  | "no_available_seats";

export interface SeatPool {
  planId: string | null;
  planLabel: string | null;
  provider: SeatPoolProvider;
  billingStatus: SeatPoolBillingStatus;
  includedSeats: number | null;
  paidAddonSeats: number;
  totalSeats: number | null;
  activeMembers: number;
  pendingInvites: number;
  availableSeats: number | null;
  canBuySeats: boolean;
  seatUnitAmount: string | null;
  seatUnitCredit: string | null;
  seatPeriod: "month" | "year" | null;
  scheduledReductionSeats: number | null;
  pooledMonthlyCredits: string | null;
  blockedCode: SeatPoolBlockedCode | null;
}

export type SeatChangeStatus = "previewed" | "completed" | "requires_action" | "scheduled";

export interface SeatChangeResult {
  operationId: string;
  status: SeatChangeStatus;
  fromQuantity: number;
  toQuantity: number;
  chargeNowMinor: number | null;
  proratedCredit: string | null;
  seatUnitAmount: string | null;
  seatUnitCredit: string | null;
  newMonthlyTotal: string | null;
  newMonthlyCredits: string | null;
  invoiceId: string | null;
  hostedInvoiceUrl: string | null;
  scheduleId: string | null;
  effectiveAt: number | null;
}

const SCALED_DECIMAL_RE = /^(?:0|[1-9]\d*)(?:\.\d+)?$/;

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function asNonNegativeInt(value: unknown): number | null {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : null;
}

function asPositiveIntOrNull(value: unknown): number | null | undefined {
  if (value === null) return null;
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : undefined;
}

function asNonNegativeIntOrNull(value: unknown): number | null | undefined {
  if (value === null) return null;
  return asNonNegativeInt(value) ?? undefined;
}

function asNullableString(value: unknown): string | null | undefined {
  if (value === null) return null;
  return typeof value === "string" ? value : undefined;
}

function asNullableScaledDecimal(value: unknown): string | null | undefined {
  if (value === null) return null;
  return typeof value === "string" && SCALED_DECIMAL_RE.test(value) ? value : undefined;
}

function parseProvider(value: unknown): SeatPoolProvider | null {
  return value === "stripe" ||
    value === "apple" ||
    value === "google" ||
    value === "none" ||
    value === "unknown"
    ? value
    : null;
}

function parseBillingStatus(value: unknown): SeatPoolBillingStatus | null {
  return value === "active" ||
    value === "past_due" ||
    value === "trial" ||
    value === "inactive" ||
    value === "none" ||
    value === "unknown"
    ? value
    : null;
}

function parseBlockedCode(value: unknown): SeatPoolBlockedCode | null | undefined {
  if (value === null) return null;
  return value === "billing_past_due" ||
    value === "billing_required" ||
    value === "seat_limit_reached" ||
    value === "no_available_seats"
    ? value
    : undefined;
}

/**
 * Strictly parse `GET /api/team/seat-pool` payload. Returns `null` if missing
 * or unexpected so older backends degrade without breaking `/settings/members`.
 */
export function parseSeatPool(payload: unknown): SeatPool | null {
  if (!isRecord(payload) || !isRecord(payload.seatPool)) return null;
  const raw = payload.seatPool;
  const planId = asNullableString(raw.planId);
  const planLabel = asNullableString(raw.planLabel);
  const provider = parseProvider(raw.provider);
  const billingStatus = parseBillingStatus(raw.billingStatus);
  const includedSeats = asPositiveIntOrNull(raw.includedSeats);
  const paidAddonSeats = asNonNegativeInt(raw.paidAddonSeats);
  const totalSeats = asPositiveIntOrNull(raw.totalSeats);
  const activeMembers = asNonNegativeInt(raw.activeMembers);
  const pendingInvites = asNonNegativeInt(raw.pendingInvites);
  const availableSeats = asNonNegativeIntOrNull(raw.availableSeats);
  const seatUnitAmount = asNullableScaledDecimal(raw.seatUnitAmount);
  const seatUnitCredit = asNullableScaledDecimal(raw.seatUnitCredit);
  const seatPeriod =
    raw.seatPeriod === null ? null : raw.seatPeriod === "month" || raw.seatPeriod === "year" ? raw.seatPeriod : undefined;
  const scheduledReductionSeats = asNonNegativeIntOrNull(raw.scheduledReductionSeats);
  const pooledMonthlyCredits = asNullableScaledDecimal(raw.pooledMonthlyCredits);
  const blockedCode = parseBlockedCode(raw.blockedCode);

  if (
    planId === undefined ||
    planLabel === undefined ||
    !provider ||
    !billingStatus ||
    includedSeats === undefined ||
    paidAddonSeats === null ||
    totalSeats === undefined ||
    activeMembers === null ||
    pendingInvites === null ||
    availableSeats === undefined ||
    typeof raw.canBuySeats !== "boolean" ||
    seatUnitAmount === undefined ||
    seatUnitCredit === undefined ||
    seatPeriod === undefined ||
    scheduledReductionSeats === undefined ||
    pooledMonthlyCredits === undefined ||
    blockedCode === undefined
  ) {
    return null;
  }

  return {
    planId,
    planLabel,
    provider,
    billingStatus,
    includedSeats,
    paidAddonSeats,
    totalSeats,
    activeMembers,
    pendingInvites,
    availableSeats,
    canBuySeats: raw.canBuySeats,
    seatUnitAmount,
    seatUnitCredit,
    seatPeriod,
    scheduledReductionSeats,
    pooledMonthlyCredits,
    blockedCode,
  };
}

/** Strictly parse `POST /api/account/billing/seats/{preview,confirm,reduce}` receipt. */
export function parseSeatChangeResult(payload: unknown): SeatChangeResult {
  if (!isRecord(payload)) throw new Error("unexpected seat change answer");
  const status = payload.status;
  if (
    typeof payload.operationId !== "string" ||
    payload.operationId.length === 0 ||
    (status !== "previewed" && status !== "completed" && status !== "requires_action" && status !== "scheduled")
  ) {
    throw new Error("unexpected seat change status");
  }
  const fromQuantity = asNonNegativeInt(payload.fromQuantity);
  const toQuantity = asNonNegativeInt(payload.toQuantity);
  const chargeNowMinor = asNonNegativeIntOrNull(payload.chargeNowMinor);
  const proratedCredit = asNullableScaledDecimal(payload.proratedCredit);
  const seatUnitAmount = asNullableScaledDecimal(payload.seatUnitAmount);
  const seatUnitCredit = asNullableScaledDecimal(payload.seatUnitCredit);
  const newMonthlyTotal = asNullableScaledDecimal(payload.newMonthlyTotal);
  const newMonthlyCredits = asNullableScaledDecimal(payload.newMonthlyCredits);
  const invoiceId = asNullableString(payload.invoiceId);
  const hostedInvoiceUrl = asNullableString(payload.hostedInvoiceUrl);
  const scheduleId = asNullableString(payload.scheduleId);
  const effectiveAt = asNonNegativeIntOrNull(payload.effectiveAt);

  if (
    fromQuantity === null ||
    toQuantity === null ||
    chargeNowMinor === undefined ||
    proratedCredit === undefined ||
    seatUnitAmount === undefined ||
    seatUnitCredit === undefined ||
    newMonthlyTotal === undefined ||
    newMonthlyCredits === undefined ||
    invoiceId === undefined ||
    hostedInvoiceUrl === undefined ||
    scheduleId === undefined ||
    effectiveAt === undefined
  ) {
    throw new Error("unexpected seat change receipt");
  }

  return {
    operationId: payload.operationId,
    status,
    fromQuantity,
    toQuantity,
    chargeNowMinor,
    proratedCredit,
    seatUnitAmount,
    seatUnitCredit,
    newMonthlyTotal,
    newMonthlyCredits,
    invoiceId,
    hostedInvoiceUrl,
    scheduleId,
    effectiveAt,
  };
}

/** Minimum paid add-on seats required to cover active members and pending invites. */
export function minimumAddonSeats(pool: SeatPool): number {
  const occupied = pool.activeMembers + pool.pendingInvites;
  const included = pool.includedSeats ?? 1;
  return Math.max(0, occupied - included);
}

/** Used seat percentage (clamped 0..100) for summary progress meters. */
export function seatPoolUsagePercent(pool: SeatPool): number {
  if (pool.totalSeats === null || pool.totalSeats <= 0) return 0;
  const occupied = pool.activeMembers + pool.pendingInvites;
  return Math.max(0, Math.min(100, Math.round((occupied / pool.totalSeats) * 100)));
}
