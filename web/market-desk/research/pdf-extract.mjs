import {createRequire} from 'node:module';
import {pathToFileURL} from 'node:url';
const require=createRequire(new URL('../../company-console/package.json',import.meta.url));
export async function extractPdfText(base64){
 if(typeof base64!=='string'||base64.length>2800000||!/^JVBERi0[A-Za-z0-9+/=]*$/.test(base64))throw Error('Choose a valid PDF of at most 2 MB');
 const bytes=new Uint8Array(Buffer.from(base64,'base64'));if(bytes.length>2000000)throw Error('PDF exceeds 2 MB');
 const pdfjs=await import(pathToFileURL(require.resolve('pdfjs-dist/legacy/build/pdf.mjs')).href);
 const doc=await pdfjs.getDocument({data:bytes,useSystemFonts:true}).promise;
 try{const pages=[];let count=0;for(let i=1;i<=Math.min(doc.numPages,20);i++){const page=await doc.getPage(i),content=await page.getTextContent(),text=content.items.map(item=>item.str||'').join(' ').replace(/\s+/g,' ').trim();const remaining=12000-count;if(remaining<=0)break;const excerpt=text.slice(0,remaining);pages.push({page:i,text:excerpt});count+=excerpt.length;if(text.length>remaining)break;}return {page_count:doc.numPages,pages,truncated:pages.length<doc.numPages||count>=12000,note:'Extracted text only; scanned images and embedded charts are not interpreted.'};}finally{await doc.destroy()}
}
