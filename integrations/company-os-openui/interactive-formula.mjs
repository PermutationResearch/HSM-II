import React from 'react';
import { defineComponent } from '@openuidev/react-lang';
import { z } from 'zod/v4';

const h = React.createElement;
const id = z.string().regex(/^[A-Za-z][A-Za-z0-9_]{0,31}$/);
const text = z.string().min(1).max(8000);
const number = z.number().finite().min(-1e9).max(1e9);
const operators = new Set(['+', '-', '*', '/', 'min', 'max']);
const literal = /^-?(?:\d+(?:\.\d*)?|\.\d+)$/;

function validateTokens(tokens, names) {
  let depth = 0;
  for (const token of tokens) {
    const boundedLiteral = literal.test(token) && Number.isFinite(Number(token)) && Math.abs(Number(token)) <= 1e9;
    if ((token.startsWith('@') && names.has(token.slice(1))) || boundedLiteral) {
      depth++;
    } else if (operators.has(token) && depth >= 2) {
      depth--;
    } else {
      return false;
    }
  }
  return depth === 1;
}

const props = z.object({
  title: text,
  inputs: z.array(z.object({
    id, label: text, initial: number, min: number, max: number,
    step: z.number().finite().positive().max(1e9),
  }).strict()).min(1).max(8),
  outputs: z.array(z.object({
    label: text,
    tokens: z.array(z.string().min(1).max(32)).min(1).max(48),
    format: z.enum(['number', 'currency', 'percent']),
    currency: z.enum(['USD', 'CAD', 'EUR', 'GBP']).optional(),
  }).strict()).min(1).max(8),
  caption: text,
}).strict().superRefine((value, context) => {
  const names = new Set(value.inputs.map(input => input.id));
  if (names.size !== value.inputs.length) context.addIssue({code: 'custom', message: 'Duplicate input'});
  for (const input of value.inputs) {
    if (input.min > input.initial || input.initial > input.max) context.addIssue({code: 'custom', message: 'Initial value outside range'});
  }
  for (const output of value.outputs) {
    if (!validateTokens(output.tokens, names)) context.addIssue({code: 'custom', message: 'Invalid formula'});
  }
});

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

export const FormulaTool = defineComponent({
  name: 'FormulaTool',
  description: 'Local interactive arithmetic tool. Output tokens use postfix notation: @input, numeric constants, then + - * / min max. No code, network call, or action. State data source and assumptions in caption.',
  props,
  component: FormulaToolView,
});
