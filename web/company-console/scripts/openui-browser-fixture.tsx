import { useState } from "react";
import { createRoot } from "react-dom/client";
import { OpenUIVisual } from "../app/components/console/OpenUIVisual";
import { WorkspaceMarkdownBody } from "../app/components/console/WorkspaceMarkdownBody";

const fixture = 'root = Stack([Card("Quarterly revenue", [Metric("Total", "$120k", "Illustrative data"), Chart("Revenue", "bar", [{label:"Q1",value:20},{label:"Q2",value:100}], "Illustrative data; USD thousands"), Table(["Quarter","Revenue"], [["Q1","$20k"],["Q2","$100k"]])])])';
const calculator = 'root = Stack([PricingCalculator("Team estimate", 8, 1, 100, 29, "USD", "Illustrative monthly price")])';
const form = 'root = Stack([Form("profile", "Profile details", [{name:"name",label:"Name",type:"text",required:true},{name:"count",label:"Count",type:"number",min:1,max:5,initialValue:1},{name:"team",label:"Team",type:"select",options:["Research","Operations"]},{name:"consent",label:"Consent",type:"checkbox"}], "Send for review")])';
function Fixture() {
  const [source, setSource] = useState(fixture);
  const [saved, setSaved] = useState(false);
  const [streaming, setStreaming] = useState(false);
  return <main style={{ maxWidth: 640, margin: "24px auto", padding: 16, background: "#101113", color: "#e1e3e6" }}>
    <h1>Company OS visual fixture</h1>
    <button onClick={() => { setStreaming(true); setSource('root = Stack([Text("Streaming'); }}>Stream partial</button>
    <button onClick={() => { setStreaming(false); setSource(fixture); }}>Finish reply</button>
    <button onClick={() => { setStreaming(false); setSource('root = Stack([Button("Approve")])'); }}>Unsupported component</button>
    <button onClick={() => { setSaved(false); setStreaming(false); setSource(calculator); }}>Local calculator</button>
    <button onClick={() => setSource(calculator.replace("Illustrative monthly price", "Illustrative monthly price updated"))}>Update calculator caption</button>
    <button onClick={() => { setSaved(true); setStreaming(false); setSource(form); }}>General form</button>
    <button onClick={() => setStreaming(true)}>Stream form update</button>
    <button onClick={() => setStreaming(false)}>Finish form update</button>
    {saved ? <OpenUIVisual source={source} isStreaming={streaming} surface={{id:"fixture-surface",companyId:"fixture-company"}} /> : <WorkspaceMarkdownBody text={`Revenue comparison.\n\n\`\`\`openui\n${source}\n\`\`\`\n\nSource: illustrative fixture.`} isStreaming={streaming} />}
  </main>;
}
createRoot(document.getElementById("root")!).render(<Fixture />);
