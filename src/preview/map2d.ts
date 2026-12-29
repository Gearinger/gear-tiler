import type { Map } from 'maplibre-gl';
import maplibreWorkerUrl from 'maplibre-gl/dist/maplibre-gl-worker.mjs?worker&url';

export async function renderMap2d(props: {url:string;kind:string;format:string}, container: HTMLElement, basemapUrl: string, isCurrent: () => boolean, setMap: (map: Map) => void) {
      const ml = await import('maplibre-gl');
      if (!isCurrent()) return;
      ml.setWorkerUrl(maplibreWorkerUrl);
      const base = props.url.replace(/\/asset$/, '');
      let source: any;
      let layers: any[] = [];
      let center: [number,number] = [0,0];
      let zoom = 1;
      let bounds: [number,number,number,number] | undefined;
      function location(metadata:any) {
        const value=typeof metadata.bounds==='string'?metadata.bounds.split(',').map(Number):metadata.bounds;
        if (Array.isArray(value) && value.length === 4 && value.every(Number.isFinite)
            && value[0] < value[2] && value[1] < value[3]) {
          bounds = value as [number,number,number,number];
        }
        const point=typeof metadata.center==='string'?metadata.center.split(',').map(Number):metadata.center;
        if(Array.isArray(point)&&point.length>=2&&point.every(Number.isFinite)){center=[point[0],point[1]];zoom=point[2]||zoom;}
      }
      if (props.kind === 'raster') {
        const metadata=await fetch(`${base}/metadata.json`).then(r=>r.ok?r.json():{}).catch(()=>({}));
        location(metadata);
        source = {type:'raster',tiles:[`${base}/{z}/{x}/{y}.png`],tileSize:256,minzoom:Number(metadata.minzoom||0),maxzoom:Number(metadata.maxzoom||22)};
        layers=[{id:'imagery',type:'raster',source:'data'}];
      } else {
        let metadata: any;
        if (props.format === 'PMTiles') {
          const pm = await import('pmtiles');
          const protocol = new pm.Protocol();
          ml.addProtocol('pmtiles',protocol.tile);
          const archive = new pm.PMTiles(props.url);
          metadata=await archive.getMetadata();
          const header=await archive.getHeader();
          center=[header.centerLon,header.centerLat];zoom=header.centerZoom;bounds=[header.minLon,header.minLat,header.maxLon,header.maxLat];
          source={type:'vector',url:`pmtiles://${props.url}`};
        } else {
          metadata=await fetch(`${base}/metadata.json`).then(r=>r.json());
          if (typeof metadata.json==='string') metadata={...metadata,...JSON.parse(metadata.json)};
          location(metadata);
          source={type:'vector',tiles:[`${base}/{z}/{x}/{y}.pbf`],minzoom:Number(metadata.minzoom||0),maxzoom:Number(metadata.maxzoom||22)};
        }
        for (const layer of metadata.vector_layers||[]) {
          const id=layer.id;
          layers.push({id:`${id}-fill`,type:'fill',source:'data','source-layer':id,filter:['==',['geometry-type'],'Polygon'],paint:{'fill-color':'#63c3b6','fill-opacity':.55}}, {id:`${id}-line`,type:'line',source:'data','source-layer':id,filter:['!=',['geometry-type'],'Point'],paint:{'line-color':'#a4e4de','line-width':1.5}}, {id:`${id}-point`,type:'circle',source:'data','source-layer':id,filter:['==',['geometry-type'],'Point'],paint:{'circle-color':'#ffbb6c','circle-radius':4}});
        }
      }
      if (!isCurrent()) return;
      if (bounds && !source.url) source.bounds = bounds;
      const map=new ml.Map({container,center,zoom,style:{version:8,sources:{basemap:{type:'raster',tiles:[basemapUrl],tileSize:256,minzoom:0,maxzoom:5,attribution:'NASA Blue Marble (2004)'},data:source},layers:[{id:'background',type:'background',paint:{'background-color':'#172a35'}},{id:'basemap',type:'raster',source:'basemap'},...layers]}});
      setMap(map);
      map.on('error', event => console.error('二维预览加载失败', event.error));
      map.addControl(new ml.NavigationControl());
      if(bounds) map.fitBounds(bounds,{padding:48,duration:0,maxZoom:20});
}
