import { cpSync, mkdirSync } from 'node:fs';
import { resolve } from 'node:path';

for (const target of ['public/cesium', 'dist/cesium']) {
  mkdirSync(target, { recursive: true });
  for (const directory of ['Workers', 'Assets', 'Widgets', 'ThirdParty']) {
    cpSync(resolve('node_modules/cesium/Build/Cesium', directory), resolve(target, directory), { recursive: true });
  }
}
