import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { ThemeProvider } from "./theme";
import "./index.css";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <ThemeProvider>
    <ErrorBoundary fallbackTitle="Baton 主界面渲染异常">
      <App />
    </ErrorBoundary>
  </ThemeProvider>
);
