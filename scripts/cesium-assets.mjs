import { cpSync, existsSync, mkdirSync } from 'node:fs';
import { resolve } from 'node:path';
import { execFileSync } from 'node:child_process';

if (!existsSync('public/basemap/5/31/31.jpg')) {
  mkdirSync('public', { recursive: true });
  execFileSync('tar', ['-xzf', 'scripts/basemap.tar.gz', '-C', 'public']);
}

for (const target of ['public/cesium', 'dist/cesium']) {
  mkdirSync(target, { recursive: true });
  for (const directory of ['Workers', 'Assets', 'Widgets', 'ThirdParty']) {
    cpSync(resolve('node_modules/cesium/Build/Cesium', directory), resolve(target, directory), { recursive: true });
  }
}
