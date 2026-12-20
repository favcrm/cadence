import { useEffect, useMemo, useRef, useState } from "react";
import Button from "../../ui/Button";
import { useLocale } from "../../lib/locale";
import { publicAppAssetUrl, type PublicApp, type PublicScreenshot } from "./publicDirectoryApi";

export function ListingScreenshotsCard({
  assetPin,
  screenshots,
  appTitle,
}: {
  assetPin: Pick<PublicApp, "id" | "version" | "digest">;
  screenshots: PublicScreenshot[];
  appTitle: string;
}) {
  const { t } = useLocale();
  const [failedFiles, setFailedFiles] = useState<string[]>([]);
  const [activeIndex, setActiveIndex] = useState<number | null>(null);
  const dialogRef = useRef<HTMLDialogElement>(null);

  useEffect(() => {
    setFailedFiles([]);
    setActiveIndex(null);
  }, [assetPin.id, assetPin.version, assetPin.digest]);

  const items = useMemo(() => {
    const failed = new Set(failedFiles);
    return screenshots
      .map((shot) => ({
        file: shot.file,
        caption: shot.caption,
        url: publicAppAssetUrl(assetPin, shot.file),
      }))
      .filter((item): item is { file: string; caption: string | undefined; url: string } =>
        Boolean(item.url) && !failed.has(item.file),
      );
  }, [assetPin, screenshots, failedFiles]);

  const clampedIndex = activeIndex !== null && activeIndex >= 0 && activeIndex < items.length
    ? activeIndex
    : null;
  const activeItem = clampedIndex !== null ? items[clampedIndex] : null;

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (activeItem !== null && !dialog.open) dialog.showModal();
    else if (activeItem === null && dialog.open) dialog.close();
  }, [activeItem]);

  useEffect(() => {
    if (clampedIndex === null || items.length < 2) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "ArrowLeft") {
        e.preventDefault();
        setActiveIndex((prev) => (prev === null ? null : (prev - 1 + items.length) % items.length));
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        setActiveIndex((prev) => (prev === null ? null : (prev + 1) % items.length));
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [clampedIndex, items.length]);

  if (items.length === 0) return null;

  const markFailed = (file: string) => {
    setFailedFiles((prev) => (prev.includes(file) ? prev : [...prev, file]));
  };

  return (
    <section className="card pub-card">
      <h2>{t("Screenshots")}</h2>
      <div className="pub-shots-grid">
        {items.map((item, idx) => (
          <figure key={item.file} className="pub-shot">
            <button
              type="button"
              className="pub-shot-trigger"
              aria-label={item.caption
                ? `${t("Enlarge screenshot")}: ${item.caption}`
                : t("Enlarge screenshot")}
              onClick={() => setActiveIndex(idx)}
            >
              <img
                src={item.url}
                alt={item.caption ?? `${appTitle} (${idx + 1})`}
                loading="lazy"
                decoding="async"
                onError={() => markFailed(item.file)}
              />
            </button>
            {item.caption && <figcaption>{item.caption}</figcaption>}
          </figure>
        ))}
      </div>
      <dialog
        ref={dialogRef}
        className="pub-lightbox"
        aria-label={activeItem?.caption ?? t("Screenshots")}
        onCancel={(e) => {
          e.preventDefault();
          setActiveIndex(null);
        }}
        onClick={(e) => {
          if (e.target === e.currentTarget) setActiveIndex(null);
        }}
      >
        {activeItem && clampedIndex !== null && (
          <div className="pub-lightbox-frame">
            <div className="pub-lightbox-head">
              <div className="pub-lightbox-meta">
                {items.length > 1 && (
                  <span className="pub-lightbox-counter">
                    {t("Preview {index} of {total}")
                      .replace("{index}", String(clampedIndex + 1))
                      .replace("{total}", String(items.length))}
                  </span>
                )}
                {activeItem.caption && <p className="pub-lightbox-caption">{activeItem.caption}</p>}
              </div>
              <div className="pub-lightbox-controls">
                {items.length > 1 && (
                  <>
                    <Button
                      size="sm"
                      onClick={() => setActiveIndex((clampedIndex - 1 + items.length) % items.length)}
                      aria-label={t("Previous screenshot")}
                    >
                      {t("Previous screenshot")}
                    </Button>
                    <Button
                      size="sm"
                      onClick={() => setActiveIndex((clampedIndex + 1) % items.length)}
                      aria-label={t("Next screenshot")}
                    >
                      {t("Next screenshot")}
                    </Button>
                  </>
                )}
                <Button size="sm" onClick={() => setActiveIndex(null)}>
                  {t("Close preview")}
                </Button>
              </div>
            </div>
            <div className="pub-lightbox-stage">
              <img
                src={activeItem.url}
                alt={activeItem.caption ?? `${appTitle} (${clampedIndex + 1})`}
              />
            </div>
          </div>
        )}
      </dialog>
    </section>
  );
}
