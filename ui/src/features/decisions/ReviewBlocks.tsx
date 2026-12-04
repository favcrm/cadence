import { Fragment, useState } from "react";
import { isolate } from "./stagedWrite";
import type { ReviewBlock, ReviewCell, ReviewField, ReviewTone } from "./reviewBlockModel";

type Say = (english: string) => string;

const B = ({ children }: { children: string }) => <bdi>{isolate(children)}</bdi>;

function toneClass(tone?: ReviewTone): string {
  if (tone === "ok") return "dx-rb-tone-ok";
  if (tone === "fail") return "dx-rb-tone-fail";
  if (tone === "warn") return "dx-rb-tone-warn";
  return "";
}

function renderCellValue(cell: ReviewCell | undefined) {
  if (!cell || cell.display === null) {
    return <span className="dx-none">—</span>;
  }
  const cls = [
    cell.kind === "code" ? "dx-rb-code" : "",
    cell.isNum ? "num" : "",
    toneClass(cell.tone),
  ]
    .filter(Boolean)
    .join(" ");
  if (cell.kind === "badge") {
    return (
      <span className="dx-domain-chip">
        <B>{cell.display}</B>
      </span>
    );
  }
  return (
    <span className={cls || undefined}>
      <B>{cell.display}</B>
    </span>
  );
}

function RawDetailGrid({ fields, t }: { fields: ReviewField[]; t: Say }) {
  return (
    <div className="dx-rb-detail-grid">
      {fields.map((f, idx) => (
        <div className="dx-rb-detail-item" key={`${idx}:${f.key}`}>
          <span className="dx-rb-detail-k">
            <B>{f.label}</B>:
          </span>{" "}
          {f.value === null ? (
            <span className="dx-rb-detail-v dx-none">{t("null")}</span>
          ) : (
            <span className={`dx-rb-detail-v ${f.kind === "code" || f.kind === "money" || f.kind === "number" ? "dx-rb-code" : ""} ${toneClass(f.tone)}`}>
              <B>{f.value}</B>
            </span>
          )}
        </div>
      ))}
    </div>
  );
}

function RecordCardBlock({ block, t }: { block: Extract<ReviewBlock, { kind: "record_card" }>; t: Say }) {
  const [showAll, setShowAll] = useState(false);
  const hasDiff = block.fields.some((f) => f.before !== undefined);

  return (
    <section className="dx-rb-group" aria-label={block.heading}>
      <div className="dx-rb-group-head">
        <h4 className="rv-h m-0"><B>{block.heading}</B></h4>
        {block.hiddenFields.length > 0 && (
          <button
            type="button"
            className="lnk"
            aria-expanded={showAll}
            onClick={() => setShowAll((v) => !v)}
          >
            {showAll
              ? t("Hide all fields")
              : t("Show all fields ({n})").replace("{n}", String(block.hiddenFields.length))}
          </button>
        )}
      </div>
      <div className="dx-kv-card dx-rb-card">
        <div className="dx-rb-card-top">
          <strong className="dx-rb-card-title">
            <B>{block.title}</B>
          </strong>
          {block.id && (
            <span className="dx-id">
              <B>{block.id}</B>
            </span>
          )}
        </div>

        {block.fields.length > 0 &&
          (hasDiff ? (
            <dl className="dx-chg">
              {block.fields.map((f, i) => (
                <div className="dx-row" key={`${i}:${f.key}`}>
                  <dt><B>{f.label}</B></dt>
                  <dd>
                    {f.before !== undefined && (
                      <>
                        {f.before === null ? <span className="dx-was">—</span> : <span className="dx-was"><B>{f.before}</B></span>}{" "}
                        <span aria-hidden="true">→</span>{" "}
                      </>
                    )}
                    {f.value === null ? (
                      <em className="dx-none">{t("(cleared)")}</em>
                    ) : (
                      <span className={`dx-now ${f.kind === "money" || f.kind === "number" ? "num" : ""} ${toneClass(f.tone)}`}>
                        <B>{f.value}</B>
                      </span>
                    )}
                  </dd>
                </div>
              ))}
            </dl>
          ) : (
            <div className="dx-rb-meta-strip">
              {block.fields.map((f, i) => (
                <span className="dx-rb-meta-item" key={`${i}:${f.key}`}>
                  <span className="dx-rb-meta-k"><B>{f.label}</B>:</span>{" "}
                  <span className={`dx-rb-meta-v ${f.kind === "money" || f.kind === "number" ? "num" : ""} ${toneClass(f.tone)}`}>
                    <B>{f.value ?? "—"}</B>
                  </span>
                </span>
              ))}
            </div>
          ))}

        {showAll && block.hiddenFields.length > 0 && (
          <div className="dx-rb-card-all">
            <RawDetailGrid fields={block.hiddenFields} t={t} />
          </div>
        )}
      </div>
    </section>
  );
}

function RecordTableBlock({ block, t }: { block: Extract<ReviewBlock, { kind: "record_table" }>; t: Say }) {
  const [showAllCols, setShowAllCols] = useState(false);
  const [expandedRows, setExpandedRows] = useState<Record<number, boolean>>({});
  const cols = showAllCols ? block.allColumns : block.columns;

  const toggleRow = (idx: number) => {
    setExpandedRows((prev) => ({ ...prev, [idx]: !prev[idx] }));
  };

  const footerAmtIdx = cols.findIndex((c) => c.kind === "money" || c.key.endsWith("_minor"));
  const footerLabelSpan = footerAmtIdx >= 0 ? footerAmtIdx + 1 : cols.length;
  const footerTrailingSpan = footerAmtIdx >= 0 ? cols.length - footerAmtIdx : 0;

  return (
    <section className="dx-rb-group" aria-label={block.heading}>
      <div className="dx-rb-group-head">
        <div className="dx-rb-title-wrap">
          <h4 className="rv-h m-0"><B>{block.heading}</B></h4>
          <span className="dx-rb-count-badge num">
            {(block.rowCount === 1 ? t("{n} row") : t("{n} rows")).replace("{n}", String(block.rowCount))}
          </span>
        </div>
        {block.hiddenColumnCount > 0 && (
          <button
            type="button"
            className="lnk"
            aria-pressed={showAllCols}
            onClick={() => setShowAllCols((v) => !v)}
          >
            {showAllCols
              ? t("Compact columns")
              : t("Show all fields ({n} hidden)").replace("{n}", String(block.hiddenColumnCount))}
          </button>
        )}
      </div>

      <div className="dx-rb-table-shell">
        {block.shared.length > 0 && (
          <div className="dx-rb-shared" aria-label={t("Shared fields")}>
            <span className="dx-rb-shared-tag">{t("Shared")}</span>
            {block.shared.map((f, i) => (
              <span className="dx-rb-meta-item" key={`${i}:${f.key}`}>
                <span className="dx-rb-meta-k"><B>{f.label}</B>:</span>{" "}
                <span className={`dx-rb-meta-v ${f.kind === "code" ? "dx-rb-code" : ""}`}>
                  <B>{f.value ?? "—"}</B>
                </span>
              </span>
            ))}
          </div>
        )}

        <div className="dx-rb-table-wrap">
          <table className="dx-rb-table">
            <thead>
              <tr>
                <th className="dx-rb-chev-col" aria-label={t("Details")} />
                {cols.map((col) => (
                  <th key={col.key} className={col.isNum ? "is-num" : undefined}>
                    <B>{col.label}</B>
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {block.rows.map((row, rowIdx) => {
                const open = Boolean(expandedRows[rowIdx]);
                return (
                  <Fragment key={rowIdx}>
                    <tr
                      className="dx-rb-data-row"
                      tabIndex={0}
                      role="button"
                      aria-expanded={open}
                      onClick={() => toggleRow(rowIdx)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" || e.key === " ") {
                          e.preventDefault();
                          toggleRow(rowIdx);
                        }
                      }}
                    >
                      <td className="dx-rb-chev-col">
                        <span className="dx-rb-chev" aria-hidden="true">▸</span>
                      </td>
                      {cols.map((col) => (
                        <td key={col.key} className={col.isNum ? "is-num" : undefined}>
                          {renderCellValue(row.cells[col.key])}
                        </td>
                      ))}
                    </tr>
                    {open && (
                      <tr className="dx-rb-detail-row">
                        <td colSpan={cols.length + 1}>
                          <RawDetailGrid fields={row.allFields} t={t} />
                        </td>
                      </tr>
                    )}
                  </Fragment>
                );
              })}
            </tbody>
            {block.footer && (
              <tfoot>
                <tr>
                  <td colSpan={footerLabelSpan}><B>{block.footer.label}</B></td>
                  <td className={`is-num num ${toneClass(block.footer.tone)}`}>
                    <B>{block.footer.value}</B>
                  </td>
                  {footerTrailingSpan > 1 && <td colSpan={footerTrailingSpan - 1} />}
                </tr>
              </tfoot>
            )}
          </table>
        </div>
      </div>

      {block.omittedCount > 0 && (
        <p className="rv-note m-0">
          {(block.omittedCount === 1
            ? t("{n} additional record not shown in preview. Check Show raw.")
            : t("{n} additional records not shown in preview. Check Show raw.")
          ).replace("{n}", String(block.omittedCount))}
        </p>
      )}
    </section>
  );
}

function TextBlock({ block, t }: { block: Extract<ReviewBlock, { kind: "text" }>; t: Say }) {
  return (
    <section className="dx-rb-group" aria-label={block.label}>
      <h4 className="rv-h m-0"><B>{block.label}</B></h4>
      <div className="dx-kv-card dx-rb-text-card">
        {block.diff && block.before !== undefined && (
          <div className="dx-rb-diff-part">
            <span className="dx-rb-diff-tag">{t("Before")}</span>
            {block.before === null ? (
              <p className="dx-rb-prose dx-none m-0">{t("Empty")}</p>
            ) : (
              <p className="dx-rb-prose dx-was m-0"><B>{block.before}</B></p>
            )}
          </div>
        )}
        <div className="dx-rb-diff-part">
          {block.diff && block.before !== undefined && <span className="dx-rb-diff-tag">{t("After")}</span>}
          {block.value === null ? (
            <p className="dx-rb-prose dx-none m-0">{t("(cleared)")}</p>
          ) : (
            <p className="dx-rb-prose m-0"><B>{block.value}</B></p>
          )}
        </div>
      </div>
    </section>
  );
}

export default function ReviewBlocks({ blocks, t }: { blocks: ReviewBlock[]; t: Say }) {
  return (
    <div className="dx-rb-stack" data-review-blocks="true">
      {blocks.map((block, idx) => {
        if (block.kind === "summary") {
          return (
            <div className="dx-rb-summary" key={`summary:${idx}`}>
              <div className="dx-rb-counts">
                {block.counts.map((c, ci) => (
                  <span key={`${ci}:${c.label}`}>
                    {ci > 0 && <span className="dx-rb-dot-sep"> · </span>}
                    <B>{c.label}</B>
                  </span>
                ))}
              </div>
              {block.badges.length > 0 && (
                <div className="dx-rb-badges">
                  {block.badges.map((b, bi) => (
                    <span
                      key={`${bi}:${b.label}`}
                      className="s-status-pill"
                      data-tone={b.tone === "fail" ? "warn" : b.tone}
                      data-rb-tone={b.tone}
                    >
                      <B>{b.label}</B>
                    </span>
                  ))}
                </div>
              )}
            </div>
          );
        }
        if (block.kind === "record_card") {
          return <RecordCardBlock key={`card:${idx}:${block.heading}`} block={block} t={t} />;
        }
        if (block.kind === "record_table") {
          return <RecordTableBlock key={`table:${idx}:${block.tableKey}`} block={block} t={t} />;
        }
        return <TextBlock key={`text:${idx}:${block.label}`} block={block} t={t} />;
      })}
    </div>
  );
}
