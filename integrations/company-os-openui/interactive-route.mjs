import React from 'react';
import { defineComponent } from '@openuidev/react-lang';
import { z } from 'zod/v4';

const h = React.createElement;
const text = z.string().min(1).max(8000);
const stop = z.object({
  id: z.string().regex(/^[A-Za-z][A-Za-z0-9_-]{0,31}$/),
  label: z.string().min(1).max(120),
  latitude: z.number().finite().min(-90).max(90),
  longitude: z.number().finite().min(-180).max(180),
  category: z.string().min(1).max(60),
  summary: z.string().max(500),
  suggested: z.boolean(),
}).strict();
const props = z.object({
  title: text,
  stops: z.array(stop).min(1).max(20),
  caption: text,
}).strict().refine(value => new Set(value.stops.map(item => item.id)).size === value.stops.length, 'Duplicate stop');

/** Coordinates are projected to a padded viewport; the line is not a road route. */
export function routeCoordinates(stops) {
  if (!stops.length) return [];
  const latitudes = stops.map(stop => stop.latitude);
  const longitudes = stops.map(stop => stop.longitude);
  const north = Math.max(...latitudes);
  const south = Math.min(...latitudes);
  const east = Math.max(...longitudes);
  const west = Math.min(...longitudes);
  return stops.map(stop => ({
    x: 12 + (east === west ? 0.5 : (stop.longitude - west) / (east - west)) * 76,
    y: 12 + (north === south ? 0.5 : (north - stop.latitude) / (north - south)) * 76,
  }));
}

function RouteExplorerView({props: route}) {
  const [overrides, setOverrides] = React.useState({});
  const [selected, setSelected] = React.useState(null);
  const [category, setCategory] = React.useState('All');
  const active = route.stops.filter(stop => overrides[stop.id] ?? !stop.suggested);
  const filtered = route.stops.filter(stop => category === 'All' || stop.category === category);
  const visible = filtered.length ? filtered : route.stops;
  const current = visible.find(stop => stop.id === selected)
    ?? visible.find(stop => active.some(item => item.id === stop.id)) ?? visible[0];
  const coordinates = routeCoordinates(route.stops);
  const byId = new Map(route.stops.map((stop, index) => [stop.id, coordinates[index]]));
  const categories = ['All', ...new Set(route.stops.map(stop => stop.category))];
  const routeLine = active.map(stop => byId.get(stop.id)).map(point => `${point.x},${point.y}`).join(' ');
  const toggle = stop => setOverrides(previous => ({...previous,
    [stop.id]: !(previous[stop.id] ?? !stop.suggested)}));
  return h('section', {className: 'oui-card oui-route'},
    h('h3', null, route.title),
    h('p', {className: 'oui-caption'}, `${active.length} of ${route.stops.length} stops in your route`),
    h('div', {className: 'oui-route-map', 'aria-label': `Coordinate overview for ${route.title}`},
      h('svg', {viewBox: '0 0 100 100', preserveAspectRatio: 'none', 'aria-hidden': 'true'},
        h('polyline', {points: routeLine, fill: 'none', stroke: 'var(--zeron-accent)', strokeWidth: 0.8,
          strokeDasharray: '2 1.5', vectorEffect: 'non-scaling-stroke'})),
      visible.map(stop => {
        const point = byId.get(stop.id);
        const included = overrides[stop.id] ?? !stop.suggested;
        return h('button', {key: stop.id, type: 'button', className: `oui-route-pin ${included ? 'is-active' : ''}`,
          style: {left: `${point.x}%`, top: `${point.y}%`}, 'aria-label': `Show ${stop.label}`,
          'aria-pressed': current.id === stop.id, onClick: () => setSelected(stop.id)},
          active.findIndex(item => item.id === stop.id) + 1 || '+');
      })),
    h('div', {className: 'oui-route-filters', 'aria-label': 'Filter stops'}, categories.map(item =>
      h('button', {key: item, type: 'button', 'aria-pressed': category === item,
        onClick: () => setCategory(item)}, item))),
    h('div', {className: 'oui-route-content'},
      h('ol', {className: 'oui-route-list'}, visible.map(stop => {
        const included = overrides[stop.id] ?? !stop.suggested;
        return h('li', {key: stop.id},
          h('button', {type: 'button', 'aria-current': current.id === stop.id ? 'true' : undefined,
            onClick: () => setSelected(stop.id)}, `${included ? '●' : '○'} ${stop.label}`));
      })),
      h('div', {className: 'oui-route-detail'},
        h('p', {className: 'oui-caption'}, current.category),
        h('h4', null, current.label),
        h('p', null, current.summary),
        h('p', {className: 'oui-coordinates'}, `${current.latitude.toFixed(4)}°, ${current.longitude.toFixed(4)}°`),
        h('button', {type: 'button', onClick: () => toggle(current)},
          overrides[current.id] ?? !current.suggested ? 'Remove from route' : 'Add to route'))),
    h('p', {className: 'oui-caption'}, route.caption),
    h('p', {className: 'oui-caption'}, 'Straight connections show stop order; they are not travel directions. Changes stay in this view.'));
}

export const RouteExplorer = defineComponent({
  name: 'RouteExplorer',
  description: 'Editable local itinerary with coordinate map, categories, and optional suggested stops. Provide sourced coordinates. Connections are illustrative, never travel directions. No images or network requests.',
  props,
  component: RouteExplorerView,
});
