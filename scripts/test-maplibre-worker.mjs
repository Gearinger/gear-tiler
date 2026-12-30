import { readdir } from 'node:fs/promises';
import { pathToFileURL } from 'node:url';
import { resolve } from 'node:path';

// Exercise the built worker itself: the regression occurred only after bundling.
class WorkerGlobalScopeMock {
  addEventListener() {}
  removeEventListener() {}
  postMessage() {}
}
globalThis.WorkerGlobalScope = WorkerGlobalScopeMock;
globalThis.self = new WorkerGlobalScopeMock();
globalThis.location = { origin: 'http://localhost', href: 'http://localhost/' };
globalThis.ImageData = class {};

try {
  const files = await readdir('dist/assets');
  const workers = files.filter(name => /^maplibre-gl-worker-.*\.js$/.test(name));
  if (workers.length !== 1) throw new Error(`Expected one MapLibre worker, found ${workers.length}`);
  await import(pathToFileURL(resolve('dist/assets', workers[0])).href);
  if (!self.worker) throw new Error('MapLibre worker did not initialize');
  await self.worker.actor.messageHandlers.SL('test-map', [{
    id: 'test-fill',
    type: 'fill',
    source: 'data',
    'source-layer': 'test',
    filter: ['==', ['geometry-type'], 'Polygon'],
    paint: { 'fill-color': '#63c3b6' },
  }]);
  console.log('Built MapLibre worker initialized a vector layer successfully.');
  // MapLibre keeps a MessageChannel open in worker contexts.
  process.exit(0);
} catch (error) {
  console.error(error);
  process.exit(1);
}
