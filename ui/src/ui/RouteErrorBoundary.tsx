import { Component, type ErrorInfo, type ReactNode } from "react";
import { isChunkLoadError } from "../lib/chunkRecovery";
import { useTranslate } from "../lib/locale";
import Button from "./Button";
import PageState from "./PageState";
import { IconWarning } from "./icons";

interface RouteErrorBoundaryProps {
  resetKey: string;
  onReload: () => void;
  children?: ReactNode;
}

interface RouteErrorBoundaryState {
  error: unknown;
}

function RouteErrorFallback({
  error,
  onReload,
  onRetry,
}: {
  error: unknown;
  onReload: () => void;
  onRetry: () => void;
}) {
  const t = useTranslate();
  const chunkError = isChunkLoadError(error);
  return (
    <PageState
      icon={<IconWarning size={32} />}
      title={chunkError ? t("Couldn’t load this view") : t("Something went wrong")}
      actions={
        <div className="flex flex-wrap items-center justify-center gap-2">
          {chunkError ? (
            <>
              <Button variant="primary" onClick={onReload}>{t("Reload")}</Button>
              <Button onClick={onRetry}>{t("Retry")}</Button>
            </>
          ) : (
            <>
              <Button variant="primary" onClick={onRetry}>{t("Retry")}</Button>
              <Button onClick={onReload}>{t("Reload")}</Button>
            </>
          )}
        </div>
      }
    >
      {chunkError
        ? t("Cadence may have been updated or your connection dropped. Reload to load the latest version.")
        : t("This view ran into an unexpected error.")}
    </PageState>
  );
}

/**
 * Route-scoped error boundary that keeps the shell/sidebar mounted when a lazy
 * route chunk or view render fails, and resets automatically on navigation.
 */
export default class RouteErrorBoundary extends Component<
  RouteErrorBoundaryProps,
  RouteErrorBoundaryState
> {
  state: RouteErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: unknown): RouteErrorBoundaryState {
    return { error };
  }

  componentDidUpdate(prevProps: RouteErrorBoundaryProps): void {
    if (prevProps.resetKey !== this.props.resetKey && this.state.error !== null) {
      this.setState({ error: null });
    }
  }

  componentDidCatch(_error: unknown, _info: ErrorInfo): void {
    // Fallback UI handles recovery; nothing extra to side-effect here.
  }

  render(): ReactNode {
    if (this.state.error !== null) {
      return (
        <RouteErrorFallback
          error={this.state.error}
          onReload={this.props.onReload}
          onRetry={() => this.setState({ error: null })}
        />
      );
    }
    return this.props.children;
  }
}
