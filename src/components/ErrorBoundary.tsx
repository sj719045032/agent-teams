import React from "react";
import { AlertTriangle, RotateCcw } from "lucide-react";

interface ErrorBoundaryProps {
  children: React.ReactNode;
  fallbackTitle?: string;
}

interface ErrorBoundaryState {
  hasError: boolean;
  message: string;
}

export class ErrorBoundary extends React.Component<
  ErrorBoundaryProps,
  ErrorBoundaryState
> {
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

  render() {
    if (this.state.hasError) {
      return (
        <div className="flex flex-col items-center justify-center p-6 rounded-xl bg-rose-950/20 border border-rose-500/25 text-center space-y-2.5 my-2">
          <AlertTriangle className="w-5 h-5 text-rose-400" />
          <p className="text-[13px] font-medium text-rose-200">
            {this.props.fallbackTitle || "界面区域渲染出错"}
          </p>
          <p className="text-[11.5px] text-rose-300/75 font-mono max-w-md break-all">
            {this.state.message}
          </p>
          <button
            type="button"
            onClick={() => this.setState({ hasError: false, message: "" })}
            className="inline-flex items-center gap-1.5 px-3 py-1 rounded-lg text-[12px] text-slate-200 bg-white/[0.08] hover:bg-white/[0.14] border border-white/[0.1] cursor-pointer"
          >
            <RotateCcw className="w-3.5 h-3.5" />
            重试渲染
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}
