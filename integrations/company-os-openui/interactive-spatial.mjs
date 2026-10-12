import React from 'react';
import { defineComponent } from '@openuidev/react-lang';
import { z } from 'zod/v4';

const h = React.createElement;
const text = z.string().min(1).max(8000);
const id = z.string().regex(/^[A-Za-z][A-Za-z0-9_-]{0,31}$/);
const point = z.object({
  id, label: z.string().min(1).max(80),
  x: z.number().finite().min(-100).max(100),
  y: z.number().finite().min(-100).max(100),
  z: z.number().finite().min(-100).max(100),
}).strict();
const edge = z.object({from: id, to: id}).strict();
const props = z.object({
  title: text,
  points: z.array(point).min(2).max(40),
  edges: z.array(edge).min(1).max(100),
  caption: text,
}).strict().superRefine((value, context) => {
  const names = new Set(value.points.map(item => item.id));
  if (names.size !== value.points.length) context.addIssue({code: 'custom', message: 'Duplicate point'});
  if (value.edges.some(link => !names.has(link.from) || !names.has(link.to) || link.from === link.to)) {
    context.addIssue({code: 'custom', message: 'Invalid edge'});
  }
});

/** Perspective projection of a bounded wireframe; angles are in degrees. */
export function projectSpatial(points, yaw, pitch) {
  const extent = Math.max(1, ...points.map(point => Math.hypot(point.x, point.y, point.z)));
  const a = yaw * Math.PI / 180;
  const b = pitch * Math.PI / 180;
  return points.map(point => {
    const x = point.x / extent;
    const y = point.y / extent;
    const z = point.z / extent;
    const turnedX = x * Math.cos(a) - z * Math.sin(a);
    const turnedZ = x * Math.sin(a) + z * Math.cos(a);
    const turnedY = y * Math.cos(b) - turnedZ * Math.sin(b);
    const depth = y * Math.sin(b) + turnedZ * Math.cos(b);
    const perspective = 100 / (3.4 - depth);
    return {x: 50 + turnedX * perspective, y: 50 - turnedY * perspective, depth};
  });
}

function SpatialExplorerView({props: scene}) {
  const [yaw, setYaw] = React.useState(35);
  const [pitch, setPitch] = React.useState(20);
  const prefix = React.useId();
  const projected = projectSpatial(scene.points, yaw, pitch);
  const byId = new Map(scene.points.map((point, index) => [point.id, projected[index]]));
  return h('section', {className: 'oui-card oui-spatial'},
    h('h3', null, scene.title),
    h('svg', {viewBox: '0 0 100 100', role: 'img', 'aria-label': `${scene.title}. Rotatable 3D wireframe. ${scene.caption}`},
      h('title', null, scene.title),
      h('desc', null, scene.points.map(point => point.label).join(', ')),
      scene.edges.map((link, index) => {
        const from = byId.get(link.from);
        const to = byId.get(link.to);
        return h('line', {key: index, x1: from.x, y1: from.y, x2: to.x, y2: to.y,
          stroke: 'var(--zeron-accent)', strokeWidth: 0.5, opacity: 0.75});
      }),
      scene.points.map((point, index) => {
        const location = projected[index];
        return h('g', {key: point.id},
          h('circle', {cx: location.x, cy: location.y, r: 1.15, fill: 'var(--zeron-accent)'}),
          h('text', {x: location.x + 1.8, y: location.y - 1.2, fontSize: 2.4,
            fill: 'var(--zeron-text)'}, point.label));
      })),
    h('div', {className: 'oui-spatial-controls'},
      h('div', null, h('label', {htmlFor: `${prefix}-yaw`}, `Yaw ${yaw}°`),
        h('input', {id: `${prefix}-yaw`, type: 'range', min: -180, max: 180, step: 1, value: yaw,
          onChange: event => setYaw(Number(event.target.value))})),
      h('div', null, h('label', {htmlFor: `${prefix}-pitch`}, `Pitch ${pitch}°`),
        h('input', {id: `${prefix}-pitch`, type: 'range', min: -89, max: 89, step: 1, value: pitch,
          onChange: event => setPitch(Number(event.target.value))})),
      h('button', {type: 'button', onClick: () => {setYaw(35); setPitch(20);}}, 'Reset view')),
    h('p', {className: 'oui-caption'}, scene.caption));
}

export const SpatialExplorer = defineComponent({
  name: 'SpatialExplorer',
  description: 'Interactive 3D wireframe diagram with yaw and pitch controls. Define labeled points and edges from known geometry; state whether coordinates are illustrative. No assets, code, or network.',
  props,
  component: SpatialExplorerView,
});
