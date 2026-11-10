import assert from 'node:assert/strict';
import {renderPdfReport,createPdfReportTool} from '../../research/core/pdf-report.mjs';
import {extractPdfText} from '../research/pdf-extract.mjs';
import {createVisualTool,visualSpecStream} from '../../research/core/json-runtime/visual-catalog.mjs';
import {runAgentTurn} from '../../research/core/local-research-agent.mjs';
const report={title:'Research fixture',illustrative:true,sections:[{heading:'Finding',body:'A source backed example.'}],sources:['Fixture source, observed today']};
const pdf=await renderPdfReport(report);assert.equal(Buffer.from(pdf).subarray(0,5).toString(),'%PDF-');const extracted=await extractPdfText(Buffer.from(pdf).toString('base64'));assert.match(extracted.pages[0].text,/Research fixture/);assert.match(extracted.pages[0].text,/Fixture source/);assert.throws(()=>createPdfReportTool().handler({...report,sections:[]}),/sections/);await assert.rejects(()=>extractPdfText('not a pdf'),/valid PDF/);
const rows=[{label:'a',x:1,y:1,z:2},{label:'b',x:1,y:2,z:3},{label:'c',x:2,y:1,z:4},{label:'d',x:2,y:2,z:5}],tool=createVisualTool(),surface=tool.handler({kind:'surface_3d',title:'Surface',source:'Fixture',unit:'%',rows});assert.equal([...visualSpecStream(surface)].at(-1).elements.root.children.length,4);assert.throws(()=>tool.handler({...surface,rows:rows.slice(0,3)}),/Invalid/);
let n=0;const events=[];await runAgentTurn({question:'Produce an illustrative PDF',tools:[createPdfReportTool()],emit:e=>events.push(e),modelCall:async()=>++n===1?{content:'',tool_calls:[{function:{name:'create_pdf_report',arguments:report}}]}:{content:'The report is ready.'}});assert.deepEqual(events.find(e=>e.type==='pdf_report').data,report);console.log('PDF report, PDF text extraction, 3D surface validation and agent output passed');
