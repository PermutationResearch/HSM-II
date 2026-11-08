import {createRequire} from 'node:module';
const require=createRequire(new URL('./json-runtime/package.json',import.meta.url));
const text=(value,max)=>typeof value==='string'&&value.trim()&&value.length<=max;
export function validatePdfReport(value){
 if(!value||!text(value.title,120)||!Array.isArray(value.sections)||!value.sections.length||value.sections.length>12)throw Error('Provide a title and 1–12 report sections');
 for(const section of value.sections){if(!text(section.heading,120)||!text(section.body,4000))throw Error('Each report section needs a heading and body');}
 if(!Array.isArray(value.sources)||value.sources.length>20||value.sources.some(s=>!text(s,500)))throw Error('Provide up to 20 source descriptions');
 return {title:value.title.trim(),sections:value.sections.map(s=>({heading:s.heading.trim(),body:s.body.trim()})),sources:value.sources.map(s=>s.trim()),illustrative:value.illustrative===true};
}
export function createPdfReportTool(){return {name:'create_pdf_report',description:'Create an inline preview and downloadable PDF research report. Use only supplied user information or returned research evidence, include source descriptions and observation times, and mark examples illustrative. Include sections with plain text; do not invent data or claim that a report is a backtest.',inputSchema:{type:'object',properties:{title:{type:'string',maxLength:120},sections:{type:'array',minItems:1,maxItems:12,items:{type:'object',properties:{heading:{type:'string',maxLength:120},body:{type:'string',maxLength:4000}},required:['heading','body'],additionalProperties:false}},sources:{type:'array',maxItems:20,items:{type:'string',maxLength:500}},illustrative:{type:'boolean'}},required:['title','sections','sources','illustrative'],additionalProperties:false},handler:validatePdfReport};}
export async function renderPdfReport(value){
 const report=validatePdfReport(value),{PDFDocument,StandardFonts,rgb}=require('pdf-lib'),doc=await PDFDocument.create(),regular=await doc.embedFont(StandardFonts.Helvetica),bold=await doc.embedFont(StandardFonts.HelveticaBold);
 doc.setTitle(report.title);const ink=rgb(.15,.14,.17),muted=rgb(.4,.38,.43),rule=rgb(.86,.85,.87),accent=rgb(.38,.32,.53);let page,y,index=0;
 const safe=value=>String(value).normalize('NFKD').replace(/[\u2013\u2014]/g,'-').replace(/[\u2018\u2019]/g,"'").replace(/[\u201c\u201d]/g,'"').replace(/[^\x20-\x7e\n]/g,'?');
 function newPage(){page=doc.addPage([612,792]);index++;page.drawText('RESEARCH NOTE',{x:48,y:750,size:8,font:bold,color:accent});page.drawText(report.illustrative?'ILLUSTRATIVE':'RESEARCH',{x:report.illustrative?497:518,y:750,size:8,font:bold,color:muted});page.drawLine({start:{x:48,y:736},end:{x:564,y:736},thickness:.7,color:rule});page.drawLine({start:{x:48,y:47},end:{x:564,y:47},thickness:.7,color:rule});page.drawText('Research workspace',{x:48,y:30,size:8,font:regular,color:muted});page.drawText(String(index),{x:555,y:30,size:8,font:regular,color:muted});y=710}
 function ensure(height){if(y-height<65)newPage()}
 function line(value,{font=regular,size=10,color=ink,leading=size+6}={}){for(const paragraph of safe(value).split('\n')){let remaining=paragraph||' ';while(remaining){let i=remaining.length;while(i>1&&font.widthOfTextAtSize(remaining.slice(0,i),size)>516)i--;if(i<remaining.length){const split=remaining.lastIndexOf(' ',i);if(split>0)i=split}const part=remaining.slice(0,i);remaining=remaining.slice(i).trimStart();ensure(leading);page.drawText(part,{x:48,y,size,font,color});y-=leading}}}
 newPage();line(report.title,{font:bold,size:21,leading:27});if(report.illustrative)line('Illustrative example - not observed research',{size:9,color:muted});y-=18;
 for(const section of report.sections){ensure(52);line(section.heading,{font:bold,size:12,leading:19});line(section.body,{size:10,leading:16});y-=18}
 ensure(45);page.drawLine({start:{x:48,y:y+4},end:{x:564,y:y+4},thickness:.7,color:rule});y-=16;line('Sources and provenance',{font:bold,size:11,leading:18});for(const source of report.sources.length?report.sources:['No source supplied']){line(source,{size:9,color:muted,leading:14});y-=3}return doc.save();
}
