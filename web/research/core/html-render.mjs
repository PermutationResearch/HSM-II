// Visual replies are private conversation content, not external resource URLs.
export function createHtmlRenderTool() {
  return {
    name:'html_render',
    description:'Render a self-contained HTML/SVG visual inline in the conversation when a custom interactive chart, comparison, diagram or report will clarify the answer. Use compact typography, meaningful labels and scales, and the current theme variables. Use only supplied information and tool evidence; do not invent prices or results. Identify sources, observation times and relevant assumptions. Inline JavaScript can provide local interactions inside an isolated sandbox; use window.openai.widgetState and window.openai.setWidgetState({modelContent:null,privateContent:{...}}) to restore a small selection when revisiting this visual. State is browser-local and not visible to the assistant. Network requests, external resources and forms are unavailable. Prefer visualize_data for supported structured financial charts.',
    inputSchema:{type:'object',properties:{title:{type:'string',maxLength:120},html:{type:'string',maxLength:16000}},required:['title','html'],additionalProperties:false},
    handler:({title,html})=>{
      if(!title.trim()||!html.trim())throw new Error('A title and nonempty HTML are required');
      return {title:title.trim(),html,note:'Agent-generated visual; verify values against the cited source cards.'};
    },
  };
}
