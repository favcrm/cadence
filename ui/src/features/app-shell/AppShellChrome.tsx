import type { RefObject } from "react";
import { useLocale } from "../../lib/locale";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import type { Viewer } from "../projects/work";
import AppLoadingSurface from "../workspace-apps/AppLoadingSurface";
import WhatsAppSettingsPanel from "../workspace-apps/WhatsAppSettingsPanel";
import type { ScreenFailure } from "../workspace-apps/screen/screenFailure";
import ScreenFailurePane from "../workspace-apps/screen/ScreenFailurePane";
import { InstalledScreenOutlet } from "../workspace-apps/screen/ScreenHost";
import type { MediaChatAttach } from "../workspace-apps/screen/screenLifecycle";
import type { PreparedScreenMount } from "../workspace-apps/screen/screenMount";
import {
  CustomerChatLauncher,
  CustomerHeaderActionsTarget,
  McpConnectInterceptor,
} from "../workspace-apps/screen/ScreenOutlet";
import type {
  ActionArgs,
  ActionResult,
  ScreenDrawerSize,
  ScreenNavigation,
} from "../workspace-apps/screen/screenProtocol";
import type { RoutePatch } from "../workspace-apps/screen/screenRoute";
import type { HostCommand } from "../workspace-apps/screen/screenServices";
import ScreenUnavailable from "../workspace-apps/screen/ScreenUnavailable";
import type { WhatsAppProvider } from "../workspace-apps/whatsappSettings";
import type { AppContext, Installation } from "../workspace-apps/workspaceApps";
import AppViewContractPreview from "./app-views/AppViewContractPreview";
import type { AppViewExample } from "./app-views/examples";
import type { AppShellScreenChildren } from "./appShellModel";
import type { HostScope } from "./hostActions";
import { ErrorNotice, Loading, Notice } from "./shared/States";

export interface AppShellChromeProps {
  installId: string;
  title: string;
  initialTitle?: string;
  installation: Installation | null;
  contexts: AppContext[];
  scope: HostScope;
  viewer: Viewer;
  outletRef: RefObject<HTMLElement | null>;
  drawerOpen: boolean;
  independentOpen: boolean;
  loading: boolean;
  verified: boolean;
  receiptReady: boolean;
  contextAdoptionReady: boolean;
  showUnifiedLoading: boolean;
  currentFailure: { screen?: ScreenFailure } | null;
  loadError: string | null;
  needsSetup: boolean;
  generalSetupError: string | null;
  canRetryGeneralSetup: boolean;
  linkNotice: string | null;
  previewKey: AppViewExample["key"] | null;
  isWabaConnection: boolean;
  wabaHostFallback: boolean;
  wabaInitialMode: WhatsAppProvider | null;
  wabaInboxHref: string | null;
  wabaScreenRevision: number;
  mcpScreenRevision: number;
  isSocial: boolean;
  screenChildren?: AppShellScreenChildren;
  canDriveScreen: boolean;
  screenDrawer: string | null;
  drawerTarget: HTMLElement | null;
  screenViewer: boolean;
  returnDrawer: { surface: string; size?: ScreenDrawerSize } | null;
  initialScope?: { installation: Installation; contexts: AppContext[] };
  preparedMount?: PreparedScreenMount;
  customerChat: ((recordId: string, isCurrent: () => boolean) => Promise<void>) | null;
  customerActionsTarget: HTMLDivElement | null;
  onRefreshScope: () => void;
  onAutoRefreshScope: (reportedDigest: string) => boolean;
  onRetryGeneralSetup: () => void;
  onWabaUnsupported: () => void;
  onWabaSettingsChanged: () => void;
  onOpenSetupChat?: (prompt?: string) => void;
  onAttachMedia: MediaChatAttach;
  onScreenDrawer: (
    mode: "outlet" | "drawer",
    surface?: string,
    independent?: boolean,
    size?: ScreenDrawerSize,
  ) => void;
  onScreenRoute: (patch: RoutePatch, navigation: ScreenNavigation) => void;
  onRestoreDrawerConsumed: () => void;
  onScreenClosed: () => void;
  onScreenState: (state: "loading" | "ready" | "fallback") => void;
  onInterceptMcpConnect: (
    args: ActionArgs,
    signal?: AbortSignal,
  ) => Promise<ActionResult | undefined>;
  onScreenCommand: (command: HostCommand) => void;
  onNavigation: (navigation: ScreenNavigation | null) => void;
}

export default function AppShellChrome({
  installId,
  title,
  initialTitle,
  installation,
  contexts,
  scope,
  viewer,
  outletRef,
  drawerOpen,
  independentOpen,
  loading,
  verified,
  receiptReady,
  contextAdoptionReady,
  showUnifiedLoading,
  currentFailure,
  loadError,
  needsSetup,
  generalSetupError,
  canRetryGeneralSetup,
  linkNotice,
  previewKey,
  isWabaConnection,
  wabaHostFallback,
  wabaInitialMode,
  wabaInboxHref,
  wabaScreenRevision,
  mcpScreenRevision,
  isSocial,
  screenChildren,
  canDriveScreen,
  screenDrawer,
  drawerTarget,
  screenViewer,
  returnDrawer,
  initialScope,
  preparedMount,
  customerChat,
  customerActionsTarget,
  onRefreshScope,
  onAutoRefreshScope,
  onRetryGeneralSetup,
  onWabaUnsupported,
  onWabaSettingsChanged,
  onOpenSetupChat,
  onAttachMedia,
  onScreenDrawer,
  onScreenRoute,
  onRestoreDrawerConsumed,
  onScreenClosed,
  onScreenState,
  onInterceptMcpConnect,
  onScreenCommand,
  onNavigation,
}: AppShellChromeProps) {
  const { t } = useLocale();

  return (
    <section
      id="app-shell-workspace"
      ref={outletRef}
      className="app-shell-outlet"
      data-app-name={installation?.name || undefined}
      data-screen-drawer={drawerOpen ? "true" : undefined}
      inert={independentOpen}
      aria-label={`${title} ${t("workspace")}`}
      role={drawerOpen ? "dialog" : undefined}
      aria-modal={drawerOpen ? true : undefined}
      tabIndex={drawerOpen ? -1 : undefined}
    >
      {showUnifiedLoading && (
        <AppLoadingSurface
          key="shell-loading"
          className="wa-shell-loading-overlay"
          label={t("Loading this app…")}
          title={verified ? title : initialTitle}
          variant="page"
        />
      )}
      {currentFailure?.screen ? (
        <ScreenFailurePane failure={currentFailure.screen} appName={title} onRetry={onRefreshScope} />
      ) : loadError && (
        <p className="card px-4 py-5 text-secondary text-fail border-fail/40" role="alert">
          {t(loadError)}{" "}
          <Button size="sm" onClick={() => location.reload()}>
            {t("Retry")}
          </Button>
        </p>
      )}
      {!loading && !installation && !loadError && viewer.operator === null && (
        <main className="card px-4 py-5" aria-label={t("App")} role="status">
          <h2 className="text-cardtitle font-medium text-ink-100">
            {title}
          </h2>
          {viewer.access === "unavailable" ? (
            // CAD-1193: a completed check that could not answer is
            // unavailable, not still checking and not a sign-out —
            // the retry re-runs the real metadata probe, never a
            // reload and never a login.
            <p className="text-secondary text-ink-400 mt-1">
              {t("Access could not be confirmed — the board's access check did not answer. Write controls stay off and no records load until it does.")}{" "}
              {viewer.onRetryAccess && (
                <Button size="sm" onClick={viewer.onRetryAccess}>
                  {t("Retry access check")}
                </Button>
              )}
            </p>
          ) : (
            <p className="text-secondary text-ink-400 mt-1">
              {t("Checking whether this session may inspect this installation… If access was denied, the board will say so here.")}
            </p>
          )}
        </main>
      )}
      {!loading && !installation && !loadError && viewer.operator === false && (
        <main className="card px-4 py-5" aria-label={t("App")}>
          <h2 className="text-cardtitle font-medium text-ink-100">
            {title}
          </h2>
          <p className="text-secondary text-ink-400 mt-1">
            {t("Sign in as the operator to inspect this installation.")}
          </p>
          <p className="mt-2">
            <Link href="/apps" className="lnk text-label">
              ← {t("All apps")}
            </Link>
          </p>
        </main>
      )}
      {receiptReady && installation && (
        needsSetup ? (
          generalSetupError !== null ? (
            <ErrorNotice onRetry={canRetryGeneralSetup ? onRetryGeneralSetup : undefined}>
              {generalSetupError}
            </ErrorNotice>
          ) : canRetryGeneralSetup ? (
            <Loading>{t("Setting up this app's General context…")}</Loading>
          ) : (
            <Notice state="read-only">
              {t("This app needs setup before it can open. Setup is unavailable in this read-only view; ask an administrator to review the installation.")}
            </Notice>
          )
        ) : <>
          {linkNotice && (
            <p className="self-start rounded border border-warn/40 px-3 py-1.5 text-label text-warn" role="alert" data-link-notice>
              {linkNotice}
            </p>
          )}
          {previewKey !== null ? (
            <AppViewContractPreview
              exampleKey={previewKey}
              installationKind={installation.name}
            />
          ) : isWabaConnection &&
            !wabaHostFallback &&
            contextAdoptionReady &&
            ((viewer.operator === true && !viewer.readOnly) || viewer.screenReader === true) ? (
            <WhatsAppSettingsPanel
              key={`waba-settings:${installId}`}
              installId={installId}
              initialMode={wabaInitialMode}
              inboxHref={wabaInboxHref}
              onUnsupported={onWabaUnsupported}
              onSettingsChanged={onWabaSettingsChanged}
              onOpenSetupChat={onOpenSetupChat}
            />
          ) : isSocial && screenChildren && contextAdoptionReady ? (
            // Social keeps its legacy native workspace (and its
            // `?screen=native` back door). Other apps mount the
            // screen their package declares.
            screenChildren(onAttachMedia, scope.contextId, {
              onScreenDrawer: canDriveScreen ? onScreenDrawer : undefined,
              onRoute: canDriveScreen ? onScreenRoute : undefined,
              presentation: canDriveScreen && screenDrawer !== null ? "drawer" : "outlet",
              drawerTarget: independentOpen ? drawerTarget : null,
              restoreDrawer: canDriveScreen && screenViewer ? returnDrawer : null,
              onRestoreDrawerConsumed,
              onScreenClosed,
              initialScope,
              onScreenState,
              suppressLoadingOverlay: true,
            })
          ) : (
            <McpConnectInterceptor.Provider value={viewer.operator === true && !viewer.readOnly ? onInterceptMcpConnect : null}>
              <CustomerChatLauncher.Provider value={customerChat}>
                <CustomerHeaderActionsTarget.Provider value={customerActionsTarget}>
                  <InstalledScreenOutlet
                    key={installation.name === "waba" ? `waba-screen:${wabaScreenRevision}:${mcpScreenRevision}` : `mcp-screen:${mcpScreenRevision}`}
                    installation={installation}
                    contexts={contexts}
                    contextId={scope.contextId}
                    onScreenDrawer={canDriveScreen ? onScreenDrawer : undefined}
                    presentation={canDriveScreen && screenDrawer !== null ? "drawer" : "outlet"}
                    drawerTarget={independentOpen ? drawerTarget : null}
                    admitted={receiptReady && contextAdoptionReady && (viewer.operator === true && !viewer.readOnly || viewer.screenReader === true)}
                    preparedMount={preparedMount}
                    allowCrmLinkage={installation.name === "waba" && canDriveScreen}
                    allowVideoEditor={installation.name === "video-studio" && canDriveScreen}
                    onRefreshScope={onAutoRefreshScope}
                    suppressLoadingOverlay={true}
                    onStateChange={onScreenState}
                    renderFailure={(failure, retry) => (
                      <ScreenFailurePane
                        failure={failure}
                        appName={title}
                        onRetry={failure.kind === "invalid_receipt" ? onRefreshScope : retry}
                      />
                    )}
                    onRoute={onScreenRoute}
                    onCommand={onScreenCommand}
                    onNavigation={onNavigation}
                    onMediaAttach={onAttachMedia}
                    fallback={contextAdoptionReady
                      ? <ScreenUnavailable
                          installation={installation}
                          contexts={contexts}
                          contextId={scope.contextId}
                          admitted={viewer.operator === true && !viewer.readOnly}
                          operator={viewer.operator === true}
                        />
                      : null}
                  />
                </CustomerHeaderActionsTarget.Provider>
              </CustomerChatLauncher.Provider>
            </McpConnectInterceptor.Provider>
          )}
        </>
      )}
    </section>
  );
}
