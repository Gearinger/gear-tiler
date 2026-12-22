<script setup lang="ts">
import { onUnmounted, ref, watch } from 'vue';
import type { Map } from 'maplibre-gl';
import type { Viewer } from 'cesium';
import 'maplibre-gl/dist/maplibre-gl.css';
import 'cesium/Build/Cesium/Widgets/widgets.css';

const props = defineProps<{url:string;kind:string;format:string}>();
const container = ref<HTMLElement>();
const error = ref('');
let map: Map | undefined;
let viewer: Viewer | undefined;
let generation = 0;
function clear() { map?.remove(); map=undefined; viewer?.destroy(); viewer=undefined; }

async function render() {
  const current = ++generation;
  clear(); error.value='';
  if (!props.url || !container.value) return;
  try {
    if (props.kind === 'vector' || props.kind === 'raster') {
      const ml = await import('maplibre-gl');
      if (current !== generation || !container.value) return;
      const base = props.url.replace(/\/asset$/, '');
      let source: any;
      let layers: any[] = [];
      let center: [number,number] = [0,0];
      let zoom = 1;
      let bounds: [number,number,number,number] | undefined;
      function location(metadata:any) {
        const value=typeof metadata.bounds==='string'?metadata.bounds.split(',').map(Number):metadata.bounds;
        if(Array.isArray(value)&&value.length===4&&value.every(Number.isFinite)) bounds=value as [number,number,number,number];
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
      if (current !== generation || !container.value) return;
      map=new ml.Map({container:container.value,center,zoom,style:{version:8,sources:{data:source},layers:[{id:'background',type:'background',paint:{'background-color':'#172a35'}},...layers]}});
      map.addControl(new ml.NavigationControl());
      if(bounds) map.fitBounds(bounds,{padding:48,duration:0,maxZoom:20});
    } else {
      (window as any).CESIUM_BASE_URL='/cesium/';
      const C=await import('cesium');
      if (current !== generation || !container.value) return;
      viewer=new C.Viewer(container.value,{baseLayer:false,globe:false,geocoder:false,baseLayerPicker:false,animation:false,timeline:false,sceneModePicker:false,homeButton:false,infoBox:false,navigationHelpButton:false});
      const tiles=await C.Cesium3DTileset.fromUrl(`${props.url}/tileset.json`);
      if (current !== generation || !viewer) return;
      viewer.scene.primitives.add(tiles);
      await viewer.zoomTo(tiles);
    }
  } catch(e) { if (current===generation) error.value=String(e); }
}
watch(()=>[props.url,props.kind,props.format],render,{immediate:true,flush:'post'});
onUnmounted(()=>{generation++;clear();});
</script>
<template><div class="preview-content"><div ref="container" class="preview-canvas"></div><div v-if="error" class="preview-error">{{error}}</div></div></template>
<style scoped>.preview-content,.preview-canvas{position:absolute;inset:0}.preview-error{position:absolute;left:12px;right:12px;bottom:12px;padding:10px;background:#18242de6;color:#ffb7aa;border-radius:5px;overflow-wrap:anywhere}</style>
