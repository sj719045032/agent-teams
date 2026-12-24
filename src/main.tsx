import React from "react";
import ReactDOM from "react-dom/client";
import { theme } from "antd";
import { XProvider } from "@ant-design/x";
import App from "./App";
import { ErrorBoundary } from "./components/ErrorBoundary";
import "./index.css";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <XProvider
      theme={{
        algorithm: theme.darkAlgorithm,
        token: {
          colorPrimary: "#6366f1",
          colorBgBase: "#090b10",
          colorBgContainer: "#121623",
          colorBgElevated: "#161b2a",
          colorBorder: "rgba(255, 255, 255, 0.08)",
          colorBorderSecondary: "rgba(255, 255, 255, 0.06)",
          colorText: "#e6e9f2",
          colorTextSecondary: "#94a3b8",
          borderRadius: 12,
          fontFamily:
            '-apple-system, BlinkMacSystemFont, "SF Pro Text", "Inter", "PingFang SC", sans-serif',
        },
      }}
    >
      <ErrorBoundary fallbackTitle="Agent Teams 主界面渲染异常">
        <App />
      </ErrorBoundary>
    </XProvider>
  </React.StrictMode>
);
