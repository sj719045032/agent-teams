import React from "react";
import { AlertTriangle, RotateCcw, X } from "lucide-react";
import {
  FrontendAnomalyKind,
  frontendTelemetry,
} from "../lib/frontendTelemetry";

interface ErrorBoundaryProps {
  children: React.ReactNode;
  boundaryName?: string;
  fallbackTitle?: string;
  retryLabel?: string;
  dismissLabel?: string;
  overlay?: boolean;
  onDismiss?: () => void;
  onError?: (error: Error, info: React.ErrorInfo) => void;
}

interface ErrorBoundaryState {
  hasError: boolean;
  message: string;
}

export class ErrorBoundary extends React.Component<
  ErrorBoundaryProps,
  ErrorBoundaryState
> {
  private keydownAttached = false;

  constructor(props: ErrorBoundaryProps) {
    super(props);
    this.state = { hasError: false, message: "" };
  }

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return {
      hasError: true,
      message: error?.message || "组件渲染出现异常",
    };
  }

  componentDidCatch(error: Error, errorInfo: React.ErrorInfo): void {
    frontendTelemetry.recordError({
      kind: FrontendAnomalyKind.RenderError,
      source:
        this.props.boundaryName ||
        this.props.fallbackTitle ||
        "ErrorBoundary",
      error,
      componentStack: errorInfo?.componentStack ?? null,
    });
    this.props.onError?.(error, errorInfo);
  }

  componentDidMount(): void {
    this.syncEscapeListener();
  }

  componentDidUpdate(): void {
    this.syncEscapeListener();
  }

  componentWillUnmount(): void {
    this.detachEscapeListener();
  }

  private handleKeyDown = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      this.handleDismiss();
    }
  };

  private syncEscapeListener() {
    const shouldAttach = Boolean(
      this.state.hasError && this.props.overlay && this.props.onDismiss
    );
    if (shouldAttach && !this.keydownAttached && typeof window !== "undefined") {
      window.addEventListener("keydown", this.handleKeyDown);
      this.keydownAttached = true;
    } else if (!shouldAttach && this.keydownAttached) {
      this.detachEscapeListener();
    }
  }

  private detachEscapeListener() {
    if (this.keydownAttached && typeof window !== "undefined") {
      window.removeEventListener("keydown", this.handleKeyDown);
      this.keydownAttached = false;
    }
  }

  private handleRetry = () => {
    this.setState({ hasError: false, message: "" });
  };

  private handleDismiss = () => {
    this.setState({ hasError: false, message: "" });
    this.props.onDismiss?.();
  };

  render() {
    if (this.state.hasError) {
      const card = (
        <div
          role="alert"
          onClick={(e) => e.stopPropagation()}
          className={`flex flex-col items-center justify-center p-6 rounded-xl border border-rose-500/25 text-center space-y-2.5 ${
            this.props.overlay
              ? "bg-card shadow-[0_24px_70px_rgba(0,0,0,0.75)] w-full max-w-md"
              : "bg-rose-950/20 my-2"
          }`}
        >
          <AlertTriangle className="w-5 h-5 text-rose-400" />
          <p className="text-[13px] font-medium text-rose-200">
            {this.props.fallbackTitle || "界面区域渲染出错"}
          </p>
          <p className="text-[11.5px] text-rose-300/75 font-mono max-w-md break-all">
            {this.state.message}
          </p>
          <div className="flex items-center justify-center gap-2 pt-0.5">
            <button
              type="button"
              onClick={this.handleRetry}
              className="inline-flex items-center gap-1.5 px-3 py-1 rounded-lg text-[12px] text-slate-200 bg-tint-strong hover:bg-white/[0.14] border border-line cursor-pointer"
            >
              <RotateCcw className="w-3.5 h-3.5" />
              {this.props.retryLabel || "重试渲染"}
            </button>
            {this.props.onDismiss && (
              <button
                type="button"
                onClick={this.handleDismiss}
                className="inline-flex items-center gap-1.5 px-3 py-1 rounded-lg text-[12px] text-slate-300 bg-tint hover:bg-tint-strong border border-line-subtle cursor-pointer"
              >
                <X className="w-3.5 h-3.5" />
                {this.props.dismissLabel || "关闭"}
              </button>
            )}
          </div>
        </div>
      );

      if (this.props.overlay) {
        return (
          <div
            className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-xs p-4"
            onClick={this.props.onDismiss ? this.handleDismiss : undefined}
          >
            {card}
          </div>
        );
      }

      return card;
    }
    return this.props.children;
  }
}
