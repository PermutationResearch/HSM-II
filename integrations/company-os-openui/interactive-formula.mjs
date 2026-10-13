import React from 'react';
import { defineComponent } from '@openuidev/react-lang';
import { catalogByName } from './catalog.mjs';
import { formulaLiteral, formulaOperators } from './schemas.mjs';

const h = React.createElement;
const operators = formulaOperators;
const literal = formulaLiteral;

/** Evaluate a bounded postfix arithmetic expression. Generated text is never code. */
export function evaluateFormula(tokens, values) {
  if (!Array.isArray(tokens) || tokens.length > 48) return null;
  const stack = [];
  for (const token of tokens) {
    if (typeof token !== 'string') return null;
    if (token.startsWith('@')) {
      const value = values[token.slice(1)];
      if (!Number.isFinite(value)) return null;
      stack.push(value);
    } else if (literal.test(token) && Math.abs(Number(token)) <= 1e9) {
      stack.push(Number(token));
    } else if (operators.has(token) && stack.length >= 2) {
      const right = stack.pop();
      const left = stack.pop();
      const result = token === '+' ? left + right
        : token === '-' ? left - right
        : token === '*' ? left * right
        : token === '/' ? left / right
        : token === 'min' ? Math.min(left, right) : Math.max(left, right);
      if (!Number.isFinite(result) || Math.abs(result) > 1e15) return null;
      stack.push(result);
    } else {
      return null;
    }
  }
  return stack.length === 1 && Number.isFinite(stack[0]) ? stack[0] : null;
}

function display(value, output) {
  if (value == null) return 'Unavailable for these inputs';
  if (output.format === 'currency') return new Intl.NumberFormat('en-US', {style: 'currency', currency: output.currency ?? 'USD'}).format(value);
  if (output.format === 'percent') return new Intl.NumberFormat('en-US', {style: 'percent', maximumFractionDigits: 2}).format(value);
  return new Intl.NumberFormat('en-US', {maximumFractionDigits: 4}).format(value);
}

function FormulaToolView({props: tool}) {
  const [selected, setSelected] = React.useState({});
  const prefix = React.useId();
  const values = Object.fromEntries(tool.inputs.map(input => [input.id,
    Math.min(input.max, Math.max(input.min, selected[input.id] ?? input.initial))]));
  return h('section', {className: 'oui-card oui-tool'},
    h('h3', null, tool.title),
    h('div', {className: 'oui-tool-inputs'}, tool.inputs.map(input => {
      const control = `${prefix}-${input.id}`;
      return h('div', {key: input.id},
        h('label', {htmlFor: control}, input.label, ' ', h('strong', null, values[input.id])),
        h('input', {id: control, type: 'range', min: input.min, max: input.max, step: input.step,
          value: values[input.id], onChange: event => setSelected(previous => ({...previous, [input.id]: Number(event.target.value)}))}));
    })),
    h('div', {className: 'oui-tool-results', 'aria-live': 'polite'}, tool.outputs.map((output, index) =>
      h('dl', {key: index}, h('dt', null, output.label), h('dd', null, display(evaluateFormula(output.tokens, values), output))))),
    h('p', {className: 'oui-text oui-caption'}, tool.caption));
}

export const FormulaTool = defineComponent({...catalogByName.get('FormulaTool'), component: FormulaToolView});
