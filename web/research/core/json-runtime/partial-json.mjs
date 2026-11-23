// Decode a JSON prefix without treating an unfinished number or object as complete.
export function parsePrefix(text,{complete=false}={}){let i=0;const ws=()=>{while(/\s/.test(text[i]||''))i++};
 function string(){const start=i++;let escape=false;while(i<text.length){const c=text[i++];if(escape){escape=false;continue}if(c==='\\'){escape=true;continue}if(c==='"'){try{return {value:JSON.parse(text.slice(start,i)),complete:true}}catch{return {complete:false}}}}
  let part=text.slice(start+1);while(part){try{return {value:JSON.parse('"'+part+'"'),complete:false}}catch{part=part.slice(0,-1)}}return {value:'',complete:false};}
 function value(){ws();const c=text[i];if(c==='"')return string();if(c==='{'||c==='['){const array=c==='[',out=array?[]:{};i++;ws();if(text[i]===(array?']':'}')){i++;return {value:out,complete:true}}while(i<text.length){ws();let key;if(!array){if(text[i]!=='"')break;const k=string();if(!k.complete)break;key=k.value;ws();if(text[i++]!==':')break}const v=value();if(v.value===undefined)break;if(array)out.push(v.value);else out[key]=v.value;if(!v.complete)break;ws();if(text[i]===(array?']':'}')){i++;return {value:out,complete:true}}if(text[i]!==',')break;i++}return {value:out,complete:false}}
  const start=i;while(i<text.length&&!/[\s,}\]]/.test(text[i]))i++;if(i===text.length)return {complete:false};try{return {value:JSON.parse(text.slice(start,i)),complete:true}}catch{return {complete:false}}}
 const parsed=value();
 if(complete){if(!parsed.complete)throw Object.assign(Error('Incomplete JSON response'),{code:'INCOMPLETE_JSON'});return JSON.parse(text.slice(0,i))}
 return parsed.value;
}

// Final replies may have trailing commentary, but their first JSON value must be complete.
export function parseCompletePrefix(text){try{return JSON.parse(text)}catch{return parsePrefix(text,{complete:true})}}
