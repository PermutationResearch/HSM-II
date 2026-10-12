import test from 'node:test';
import assert from 'node:assert/strict';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { Renderer } from '@openuidev/react-lang';
import { library } from '../library.mjs';
import { validateVisual } from '../validate.mjs';
import { evaluateFormula } from '../interactive-formula.mjs';
import { routeCoordinates } from '../interactive-route.mjs';
import { projectSpatial } from '../interactive-spatial.mjs';

const render = source => renderToStaticMarkup(React.createElement(Renderer, {
  response: source, library, toolProvider: null, publishObservability: false,
}));

test('generated arithmetic tool evaluates bounded formulas without code execution', () => {
  const source = 'root = Stack([FormulaTool("Split a bill", [{id:"total",label:"Bill",initial:80,min:0,max:500,step:1},{id:"people",label:"People",initial:4,min:1,max:20,step:1}], [{label:"Per person",tokens:["@total","@people","/"],format:"currency"}], "Illustrative amounts in USD")])';
  validateVisual(source);
  const html = render(source);
  assert.match(html, /Split a bill/);
  assert.match(html, /type="range"/);
  assert.match(html, /\$20\.00/);
  assert.equal(evaluateFormula(['@total', '@people', '/'], {total: 80, people: 4}), 20);
  assert.equal(evaluateFormula(['@total', '@people', '/'], {total: 80, people: 0}), null);
  for (const tokens of ['["@total","eval"]', '["@missing","1","+"]', '["1","+"]', '["999999999999999999999999999"]']) {
    assert.throws(() => validateVisual(source.replace('["@total","@people","/"]', tokens)));
  }
});

test('editable route renders local map pins and validates coordinates and references', () => {
  const source = 'root = Stack([RouteExplorer("City walk", [{id:"park",label:"Park",latitude:43.65,longitude:-79.38,category:"Outside",summary:"Start here",suggested:false},{id:"museum",label:"Museum",latitude:43.66,longitude:-79.39,category:"Culture",summary:"Optional stop",suggested:true}], "Coordinate overview; connections are illustrative, not directions")])';
  validateVisual(source);
  const html = render(source);
  assert.match(html, /City walk/);
  assert.match(html, /Park/);
  assert.match(html, /Museum/);
  assert.match(html, /Remove from route/);
  const coordinates = routeCoordinates([{latitude:43.65,longitude:-79.38},{latitude:43.66,longitude:-79.39}]);
  assert.equal(coordinates.length, 2);
  assert.ok(coordinates.every(point => point.x >= 0 && point.x <= 100 && point.y >= 0 && point.y <= 100));
  assert.throws(() => validateVisual(source.replace('latitude:43.65', 'latitude:143.65')));
  assert.throws(() => validateVisual(source.replace('id:"museum"', 'id:"park"')));
});

test('3D explainer projects points and rejects missing edges', () => {
  const source = 'root = Stack([SpatialExplorer("Axes", [{id:"origin",label:"Origin",x:0,y:0,z:0},{id:"wing",label:"Wing",x:1,y:0,z:0}], [{from:"origin",to:"wing"}], "Illustrative 3D coordinates")])';
  validateVisual(source);
  const html = render(source);
  assert.match(html, /Axes/);
  assert.match(html, /Yaw/);
  assert.match(html, /Pitch/);
  assert.match(html, /<svg/);
  const projected = projectSpatial([{x:0,y:0,z:0},{x:1,y:0,z:0}], 0, 0);
  assert.notEqual(projected[0].x, projected[1].x);
  assert.throws(() => validateVisual(source.replace('to:"wing"', 'to:"missing"')));
});
