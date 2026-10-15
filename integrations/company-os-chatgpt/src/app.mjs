import { App, applyDocumentTheme, applyHostStyleVariables } from '@modelcontextprotocol/ext-apps';
import { OpenAIExtensions } from '@openai/mcp-extensions/app';
const app = new App({ name: 'Company OS Work & Evidence', version: '0.1.0' });
new OpenAIExtensions(app);
const root = document.querySelector('main');
function element(tag, text) { const node = document.createElement(tag); if (text !== undefined) node.textContent = text; return node; }
function renderResult(result, target) {
  target.replaceChildren();
  const envelope = result.structuredContent;
  target.append(element('p', envelope?.presentation?.summary ?? result.content?.filter(x => x.type === 'text').map(x => x.text).join('\n') ?? 'No result returned.'));
  if (result.isError || (envelope?.outcome && envelope.outcome.state !== 'succeeded')) target.append(element('strong', 'Needs review — this read did not establish completion.'));
  const data = envelope?.data;
  const rows = Array.isArray(data) ? data : ['tasks', 'runs', 'approvals', 'items'].map(key => data?.[key]).find(Array.isArray);
  if (rows) {
    const list = element('ul');
    for (const row of rows) list.append(element('li', `${row.title ?? row.name ?? row.task_id ?? row.id ?? 'Item'} · ${row.state ?? row.status ?? 'Status unavailable'}`));
    if (!rows.length) list.append(element('li', 'No items returned.'));
    target.append(list);
  }
  const detail = element('details'); detail.append(element('summary', 'Source data and evidence'));
  detail.append(element('pre', JSON.stringify(envelope ?? result.content, null, 2))); target.append(detail);
}
function render(result) {
  if (!result.structuredContent?.sections) return;
  root.replaceChildren(element('h1', 'Work & Evidence'), element('p', `Connected company: ${result.structuredContent.company_id}`), element('p', 'Latest observed data · up to 20 items per list'));
  for (const [name, data] of Object.entries(result.structuredContent.sections)) {
    const section = element('section'); section.append(element('h2', name[0].toUpperCase() + name.slice(1))); const body = element('div'); renderResult(data, body); section.append(body); root.append(section);
  }
  const form = element('form'); const label = element('label', 'Run ID'); const input = element('input'); input.required = true; input.id = 'run-id'; label.htmlFor = input.id;
  const button = element('button', 'Inspect run evidence'); button.type = 'submit'; const output = element('section'); output.setAttribute('aria-live', 'polite');
  form.append(label, input, button); root.append(form, output);
  form.addEventListener('submit', async event => {
    event.preventDefault(); button.disabled = true;
    try { renderResult(await app.callServerTool({ name: 'company_os_run_story', arguments: { run_id: input.value.trim() } }), output); }
    catch { output.replaceChildren(element('p', 'Run evidence could not be retrieved. Check the run ID and connection.')); }
    finally { button.disabled = false; }
  });
  const refresh = element('button', 'Refresh company work'); root.append(refresh);
  refresh.addEventListener('click', async () => { refresh.disabled = true; try { render(await app.callServerTool({ name: 'company_os_work_evidence', arguments: {} })); } catch { refresh.disabled = false; refresh.textContent = 'Refresh failed — retry'; } });
}
function theme(context) { if (context?.theme) applyDocumentTheme(context.theme); if (context?.styles?.variables) applyHostStyleVariables(context.styles.variables); }
app.ontoolresult = render;
app.addEventListener('hostcontextchanged', theme);
await app.connect();
theme(app.getHostContext());
