import { useState } from "react";
import { createRoot } from "react-dom/client";
import { WorkspaceMarkdownBody } from "../app/components/console/WorkspaceMarkdownBody";

const fixture = 'root = Stack([Card("Quarterly revenue", [Metric("Total", "$120k", "Illustrative data"), Chart("Revenue", "bar", [{label:"Q1",value:20},{label:"Q2",value:100}], "Illustrative data; USD thousands"), Table(["Quarter","Revenue"], [["Q1","$20k"],["Q2","$100k"]])])])';
function Fixture() {
  const [source, setSource] = useState(fixture);
  const [streaming, setStreaming] = useState(false);
  return <main style={{ maxWidth: 640, margin: "24px auto", padding: 16, background: "#101113", color: "#e1e3e6" }}>
    <h1>Company OS visual fixture</h1>
    <button onClick={() => { setStreaming(true); setSource('root = Stack([Text("Streaming'); }}>Stream partial</button>
    <button onClick={() => { setStreaming(false); setSource(fixture); }}>Finish reply</button>
    <button onClick={() => { setStreaming(false); setSource('root = Stack([Button("Approve")])'); }}>Unsupported component</button>
    <WorkspaceMarkdownBody text={`Revenue comparison.\n\n\`\`\`openui\n${source}\n\`\`\`\n\nSource: illustrative fixture.`} isStreaming={streaming} />
  </main>;
}
createRoot(document.getElementById("root")!).render(<Fixture />);
