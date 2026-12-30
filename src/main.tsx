import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { installGlobalErrorCapture } from "./lib/frontendTelemetry";
import { ThemeProvider } from "./theme";
import "./index.css";

installGlobalErrorCapture();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <ThemeProvider>
    <ErrorBoundary boundaryName="AppRoot" fallbackTitle="Baton 主界面渲染异常">
      <App />
    </ErrorBoundary>
  </ThemeProvider>
);
