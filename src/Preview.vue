<script setup lang="ts">
import { onMounted, onUnmounted, ref, watch } from 'vue';
import type { Map } from 'maplibre-gl';
import type { Viewer } from 'cesium';
import { renderMap2d } from './preview/map2d';
import { renderScene3d } from './preview/scene3d';
import 'maplibre-gl/dist/maplibre-gl.css';
import 'cesium/Build/Cesium/Widgets/widgets.css';

const props = defineProps<{url:string;kind:string;format:string}>();
const container = ref<HTMLElement>();
const error = ref('');
const localPreview = ref(false);
let map: Map | undefined;
let viewer: Viewer | undefined;
let generation = 0;
function clear() { map?.remove(); map=undefined; viewer?.destroy(); viewer=undefined; }

async function render() {
  const current = ++generation;
  clear(); error.value=''; localPreview.value=false;
  if (!props.url || !container.value) return;
  try {
    const basemapUrl = new URL('basemap/', document.baseURI).href + '{z}/{x}/{y}.jpg';
    if (props.kind === 'vector' || props.kind === 'raster') {
      await renderMap2d(props, container.value, basemapUrl, () => current === generation, value => { map = value; });
    } else {
      await renderScene3d(props, container.value, basemapUrl, () => current === generation, value => { viewer = value; }, () => { localPreview.value = true; });
    }
  } catch(e) { if (current===generation) { console.error('预览初始化失败', e); error.value=String(e); } }
}
onMounted(render);
watch(()=>[props.url,props.kind,props.format],render,{flush:'post'});
onUnmounted(()=>{generation++;clear();});
</script>
<template><div class="preview-content"><div ref="container" class="preview-canvas"></div><div v-if="localPreview" class="preview-notice">本地坐标预览 · 临时放置于北京附近，不改变切片成果</div><div v-if="error" class="preview-error">{{error}}</div></div></template>
<style scoped>.preview-content,.preview-canvas{position:absolute;inset:0}.preview-notice{position:absolute;top:12px;left:12px;padding:7px 10px;background:#18242de6;color:#e5eef1;border-radius:5px;font-size:12px}.preview-error{position:absolute;left:12px;right:12px;bottom:12px;padding:10px;background:#18242de6;color:#ffb7aa;border-radius:5px;overflow-wrap:anywhere}</style>
