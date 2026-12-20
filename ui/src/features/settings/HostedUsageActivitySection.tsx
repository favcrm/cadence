import { useState, type Dispatch, type SetStateAction } from "react";
import Button from "../../ui/Button";
import { formatUsagePercent, type HostedBillingDailyUsage, type HostedBillingUsageRow } from "./accountDisplay";

export interface HostedUsageActivitySectionProps {
  dailyList: HostedBillingDailyUsage[];
  combinedLogRows: HostedBillingUsageRow[];
  currentCursor: string | null;
  loadingMoreUsage: boolean;
  logPage: number;
  onLogPageChange: Dispatch<SetStateAction<number>>;
  onLoadOlderUsagePage: () => Promise<void>;
  numLocale: string;
  t: (english: string) => string;
}

export function HostedUsageActivitySection({
  dailyList,
  combinedLogRows,
  currentCursor,
  loadingMoreUsage,
  logPage,
  onLogPageChange,
  onLoadOlderUsagePage,
  numLocale,
  t,
}: HostedUsageActivitySectionProps) {
  const [usageTab, setUsageTab] = useState<"daily" | "log" | "events" | null>(null);
  const [selectedDay, setSelectedDay] = useState<string | null>(null);
  const [hoverDay, setHoverDay] = useState<string | null>(null);
  const [dailyPage, setDailyPage] = useState(1);

  const activeTab: "daily" | "log" | "events" = usageTab ?? (dailyList.length > 0 ? "daily" : "log");

  const dailyReversed = [...dailyList].reverse();
  const filteredDaily = selectedDay ? dailyReversed.filter((d) => d.date === selectedDay) : dailyReversed;
  const dailyPageSize = 7;
  const dailyTotalPages = Math.max(1, Math.ceil(filteredDaily.length / dailyPageSize));
  const safeDailyPage = Math.min(dailyPage, dailyTotalPages);
  const visibleDaily = filteredDaily.slice((safeDailyPage - 1) * dailyPageSize, safeDailyPage * dailyPageSize);

  const filteredLog = selectedDay ? combinedLogRows.filter((row) => row.date.slice(0, 10) === selectedDay) : combinedLogRows;
  const logPageSize = 8;
  const loadedLogPages = Math.max(1, Math.ceil(filteredLog.length / logPageSize));
  const safeLogPage = Math.min(logPage, loadedLogPages);
  const visibleLog = filteredLog.slice((safeLogPage - 1) * logPageSize, safeLogPage * logPageSize);
  const milestoneRows = combinedLogRows.filter((row) => row.kind !== "charge");

  const sourceLabel = (src: "monthly" | "extra" | "mixed") =>
    src === "extra" ? t("Extra usage") : src === "mixed" ? t("Monthly + Extra") : t("Monthly plan");

  const maxChartPct = Math.max(0.1, ...dailyList.map((d) => d.totalPercent));
  const inspectDay = hoverDay ?? selectedDay;
  const inspectedObj = inspectDay ? dailyList.find((d) => d.date === inspectDay) : null;
  const totalChartPct = dailyList.reduce((acc, d) => acc + d.totalPercent, 0).toFixed(1);

  return (
    <section className="account-usage" aria-labelledby="account-usage-title">
      <div className="account-section-heading">
        <div className="billing-head-left">
          <h2 id="account-usage-title">{t("Usage activity")}</h2>
          {selectedDay && activeTab !== "events" && (
            <button
              type="button"
              className="billing-filter-chip"
              data-testid="billing-day-filter"
              onClick={() => { setSelectedDay(null); setDailyPage(1); onLogPageChange(1); }}
            >
              {t("Filtered: {date} ×").replace("{date}", selectedDay)}
            </button>
          )}
        </div>
        <div className="billing-usage-controls">
          <div className="billing-interval-toggle" role="group" aria-label={t("Usage activity")}>
            {(["daily", "log", "events"] as const).map((tabKey) => (
              <button
                key={tabKey}
                type="button"
                className="billing-interval-btn"
                aria-pressed={activeTab === tabKey}
                data-usage-tab={tabKey}
                onClick={() => { setUsageTab(tabKey); setDailyPage(1); onLogPageChange(1); }}
              >
                {tabKey === "daily" ? t("Daily summary") : tabKey === "log" ? t("Activity log") : t("Billing events")}
              </button>
            ))}
          </div>
        </div>
      </div>

      {activeTab !== "events" && dailyList.length > 0 && (
        <div className="card billing-chart-card" data-testid="billing-usage-chart">
          <div className="billing-chart-head">
            <div className="billing-chart-title">
              <strong>{t("14-day usage: {pct}%").replace("{pct}", totalChartPct)}</strong>
              <span className="billing-chart-readout">
                {inspectedObj
                  ? `${inspectedObj.date} · ${t("{count} runs").replace("{count}", String(inspectedObj.runCount))} · ${formatUsagePercent(inspectedObj.totalPercent) ?? "0.0%"}`
                  : t("Click any day bar to filter")}
              </span>
            </div>
            <div className="billing-chart-legend">
              <span className="billing-legend-item">
                <span className="billing-swatch" data-kind="included" aria-hidden="true" />
                {t("Monthly plan")}
              </span>
              <span className="billing-legend-item">
                <span className="billing-swatch" data-kind="refill" aria-hidden="true" />
                {t("Extra usage")}
              </span>
            </div>
          </div>
          <div className="billing-bars-grid" role="group" aria-label={t("14-day daily usage")}>
            {dailyList.map((day) => {
              const hPct = Math.max(10, Math.round((day.totalPercent / maxChartPct) * 100));
              const extraH = day.source === "extra" ? hPct : day.source === "mixed" ? Math.max(5, Math.round(hPct / 2)) : 0;
              const monthlyH = hPct - extraH;
              return (
                <button
                  key={day.date}
                  type="button"
                  className="billing-bar-btn"
                  data-chart-day={day.date}
                  aria-pressed={selectedDay === day.date}
                  title={`${day.date} · ${day.runCount} runs · ${formatUsagePercent(day.totalPercent) ?? "0.0%"}`}
                  onMouseEnter={() => setHoverDay(day.date)}
                  onMouseLeave={() => setHoverDay(null)}
                  onClick={() => { setSelectedDay((prev) => (prev === day.date ? null : day.date)); setDailyPage(1); onLogPageChange(1); }}
                >
                  <span className="billing-bar-col">
                    {extraH > 0 && <span className="billing-bar-extra" style={{ height: `${extraH}%` }} />}
                    {monthlyH > 0 && <span className="billing-bar-monthly" style={{ height: `${monthlyH}%` }} />}
                  </span>
                  <span className="billing-bar-day">{day.date.slice(8)}</span>
                </button>
              );
            })}
          </div>
        </div>
      )}

      {activeTab === "daily" ? (
        visibleDaily.length === 0 ? (
          <div className="account-state">{t("No recent usage to show.")}</div>
        ) : (
          <div className="card account-usage-table">
            <table>
              <caption className="sr-only">{t("Daily workspace usage summary")}</caption>
              <thead>
                <tr>
                  <th scope="col">{t("Date")}</th>
                  <th scope="col">{t("Activity")}</th>
                  <th scope="col">{t("Source")}</th>
                  <th scope="col">{t("% of monthly allowance")}</th>
                </tr>
              </thead>
              <tbody>
                {visibleDaily.map((day) => {
                  const barW = Math.min(100, Math.round((day.totalPercent / maxChartPct) * 100));
                  return (
                    <tr key={day.date}>
                      <td><time dateTime={day.date}>{day.date}</time></td>
                      <td>
                        <div className="billing-activity-cell">
                          <div className="billing-activity-top">
                            <span>{t("{count} runs").replace("{count}", String(day.runCount))}</span>
                            <button
                              type="button"
                              className="billing-view-runs"
                              onClick={() => {
                                setSelectedDay(day.date);
                                setUsageTab("log");
                                onLogPageChange(1);
                              }}
                            >
                              {t("View runs")}
                            </button>
                          </div>
                          {day.models.length > 0 && (
                            <div className="billing-model-chips">
                              {day.models.map((m) => (
                                <span key={m} className="billing-model-chip">{m}</span>
                              ))}
                            </div>
                          )}
                        </div>
                      </td>
                      <td>
                        <span className="billing-source-pill" data-source={day.source}>
                          {sourceLabel(day.source)}
                        </span>
                      </td>
                      <td>
                        <span className="billing-share-cell">
                          <span className="billing-inline-track" aria-hidden="true">
                            <span className="billing-inline-fill" data-source={day.source} style={{ width: `${barW}%` }} />
                          </span>
                          <span>{formatUsagePercent(day.totalPercent) ?? "0.0%"}</span>
                        </span>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
            <div className="billing-pagination" data-testid="billing-pagination">
              <span>{t("Page {page} of {total}").replace("{page}", String(safeDailyPage)).replace("{total}", String(dailyTotalPages))}</span>
              <div className="billing-pagination-controls">
                <Button size="sm" disabled={safeDailyPage <= 1} onClick={() => setDailyPage((p) => Math.max(1, p - 1))}>{t("Previous")}</Button>
                <Button size="sm" disabled={safeDailyPage >= dailyTotalPages} onClick={() => setDailyPage((p) => Math.min(dailyTotalPages, p + 1))}>{t("Next")}</Button>
              </div>
            </div>
          </div>
        )
      ) : activeTab === "events" ? (
        milestoneRows.length === 0 ? (
          <div className="account-state">{t("No billing events to show.")}</div>
        ) : (
          <div className="card account-usage-table">
            <table>
              <caption className="sr-only">{t("Billing milestones")}</caption>
              <thead>
                <tr>
                  <th scope="col">{t("Date")}</th>
                  <th scope="col">{t("Event")}</th>
                  <th scope="col">{t("Source")}</th>
                  <th scope="col">{t("Outcome")}</th>
                </tr>
              </thead>
              <tbody>
                {milestoneRows.map((row, idx) => {
                  const src = row.source ?? (row.kind === "grant" ? "monthly" : "extra");
                  return (
                    <tr key={`${row.date}-${idx}`}>
                      <td><time dateTime={row.date}>{row.date.slice(0, 10)}</time></td>
                      <td>{row.description}</td>
                      <td>
                        <span className="billing-source-pill" data-source={src}>
                          {sourceLabel(src)}
                        </span>
                      </td>
                      <td>
                        <span className="billing-status-pill" data-tone={row.kind === "grant" ? "ok" : "info"}>
                          {row.kind === "credit" ? t("Refill added") : row.kind === "grant" ? t("Cycle reset") : t("Adjustment")}
                        </span>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )
      ) : visibleLog.length === 0 ? (
        <div className="account-state">{t("No recent usage to show.")}</div>
      ) : (
        <div className="card account-usage-table">
          <table>
            <caption className="sr-only">{t("Recent account usage")}</caption>
            <thead>
              <tr>
                <th scope="col">{t("Time")}</th>
                <th scope="col">{t("Model / Feature")}</th>
                <th scope="col">{t("Source")}</th>
                <th scope="col">{t("% of monthly allowance")}</th>
              </tr>
            </thead>
            <tbody>
              {visibleLog.map((row, index) => {
                const share =
                  row.kind === "charge" ? (formatUsagePercent(row.usagePercent) ?? "—")
                  : row.kind === "credit" ? t("Refill added")
                  : row.kind === "grant" ? t("Cycle reset")
                  : t("Adjustment");
                const src = row.source ?? (row.kind === "grant" ? "monthly" : "extra");
                return (
                  <tr key={`${row.date}-${index}`}>
                    <td>
                      <time dateTime={row.date}>
                        {new Date(row.date).toLocaleString(numLocale, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" })}
                      </time>
                    </td>
                    <td>{row.model ? `${row.model} · ${row.description}` : row.description}</td>
                    <td>
                      <span className="billing-source-pill" data-source={src}>
                        {sourceLabel(src)}
                      </span>
                    </td>
                    <td>{share}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          <div className="billing-pagination" data-testid="billing-pagination">
            <span>{t("Page {page}").replace("{page}", String(safeLogPage))}</span>
            <div className="billing-pagination-controls">
              <Button size="sm" disabled={safeLogPage <= 1} onClick={() => onLogPageChange((p) => Math.max(1, p - 1))}>{t("Previous")}</Button>
              <Button
                size="sm"
                loading={loadingMoreUsage}
                disabled={safeLogPage >= loadedLogPages && !currentCursor}
                onClick={() => { if (safeLogPage < loadedLogPages) onLogPageChange((p) => p + 1); else if (currentCursor) void onLoadOlderUsagePage(); }}
              >
                {t("Next")}
              </Button>
            </div>
          </div>
        </div>
      )}
    </section>
  );
}
