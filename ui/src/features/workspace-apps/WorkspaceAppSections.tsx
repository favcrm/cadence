import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import Select from "../../ui/Select";
import DrawerShell from "../app-shell/shared/DrawerShell";
import { ImageReceiptPanel, imageSubject, type VerifiedImage } from "./ImageReceiptPanel";
import { plainTitle, statusText, statusTone } from "./presentation";
import { retainedRequest } from "./requests";
import {
  workspaceApps,
  type AppEffect,
  type TextArtifact,
  type WorkspaceOutbox,
  type WorkspaceRun,
} from "./workspaceApps";

export interface PostRunDrawerProps {
  installId: string;
  run: WorkspaceRun;
  isImageRun: boolean;
  canWrite: boolean;
  busy: boolean;
  actionError: string | null;
  verifiedImage: VerifiedImage | null;
  onVerifiedImage: (image: VerifiedImage | null) => void;
  selectedArtifact: string;
  onSelectArtifact: (artifactId: string) => void;
  artifact: TextArtifact | null;
  artifactLoading: boolean;
  artifactError: string | null;
  runEffects: AppEffect[];
  selectedEffect: AppEffect | null;
  onSelectEffect: (effectId: string) => void;
  onEffectStaged: (effectId: string) => void;
  outbox: WorkspaceOutbox | null;
  outboxError: string | null;
  mutate: (work: () => Promise<void>) => Promise<void>;
  onDenied: () => void;
  onClose: () => void;
}

export function PostRunDrawer({
  installId,
  run,
  isImageRun,
  canWrite,
  busy,
  actionError,
  verifiedImage,
  onVerifiedImage,
  selectedArtifact,
  onSelectArtifact,
  artifact,
  artifactLoading,
  artifactError,
  runEffects,
  selectedEffect,
  onSelectEffect,
  onEffectStaged,
  outbox,
  outboxError,
  mutate,
  onDenied,
  onClose,
}: PostRunDrawerProps) {
  const t = useTranslate();
  const postTitle = plainTitle(run.snapshot.inputs, run.snapshot.workflow.title);
  const imageQuote = run.snapshot.quotes?.image;
  const imagePlanPriced = !!(run.snapshot.source?.receipt_id && run.snapshot.source.post.id
    && run.snapshot.capabilities?.image?.digest && imageQuote?.schema === 1
    && imageQuote.currency === "USD" && imageQuote.units === 1
    && Number.isSafeInteger(imageQuote.unit_price_micros) && imageQuote.unit_price_micros > 0
    && imageQuote.total_price_micros === imageQuote.unit_price_micros
    && typeof imageQuote.price_revision === "string" && imageQuote.price_revision.length > 0);
  return (
    <DrawerShell
      key={run.id}
      kind="post-run"
      scrim="board"
      modal
      trapFocus
      size="lg"
      preventClose={busy}
      label={postTitle}
      title={postTitle}
      closeLabel={t("Close {title}").replace("{title}", () => postTitle)}
      onClose={onClose}
    >
      <div className="wa-stack">
        {actionError && (
          <p className="wa-alert" data-tone="fail" role="alert">
            {actionError}
          </p>
        )}
        <div className="wa-row">
          <span className="wa-status" data-tone={statusTone(run.state)}>
            {statusText(run.state)}
          </span>
          <span className="wa-kicker">{run.id}</span>
        </div>
        {run.failure && !actionError && <p className="wa-alert" data-tone="fail" role="status">{run.failure.kind === "uncertain" ? "The provider outcome is uncertain; no automatic retry was made." : "This capability was refused."} {run.failure.reason}</p>}
        <p className="wa-muted">{run.snapshot.inputs.source}</p>
        {isImageRun && (imagePlanPriced
          ? <p className="wa-alert">{t("Current rate at approval: {amount} per image — billed at the provider's actual charge. This covers one square image draft from {source}. Binding {digest}. A changed rate or binding stops dispatch.").replace("{amount}", () => `USD ${(imageQuote!.total_price_micros / 1_000_000).toFixed(6)}`).replace("{source}", () => run.snapshot.source ? t("the selected post") : t("pasted facts")).replace("{digest}", () => run.snapshot.capabilities?.image?.digest ?? "")}</p>
          : <p className="wa-alert" data-tone="fail">{t("This image plan has no verified one-image quote and cannot be approved.")}</p>)}
        <section className="wa-stack">
          <h3>{t("Frozen plan")}</h3>
          {run.snapshot.workflow.steps.map((step) => (
            <div key={step.id} className="wa-step">
              <span>
                {step.kind === "review_text"
                  ? isImageRun ? "Independent text and image review" : "Independent review"
                  : isImageRun ? "Write caption and retain image" : "Write text"}{" "}
                · {step.assignee}
              </span>
              <span className="wa-status">
                {statusText(
                  run.steps.find((value) => value.step_id === step.id)
                    ?.state || "pending",
                )}
              </span>
            </div>
          ))}
          <p className="wa-kicker">
            {t("Responsible PM: {pm}. Destination and brand context are frozen into this plan.").replace("{pm}", () => run.snapshot.owner_pm)}
          </p>
          {(run.snapshot.inputs.content_prompt || run.snapshot.inputs.image_prompt) && <div className="wa-stack">
            <h4>{t("Frozen prompts")}</h4>
            {(["content_prompt", "image_prompt"] as const).map(name => run.snapshot.inputs[name] && <div key={name} className="wa-field">
              <span>{name === "content_prompt" ? "Content prompt" : "Image prompt"} · {run.snapshot.input_origins?.[name] === "run_override" ? "this post’s override" : run.snapshot.input_origins?.[name] === "context_default" ? "saved brand default" : run.snapshot.input_origins?.[name] === "app_default" ? "app default" : "frozen value"}</span>
              <p className="wa-preview">{run.snapshot.inputs[name]}</p>
            </div>)}
            <p className="wa-kicker">{t("These values were frozen when the plan was created. Source facts and provider settings are separate.")}</p>
          </div>}
          <details className="wa-details">
            <summary>{t("Inspect the exact plan")}</summary>
            <pre>{JSON.stringify(run.snapshot, null, 2)}</pre>
            <p className="wa-digest">{run.snapshot_digest}</p>
          </details>
          {run.state === "awaiting_approval" && (
            <Button
              variant="primary"
              disabled={!canWrite || (isImageRun && !imagePlanPriced)}
              loading={busy}
              onClick={() => void mutate(async () => { await workspaceApps.approveRun(run.id, run.snapshot_digest); })}
            >
              {isImageRun && imagePlanPriced ? `Approve one image (current rate USD ${(run.snapshot.quotes!.image.total_price_micros / 1_000_000).toFixed(6)})` : "Approve this plan"}
            </Button>
          )}
          {run.state === "approved" && (
            <Button
              variant="primary"
              disabled={!canWrite || (isImageRun && !imagePlanPriced)}
              loading={busy}
              onClick={() => void mutate(async () => { await workspaceApps.dispatchRun(run.id); })}
            >
              {isImageRun ? "Start caption and image run" : "Start writer and reviewer"}
            </Button>
          )}
        </section>
        {isImageRun && <ImageReceiptPanel run={run} onDenied={onDenied} onVerified={onVerifiedImage} />}
        {run.reviews.map((review, index) => (
          <div key={`${review.step_id}-${index}`} className="wa-alert">
            <strong>
              {review.decision === "approve" ? "Reviewer accepted" : "Reviewer requested changes"} · {review.reviewer}
            </strong>
            <p>{review.rationale}</p>
            <p className="wa-digest">{review.artifact_digest}</p>
            {isImageRun && (review.asset_receipt_id && review.asset_digest
              ? <p className="wa-digest">Retained image {review.asset_receipt_id}<br />{review.asset_digest}</p>
              : <p className="wa-alert" data-tone="fail">{t("This review has no pinned retained image. Caption and image release is unavailable.")}</p>)}
          </div>
        ))}
        {run.artifacts.length > 1 && (
          <Select
            value={selectedArtifact || run.artifacts[0].id}
            onChange={onSelectArtifact}
            options={run.artifacts.map((value) => ({ value: value.id, label: `${value.step_id} · ${value.media_type}` }))}
            aria-label="Stored artifact"
            full
          />
        )}
        {artifactLoading && <p className="wa-muted" role="status">Loading stored text…</p>}
        {artifactError && <p className="wa-alert" data-tone="fail" role="alert">{artifactError}</p>}
        {artifact && (
          <section className="wa-stack">
            <h3>{t("Stored text")}</h3>
            <pre className="wa-preview">{artifact.text}</pre>
            <p className="wa-digest">{artifact.digest}</p>
            {run.state === "succeeded" &&
              run.reviews.some(
                (review) =>
                  review.artifact_digest === artifact.digest &&
                  review.decision === "approve" &&
                  (!isImageRun || (verifiedImage?.runId === run.id
                    && verifiedImage.subject === imageSubject(run)
                    && review.asset_receipt_id === verifiedImage.receiptId
                    && review.asset_digest === verifiedImage.digest)),
              ) && (
                <Button
                  disabled={!canWrite}
                  loading={busy}
                  onClick={() =>
                    void mutate(async () => {
                      const result = await workspaceApps.stageEffect(run.id, {
                        artifact_id: artifact.id,
                        slot: "publication",
                        title: plainTitle(run.snapshot.inputs, run.snapshot.workflow.title),
                        request_id: retainedRequest(`${installId}.stage.${run.id}.${artifact.id}`),
                      });
                      onEffectStaged(result.effect_id);
                    })
                  }
                >
                  {isImageRun ? "Prepare caption and image Local release" : "Prepare Local release"}
                </Button>
              )}
          </section>
        )}
        {runEffects.length > 1 && (
          <Select
            value={selectedEffect?.effect_id || ""}
            onChange={onSelectEffect}
            options={runEffects.map((value) => ({ value: value.effect_id, label: `${statusText(value.state)} · ${value.effect_id}` }))}
            aria-label="Release receipt"
            full
          />
        )}
        {selectedEffect && (
          <section className="wa-stack">
            <h3>{t("Local release")}</h3>
            <span className="wa-status" data-tone={statusTone(selectedEffect.state)}>
              {statusText(selectedEffect.state)}
            </span>
            <p className="wa-muted">
              {t("Inspect the server’s exact release receipt before deciding.")}
              This writes only to the configured Local destination.
            </p>
            {selectedEffect.record.preview && <pre className="wa-preview">{selectedEffect.record.preview}</pre>}
            <p className="wa-muted">
              Destination: {selectedEffect.record.account || "Local"}.{" "}
              {selectedEffect.record.outcome?.verified === true
                ? "The retained verification confirmed this item."
                : selectedEffect.record.outcome?.verified === false
                  ? "The retained verification did not confirm this item. Check the outcome."
                  : "No confirmed verification is recorded yet."}
            </p>
            <details className="wa-details">
              <summary>{t("Exact release receipt")}</summary>
              <pre>{JSON.stringify(selectedEffect.record, null, 2)}</pre>
              <p className="wa-digest">{selectedEffect.digest}</p>
            </details>
            {selectedEffect.state === "waiting" && (
              <div className="wa-row">
                <Button
                  variant="primary"
                  disabled={!canWrite}
                  loading={busy}
                  onClick={() =>
                    void mutate(async () => {
                      await workspaceApps.decideEffect(selectedEffect.effect_id, {
                        digest: selectedEffect.digest,
                        decision: "accept",
                      });
                    })
                  }
                >
                  {isImageRun ? "Release caption and image to Local" : "Release this text to Local"}
                </Button>
                <Button
                  disabled={!canWrite}
                  loading={busy}
                  onClick={() =>
                    void mutate(async () => {
                      await workspaceApps.decideEffect(selectedEffect.effect_id, {
                        digest: selectedEffect.digest,
                        decision: "decline",
                      });
                    })
                  }
                >
                  {t("Close without releasing")}
                </Button>
              </div>
            )}
            {selectedEffect.state === "reconcile" && (
              <>
                <p className="wa-alert">
                  The completion is uncertain. Inspect the retained receipt
                  and destination before closing this case. Cadence will not
                  replay the write.
                </p>
                <Button
                  disabled={!canWrite}
                  loading={busy}
                  onClick={() =>
                    void mutate(async () => {
                      await workspaceApps.resolveEffect(selectedEffect.effect_id, {
                        digest: selectedEffect.digest,
                        resolution: "close",
                      });
                    })
                  }
                >
                  {t("Close after checking outcome")}
                </Button>
              </>
            )}
            {["done", "failed"].includes(selectedEffect.state) &&
              selectedEffect.needs_you && (
                <Button
                  disabled={!canWrite}
                  loading={busy}
                  onClick={() =>
                    void mutate(async () => {
                      await workspaceApps.resolveEffect(selectedEffect.effect_id, {
                        digest: selectedEffect.digest,
                        resolution: "acknowledge",
                      });
                    })
                  }
                >
                  {t("Acknowledge this outcome")}
                </Button>
              )}
            {outboxError && (
              <p className="wa-alert" data-tone="fail" role="alert">
                {t("Could not read the Local outbox:")} {outboxError}
              </p>
            )}
            {outbox !== null && (
              <div className="wa-stack">
                <h3>{t("Actual Local item")}</h3>
                <p className="wa-muted">{outbox.item.title} · {outbox.item.published_at}</p>
                {outbox.item.post && <pre className="wa-preview">{outbox.item.post}</pre>}
                <details className="wa-details">
                  <summary>{t("Persisted outbox receipt")}</summary>
                  <pre>{JSON.stringify(outbox, null, 2)}</pre>
                </details>
                <p className="wa-kicker">
                  Persisted item and retained verification; this view does
                  not perform a new provider verification.
                </p>
              </div>
            )}
          </section>
        )}
      </div>
    </DrawerShell>
  );
}
