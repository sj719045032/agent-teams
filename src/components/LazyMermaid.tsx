import React from "react";
import { Mermaid } from "@ant-design/x";

const LazyMermaid: React.FC<{ chart: string }> = ({ chart }) => (
  <div className="my-3 rounded-xl overflow-hidden border border-white/[0.08] bg-[#0b0e15] p-3">
    <Mermaid>{chart}</Mermaid>
  </div>
);

export default LazyMermaid;
