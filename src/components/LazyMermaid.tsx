import React from "react";
import { Mermaid } from "@ant-design/x";
import { useTheme } from "../theme";

const LazyMermaid: React.FC<{ chart: string }> = ({ chart }) => {
  const { resolvedTheme } = useTheme();
  return (
    <div className="my-3 rounded-xl overflow-hidden border border-line bg-chrome p-3">
      <Mermaid
        key={resolvedTheme}
        config={{ theme: resolvedTheme === "dark" ? "dark" : "default" }}
      >
        {chart}
      </Mermaid>
    </div>
  );
};

export default LazyMermaid;
