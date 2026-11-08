// Decode a JSON prefix without treating an unfinished number or object as complete.
export const COMPLETE=Symbol('complete');
export function parsePrefix(text){let i=0;const ws=()=>{while(/\s/.test(text[i]||''))i++};
 function string(){const start=i++;let escape=false;while(i<text.length){const c=text[i++];if(escape){escape=false;continue}if(c==='\\'){escape=true;continue}if(c==='"'){try{return {value:JSON.parse(text.slice(start,i)),complete:true}}catch{return {complete:false}}}}
  let part=text.slice(start+1);while(part){try{return {value:JSON.parse('"'+part+'"'),complete:false}}catch{part=part.slice(0,-1)}}return {value:'',complete:false};}
 function value(){ws();const c=text[i];if(c==='"')return string();if(c==='{'||c==='['){const array=c==='[',out=array?[]:{};i++;ws();if(text[i]===(array?']':'}')){i++;Object.defineProperty(out,COMPLETE,{value:true});return {value:out,complete:true}}while(i<text.length){ws();let key;if(!array){if(text[i]!=='"')break;const k=string();if(!k.complete)break;key=k.value;ws();if(text[i++]!==':')break}const v=value();if(v.value===undefined)break;if(array)out.push(v.value);else out[key]=v.value;if(!v.complete)break;ws();if(text[i]===(array?']':'}')){i++;Object.defineProperty(out,COMPLETE,{value:true});return {value:out,complete:true}}if(text[i]!==',')break;i++}return {value:out,complete:false}}
  const start=i;while(i<text.length&&!/[\s,}\]]/.test(text[i]))i++;if(i===text.length)return {complete:false};try{return {value:JSON.parse(text.slice(start,i)),complete:true}}catch{return {complete:false}}}
 return value().value;
}
