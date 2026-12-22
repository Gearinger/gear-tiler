<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';
import { invoke } from '@tauri-apps/api/core';
import { getVersion } from '@tauri-apps/api/app';
import packageData from '../package.json';
import Preview from './Preview.vue';

type Engine = { id: string; name: string; icon: string; formats: string; outputs: string[] };
const engines: Engine[] = [
  { id: 'vector', name: '矢量切片', icon: '⌑', formats: 'SHP、FlatGeobuf', outputs: ['MVT', 'MBTiles', 'PMTiles'] },
  { id: 'raster', name: '栅格切片', icon: '▤', formats: 'GeoTIFF', outputs: ['XYZ', 'MBTiles'] },
  { id: 'model', name: '模型切片', icon: '◇', formats: 'OBJ、FBX、GLTF、GLB', outputs: ['3D Tiles 1.1'] },
  { id: 'pointcloud', name: '点云切片', icon: '⠿', formats: 'LAS、LAZ、PLY', outputs: ['3D Tiles 1.1'] },
  { id: 'osgb', name: 'OSGB 切片', icon: '▧', formats: 'OSGB 数据目录', outputs: ['3D Tiles 1.1'] },
  { id: 'splat', name: '3DGS 切片', icon: '✺', formats: 'PLY、SPZ、SPLAT', outputs: ['Gaussian splat 3D Tiles'] },
];
const engine = ref(engines[0]);
const selectedInputs = ref<string[]>([]);
const manualPath = ref('');
const showManual = ref(false);
const output = ref('');
const outputIsFolder = ref(true);
const format = ref(engine.value.outputs[0]);
const busy = ref<'probe' | 'submit' | ''>('');
const notice = ref<{ type: 'error' | 'success' | 'info'; text: string }>();
const probeResults = ref<{ path: string; ok: boolean; message: string }[]>([]);
const crs = ref('');
const placeModel = ref(false);
const longitude = ref<number | string>(0), latitude = ref<number | string>(0), height = ref<number | string>(0), heading = ref<number | string>(0), scale = ref<number | string>(1);
const canPlace = computed(() => ['model', 'pointcloud', 'splat'].includes(engine.value.id));
const is2d = computed(() => ['vector', 'raster'].includes(engine.value.id));
const isRaster = computed(() => engine.value.id === 'raster');
type MeshOptions = { obj_divisions: number; obj_lods: number; keep_textures: boolean; simplify: boolean; draco: boolean; texture_compress: boolean; lod: boolean };
const defaultMeshOptions = (): MeshOptions => ({obj_divisions:2,obj_lods:3,keep_textures:true,simplify:true,draco:false,texture_compress:false,lod:false});
const meshOptions = ref<MeshOptions>(defaultMeshOptions());
const isMesh = computed(() => engine.value.id === 'model' || engine.value.id === 'osgb');
type SplatOptions = { chunk_size: number; leaf_size: number; lod_sample_size: number };
const defaultSplatOptions = (): SplatOptions => ({chunk_size:100000,leaf_size:25000,lod_sample_size:8192});
const splatOptions = ref<SplatOptions>(defaultSplatOptions());
const minZoom = ref<number | string>(0), maxZoom = ref<number | string>(5);
const bandMode = ref<'auto' | 'gray' | 'grayAlpha' | 'rgb' | 'rgba'>('auto');
const bands = ref<(number | string)[]>([1, 2, 3, 4]);
const bandLabels = computed(() => bandMode.value === 'gray' ? ['灰度'] : bandMode.value === 'grayAlpha' ? ['灰度', '透明 A'] : bandMode.value === 'rgb' ? ['红 R', '绿 G', '蓝 B'] : bandMode.value === 'rgba' ? ['红 R', '绿 G', '蓝 B', '透明 A'] : []);
const rasterBands = computed(() => isRaster.value && bandMode.value !== 'auto' ? bands.value.slice(0, bandLabels.value.length).map(Number) : null);
type RasterTransparency = { rgb: [number, number, number]; tolerance: number };
const transparencyMode = ref<'none' | 'black' | 'white' | 'custom'>('none');
const transparencyHex = ref('#000000');
const transparencyTolerance = ref<number | string>(0);
const validTransparencyHex = computed(() => /^#[0-9a-fA-F]{6}$/.test(transparencyHex.value.trim()));
const rasterTransparency = computed<RasterTransparency | null>(() => {
  if (!isRaster.value || transparencyMode.value === 'none') return null;
  const color = transparencyMode.value === 'black' ? '#000000' : transparencyMode.value === 'white' ? '#FFFFFF' : transparencyHex.value.trim();
  const rgb = [1,3,5].map(offset => Number.parseInt(color.slice(offset,offset+2),16)) as [number,number,number];
  return { rgb, tolerance: Number(transparencyTolerance.value) };
});
const effectiveCrs = computed(() => canPlace.value && placeModel.value ? `ENU:${longitude.value},${latitude.value},${height.value},${heading.value},${scale.value}` : is2d.value || engine.value.id === 'pointcloud' ? crs.value.trim() || null : null);
const paths = computed(() => manualPath.value.trim() ? [...selectedInputs.value, manualPath.value.trim()].filter((path, index, all) => all.indexOf(path) === index) : selectedInputs.value);
type RasterProfile = { size: [number, number]; bands: { band:number; type:string; colorInterpretation:string | null }[]; suggestedBands:number[]; suggestedMinZoom:number | null; suggestedMaxZoom:number | null };
const profile = ref<RasterProfile>();
const profileLoading = ref(false);
const profileError = ref('');
const zoomTouched = ref(false);
let profileGeneration = 0;
let profileTimer: ReturnType<typeof setTimeout>;
function applySuggestedZooms() {
  if (profile.value?.suggestedMinZoom == null || profile.value?.suggestedMaxZoom == null) return;
  minZoom.value = profile.value.suggestedMinZoom; maxZoom.value = profile.value.suggestedMaxZoom; zoomTouched.value = false;
}
watch([isRaster, () => paths.value.length === 1 ? paths.value[0] : '', () => crs.value.trim()], ([raster,path,sourceCrs]) => {
  const generation = ++profileGeneration;
  clearTimeout(profileTimer); profile.value = undefined; profileError.value = ''; profileLoading.value = false;
  if (!raster || !path) return;
  profileLoading.value = true;
  profileTimer = setTimeout(async () => {
    try {
      const value = await invoke<RasterProfile>('raster_profile', { path, crs: sourceCrs || null });
      if (generation !== profileGeneration) return;
      profile.value = value;
      if (!zoomTouched.value) applySuggestedZooms();
      if (bandMode.value === 'auto') bands.value = [...value.suggestedBands, ...Array.from({length:4},(_,index)=>index+1).filter(band=> !value.suggestedBands.includes(band))].slice(0,4);
    } catch (error) { if (generation === profileGeneration) profileError.value = String(error); }
    finally { if (generation === profileGeneration) profileLoading.value = false; }
  },250);
});
const basename = (path: string) => path.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || path;
function derivedOutput(path: string, folder: string) {
  const name = basename(path).replace(/\.[^.]+$/, '') || 'tiles';
  const extension = format.value === 'MBTiles' ? '.mbtiles' : format.value === 'PMTiles' ? '.pmtiles' : '';
  return `${folder.replace(/[\\/]+$/, '')}\\${name}-${engine.value.id}${extension}`;
}
const outputPaths = computed(() => paths.value.map(path => outputIsFolder.value || paths.value.length > 1 ? derivedOutput(path, output.value.trim()) : output.value.trim()));
const validNumber = (value: number | string, min: number, max: number) => value !== '' && Number.isFinite(Number(value)) && Number(value) >= min && Number(value) <= max;
const validationError = computed(() => {
  if (!paths.value.length) return `请添加${engine.value.id === 'osgb' ? '数据目录' : '输入文件'}。`;
  if (!output.value.trim()) return '请选择输出位置。';
  if (new Set(outputPaths.value.map(path => path.toLowerCase())).size !== outputPaths.value.length) return '多个输入的输出名称相同，请分批建立任务。';
  if (is2d.value && (!validNumber(minZoom.value, 0, 22) || !validNumber(maxZoom.value, 0, 22) || !Number.isInteger(Number(minZoom.value)) || !Number.isInteger(Number(maxZoom.value)) || Number(minZoom.value) > Number(maxZoom.value))) return '切片层级必须为 0–22 的整数，最小层级不能大于最大层级。';
  if (isRaster.value && profileLoading.value) return '正在读取影像参数…';
  if (isRaster.value && paths.value.length === 1 && !zoomTouched.value && !profileLoading.value && (profile.value?.suggestedMinZoom == null || profile.value?.suggestedMaxZoom == null)) return '无法自动建议影像层级，请手动设置最小和最大层级。';
  if (canPlace.value && placeModel.value && (!validNumber(longitude.value,-180,180) || !validNumber(latitude.value,-90,90) || !validNumber(height.value,-Number.MAX_VALUE,Number.MAX_VALUE) || !validNumber(heading.value,-360,360) || !validNumber(scale.value,Number.MIN_VALUE,Number.MAX_VALUE))) return '请检查定位参数：经纬度、朝向及正数缩放比例。';
  if (rasterBands.value && (rasterBands.value.some((value,index) => bands.value[index] === '' || !Number.isInteger(value) || value < 1 || value > 255) || new Set(rasterBands.value).size !== rasterBands.value.length)) return '显示波段必须为互不重复的正整数（1–255）。';
  if (rasterBands.value && profile.value && rasterBands.value.some(band => !profile.value!.bands.some(info => info.band === band))) return '所选波段超出当前影像的实际波段范围。';
  if (isRaster.value && transparencyMode.value !== 'none') {
    if (transparencyMode.value === 'custom' && !validTransparencyHex.value) return '自定义透明色必须为 #RRGGBB 格式，例如 #FFFFFF。';
    if (!validNumber(transparencyTolerance.value,0,255) || !Number.isInteger(Number(transparencyTolerance.value))) return '透明色容差须为 0–255 的整数。';
  }
  if (isMesh.value && (!validNumber(meshOptions.value.obj_divisions,1,5) || !Number.isInteger(meshOptions.value.obj_divisions) || !validNumber(meshOptions.value.obj_lods,1,8) || !Number.isInteger(meshOptions.value.obj_lods))) return 'OBJ 划分深度须为 1–5 的整数，LOD 数量须为 1–8 的整数。';
  if (engine.value.id === 'splat') {
    const {chunk_size,leaf_size,lod_sample_size} = splatOptions.value;
    if (![chunk_size,leaf_size,lod_sample_size].every(Number.isInteger) || !validNumber(chunk_size,1000,1000000) || !validNumber(leaf_size,100,chunk_size) || !validNumber(lod_sample_size,100,leaf_size)) return '3DGS 分块须为 1000–1000000，叶节点与采样数量须依次递减且至少为 100。';
  }
  return '';
});
watch([format, effectiveCrs, paths, rasterBands, rasterTransparency], () => { probeResults.value = []; notice.value = undefined; });
watch(paths, current => { if (current.length > 1) outputIsFolder.value = true; });
function resetForm(item = engine.value) {
  engine.value = item; format.value = item.outputs[0]; selectedInputs.value = []; manualPath.value = ''; showManual.value = false;
  output.value = ''; outputIsFolder.value = true; crs.value = ''; placeModel.value = false;
  longitude.value = latitude.value = height.value = heading.value = 0; scale.value = 1;
  minZoom.value = 0; maxZoom.value = 5; bandMode.value = 'auto'; bands.value = [1, 2, 3, 4];
  transparencyMode.value = 'none'; transparencyHex.value = '#000000'; transparencyTolerance.value = 0;
  meshOptions.value = defaultMeshOptions();
  splatOptions.value = defaultSplatOptions();
  zoomTouched.value = false; profile.value = undefined;
  notice.value = undefined; probeResults.value = [];
}
function switchEngine(item: Engine) { if (!busy.value && item.id !== engine.value.id) resetForm(item); }
async function selectInputs() {
  try {
    const files = await invoke<string[]>('select_inputs', { kind: engine.value.id });
    if (files.length) { selectedInputs.value = [...new Set([...selectedInputs.value, ...files])]; manualPath.value = ''; }
  } catch (error) { notice.value = { type: 'error', text: String(error) }; }
}
function addManualPath() {
  if (!manualPath.value.trim()) return;
  selectedInputs.value = [...new Set([...selectedInputs.value, manualPath.value.trim()])]; manualPath.value = ''; showManual.value = false;
}
async function selectOutput() {
  try { const folder = await invoke<string | null>('select_output'); if (folder) { outputIsFolder.value = true; output.value = folder; } }
  catch (error) { notice.value = { type: 'error', text: String(error) }; }
}
async function check() {
  if (!paths.value.length || busy.value) return;
  notice.value = undefined; busy.value = 'probe'; probeResults.value = [];
  try {
    for (const path of paths.value) {
      try { probeResults.value.push({ path, ok: true, message: await invoke<string>('probe_input', { kind: engine.value.id, path, crs: effectiveCrs.value }) }); }
      catch (error) { probeResults.value.push({ path, ok: false, message: String(error) }); }
    }
    const passed = probeResults.value.filter(result => result.ok).length;
    notice.value = { type: passed === probeResults.value.length ? 'success' : 'error', text: `已检查 ${probeResults.value.length} 项，通过 ${passed} 项。` };
  } finally { busy.value = ''; }
}

type Job = { id: string; spec: { kind: string; input: string; output: string; format: string; min_zoom?: number; max_zoom?: number; crs?: string; raster_bands?: number[]; raster_transparency?: RasterTransparency | null; mesh_options?: MeshOptions | null; splat_options?: SplatOptions | null }; status: string; log: string };
const jobs = ref<Job[]>([]);
const statusNames: Record<string, string> = { queued: '等待', running: '切片中', completed: '已完成', failed: '失败', cancelled: '已取消' };
const selectedJobId = ref('');
const selectedJob = computed(() => jobs.value.find(job => job.id === selectedJobId.value));
const filter = ref<'all' | 'active' | 'completed' | 'failed'>('all');
const counts = computed(() => ({ active: jobs.value.filter(job => ['queued','running'].includes(job.status)).length, completed: jobs.value.filter(job => job.status === 'completed').length, failed: jobs.value.filter(job => ['failed','cancelled'].includes(job.status)).length }));
const filteredJobs = computed(() => [...jobs.value].reverse().filter(job => filter.value === 'all' || filter.value === 'active' && ['queued','running'].includes(job.status) || filter.value === 'completed' && job.status === 'completed' || filter.value === 'failed' && ['failed','cancelled'].includes(job.status)));
const concurrency = ref<number | string>(1);
const queueError = ref('');
const nativeConnected = ref(false);
const version = ref(packageData.version);
const previewUrl = ref(''), previewKind = ref(''), previewFormat = ref(''), previewJob = ref<Job>();
const previewError = ref('');
const jobBusy = ref(false);
let timer: ReturnType<typeof setInterval>;
let refreshing = false;
async function refresh() {
  if (refreshing) return;
  refreshing = true;
  try {
    jobs.value = await invoke<Job[]>('list_jobs'); nativeConnected.value = true;
    if (!selectedJobId.value && jobs.value.length) selectedJobId.value = jobs.value[jobs.value.length - 1].id;
  } catch (error) { nativeConnected.value = false; queueError.value = String(error); }
  finally { refreshing = false; }
}
onMounted(() => {
  refresh(); invoke<number>('get_concurrency').then(value => concurrency.value = value).catch(() => {});
  getVersion().then(value => version.value = value).catch(() => {});
  timer = setInterval(refresh, 1000);
});
onUnmounted(() => { clearInterval(timer); clearTimeout(profileTimer); ++profileGeneration; });
async function updateConcurrency() {
  if (!Number.isInteger(Number(concurrency.value)) || Number(concurrency.value) < 1 || Number(concurrency.value) > 8 || concurrency.value === '') { queueError.value = '并发数须在 1–8 之间。'; return; }
  queueError.value = '';
  try { await invoke('set_concurrency', { value: Number(concurrency.value) }); }
  catch (error) { queueError.value = String(error); }
}
async function submit() {
  if (busy.value || validationError.value) return;
  busy.value = 'submit'; notice.value = undefined;
  const inputs = [...paths.value], destinations = [...outputPaths.value];
  const failed: { path: string; message: string }[] = [];
  let submitted = 0;
  try {
    for (const [index,path] of inputs.entries()) {
      try {
        let lowerZoom = Number(minZoom.value), upperZoom = Number(maxZoom.value);
        if (isRaster.value && !zoomTouched.value && inputs.length > 1) {
          const info = await invoke<RasterProfile>('raster_profile', { path, crs: crs.value.trim() || null });
          if (info.suggestedMinZoom == null || info.suggestedMaxZoom == null) throw new Error('无法建议影像层级，请手动设置批次层级。');
          lowerZoom = info.suggestedMinZoom; upperZoom = info.suggestedMaxZoom;
        }
        const job = await invoke<Job>('enqueue_job', { spec: { kind: engine.value.id, input: path, output: destinations[index], format: format.value, min_zoom: lowerZoom, max_zoom: upperZoom, crs: effectiveCrs.value, raster_bands: rasterBands.value, raster_transparency: rasterTransparency.value, mesh_options: isMesh.value ? {...meshOptions.value} : null, splat_options: engine.value.id==='splat' ? {...splatOptions.value} : null } });
        submitted++; selectedJobId.value = job.id;
      } catch (error) { failed.push({ path, message: String(error) }); }
    }
    filter.value = 'all'; await refresh();
    if (failed.length) {
      notice.value = { type: 'error', text: `成功加入 ${submitted} 项，${failed.length} 项失败。\n${failed.map(item => `${basename(item.path)}：${item.message}`).join('\n')}` };
    } else { notice.value = { type: 'success', text: `${submitted} 个任务已加入队列，完成后可在任务列表中预览。` }; }
  } finally { busy.value = ''; }
}
async function jobAction(command: string, id: string) {
  if (jobBusy.value) return;
  jobBusy.value = true; queueError.value = '';
  try { await invoke(command, { id }); await refresh(); }
  catch (error) { queueError.value = String(error); }
  finally { jobBusy.value = false; }
}
async function openPreview(job: Job) {
  try {
    previewError.value = '';
    previewUrl.value = await invoke<string>('preview_job', { id: job.id }); previewKind.value = job.spec.kind; previewFormat.value = job.spec.format; previewJob.value = job;
    selectedJobId.value = job.id;
  } catch (error) { previewError.value = String(error); }
}
function closePreview() { previewUrl.value = ''; previewJob.value = undefined; previewError.value = ''; }
function engineName(kind: string) { return engines.find(item => item.id === kind)?.name || kind; }
function editJob(job: Job) {
  const target = engines.find(item => item.id === job.spec.kind);
  if (!target || busy.value) return;
  resetForm(target); selectedInputs.value = [job.spec.input]; format.value = job.spec.format;
  outputIsFolder.value = false; output.value = job.spec.output;
  minZoom.value = job.spec.min_zoom ?? 0; maxZoom.value = job.spec.max_zoom ?? 5; zoomTouched.value = true;
  if (job.spec.crs?.startsWith('ENU:')) {
    const placement = job.spec.crs.slice(4).split(',').map(Number);
    if (placement.length === 5 && placement.every(Number.isFinite)) {
      [longitude.value,latitude.value,height.value,heading.value,scale.value] = placement; placeModel.value = true;
    }
  } else { crs.value = job.spec.crs || ''; }
  if (job.spec.raster_bands?.length) {
    const saved = job.spec.raster_bands;
    bandMode.value = saved.length === 1 ? 'gray' : saved.length === 2 ? 'grayAlpha' : saved.length === 3 ? 'rgb' : 'rgba';
    bands.value = [...saved, ...[1, 2, 3, 4].filter(band => !saved.includes(band))].slice(0,4);
  }
  if (job.spec.raster_transparency) {
    const { rgb, tolerance } = job.spec.raster_transparency;
    transparencyHex.value = `#${rgb.map(channel => channel.toString(16).padStart(2,'0')).join('').toUpperCase()}`;
    transparencyMode.value = transparencyHex.value === '#000000' ? 'black' : transparencyHex.value === '#FFFFFF' ? 'white' : 'custom';
    transparencyTolerance.value = tolerance;
  }
  if (job.spec.mesh_options) meshOptions.value = {...defaultMeshOptions(), ...job.spec.mesh_options};
  if (job.spec.splat_options) splatOptions.value = {...defaultSplatOptions(), ...job.spec.splat_options};
  selectedJobId.value = job.id;
  requestAnimationFrame(() => { document.getElementById('format')?.focus(); notice.value = { type:'info',text:'已载入历史任务参数。修改后创建新任务，原任务记录保留。若输出已存在，请选择新路径。' }; });
}
</script>

<template>
  <div class="workbench">
    <header class="app-header">
      <div class="brand"><span class="brand-symbol" aria-hidden="true"><i></i><i></i><i></i><i></i></span><span>Gear <b>3D Tiler</b></span></div>
      <span class="header-divider"></span><span class="app-title">地理数据切片工作台</span>
      <div class="header-status"><span :class="['connection-dot', { connected: nativeConnected }]" aria-hidden="true"></span>{{ nativeConnected ? '本地引擎已连接' : '连接本地引擎中' }}</div>
    </header>

    <nav class="sidebar" aria-label="切片工具">
      <div class="nav-title">数据处理</div>
      <button v-for="item in engines" :key="item.id" type="button" :title="item.name" :aria-current="engine.id === item.id ? 'page' : undefined" :disabled="Boolean(busy)" :class="['nav-button', { active: engine.id === item.id }]" @click="switchEngine(item)">
        <span class="nav-icon" aria-hidden="true">{{ item.icon }}</span><span class="nav-name">{{ item.name }}</span>
      </button>
      <div class="sidebar-bottom"><div class="offline-indicator"><span>●</span> <span class="nav-name">离线工作模式</span></div><span class="sidebar-version">v{{ version }}</span></div>
    </nav>

    <section class="task-builder" aria-labelledby="builder-title">
      <div class="panel-heading builder-heading">
        <div><div class="breadcrumb">新建任务</div><h1 id="builder-title">{{ engine.name }}</h1></div>
        <button class="plain-button" type="button" :disabled="Boolean(busy)" @click="resetForm()" title="清空当前任务配置">重置</button>
      </div>
      <form id="job-form" class="builder-body" @submit.prevent="submit">
        <fieldset :disabled="Boolean(busy)" class="form-fields">
          <section class="form-section" aria-labelledby="input-heading">
            <div class="section-heading"><h2 id="input-heading">输入数据</h2><span class="detail-text">{{ engine.formats }}</span></div>
            <div v-if="selectedInputs.length" class="source-list">
              <div v-for="path in selectedInputs" :key="path" class="source-item"><span class="data-icon" aria-hidden="true">▱</span><div class="source-details"><strong :title="path">{{ basename(path) }}</strong><span :title="path">{{ path }}</span></div><button type="button" class="icon-button" :aria-label="`移除 ${basename(path)}`" @click="selectedInputs = selectedInputs.filter(item => item !== path)">×</button></div>
            </div>
            <div class="input-toolbar"><button type="button" :class="['browse-button', { 'empty-input': !selectedInputs.length }]" @click="selectInputs"><span aria-hidden="true">＋</span>{{ engine.id === 'osgb' ? '选择数据目录' : '选择输入文件' }}</button><button type="button" class="plain-button" @click="showManual = !showManual">{{ showManual ? '收起路径输入' : '手动输入路径' }}</button></div>
            <div v-if="showManual" class="manual-path"><label class="sr-only" for="manual-path">输入路径</label><input id="manual-path" v-model="manualPath" type="text" placeholder="文件或目录的完整路径" @keydown.enter.prevent="addManualPath" /><button type="button" @click="addManualPath" :disabled="!manualPath.trim()">添加</button></div>
            <p v-if="paths.length" class="field-hint">已添加 {{ paths.length }} 项，可一次加入任务队列。</p><p v-if="profileLoading" class="field-hint">正在读取 GeoTIFF 信息…</p><div v-if="isRaster && profile" class="raster-profile"><strong>{{ profile.size[0].toLocaleString() }} × {{ profile.size[1].toLocaleString() }} 像素</strong><span>{{ profile.bands.length }} 个波段</span><div class="profile-bands"><span v-for="info in profile.bands" :key="info.band" :class="{ 'display-band': profile.suggestedBands.includes(info.band) }" :title="`波段 ${info.band}，${info.type || '未知类型'}`">{{ info.band }} {{ info.colorInterpretation || 'Undefined' }}</span></div></div><p v-else-if="profileError" class="field-hint profile-error">未能自动读取影像参数，请预检或手动配置。</p>
          </section>
          <section class="form-section" aria-labelledby="output-heading">
            <div class="section-heading"><h2 id="output-heading">输出设置</h2></div>
            <label class="field-label" for="format">瓦片格式</label><select id="format" v-model="format"><option v-for="item in engine.outputs" :key="item">{{ item }}</option></select>
            <div class="field-heading"><label class="field-label" for="output">{{ outputIsFolder || paths.length > 1 ? '输出目录' : '完整输出路径' }}</label><button v-if="paths.length <= 1" type="button" class="plain-button" @click="outputIsFolder = !outputIsFolder; output = ''">{{ outputIsFolder ? '指定完整路径' : '使用目录' }}</button></div>
            <div class="path-field"><input id="output" v-model="output" :placeholder="outputIsFolder || paths.length > 1 ? '选择成果保存目录' : '输入完整输出路径'" type="text" /><button type="button" @click="selectOutput">浏览…</button></div>
            <div v-if="output && paths.length && (outputIsFolder || paths.length > 1)" class="destination-note"><span>成果名称</span><strong :title="outputPaths[0]">{{ basename(outputPaths[0]) }}{{ paths.length > 1 ? `  等 ${paths.length} 项` : '' }}</strong></div>
          </section>
          <section v-if="is2d" class="form-section" aria-labelledby="matrix-heading">
            <div class="section-heading"><h2 id="matrix-heading">切片参数</h2><span class="detail-text">Web Mercator</span></div>
            <div class="field-row"><div><label class="field-label" for="min-zoom">最小层级</label><input id="min-zoom" v-model.number="minZoom" type="number" min="0" max="22" @input="zoomTouched = true" /></div><div><label class="field-label" for="max-zoom">最大层级</label><input id="max-zoom" v-model.number="maxZoom" type="number" min="0" max="22" @input="zoomTouched = true" /></div></div>
            <div v-if="isRaster && paths.length > 1" class="zoom-recommendation"><span>{{ zoomTouched ? '批量任务共用当前层级' : '每张影像自动计算推荐层级；手动修改后统一采用设置值。' }}</span><button v-if="zoomTouched" type="button" class="plain-button" @click="zoomTouched = false">恢复自动</button></div><div v-if="isRaster && profile?.suggestedMinZoom != null && profile?.suggestedMaxZoom != null" class="zoom-recommendation"><span>建议层级 {{ profile.suggestedMinZoom }}–{{ profile.suggestedMaxZoom }}</span><button v-if="zoomTouched" type="button" class="plain-button" @click="applySuggestedZooms">应用建议</button></div><label class="field-label" for="source-crs">源坐标系 <em>可选</em></label><input id="source-crs" v-model="crs" placeholder="自动识别；必要时输入 EPSG 代码" />
            <template v-if="isRaster">
              <label class="field-label" for="band-mode">影像显示波段</label><select id="band-mode" v-model="bandMode"><option value="auto">自动识别（RGB / 灰度）</option><option value="gray">灰度（单波段）</option><option value="grayAlpha">灰度 + 透明（双波段）</option><option value="rgb">RGB（真彩色或合成色）</option><option value="rgba">RGBA（带透明波段）</option></select>
              <p v-if="bandMode === 'auto' && profile" class="field-hint">自动显示波段 {{ profile.suggestedBands.join('、') }}，未定义的额外波段不会作为透明通道。</p><p v-else-if="bandMode === 'auto'" class="field-hint">自动优先使用颜色定义明确的 RGB 或灰度波段，忽略未定义的额外波段。</p>
              <div v-else class="band-grid"><div v-for="(label,index) in bandLabels" :key="label"><label class="field-label" :for="`band-${index}`">{{ label }}</label><input :id="`band-${index}`" v-model.number="bands[index]" type="number" min="1" max="255" step="1" /></div></div>
              <div class="transparency-config">
                <label class="field-label" for="transparency-mode">透明色</label>
                <select id="transparency-mode" v-model="transparencyMode">
                  <option value="none">不设置（保留源透明度）</option>
                  <option value="black">黑色（#000000）</option>
                  <option value="white">白色（#FFFFFF）</option>
                  <option value="custom">自定义颜色</option>
                </select>
                <template v-if="transparencyMode !== 'none'">
                  <div v-if="transparencyMode === 'custom'" class="transparency-color">
                    <div><label class="field-label" for="transparency-picker">颜色</label><input id="transparency-picker" type="color" :value="validTransparencyHex ? transparencyHex.trim() : '#000000'" @input="transparencyHex = ($event.target as HTMLInputElement).value.toUpperCase()"/></div>
                    <div><label class="field-label" for="transparency-hex">十六进制色值</label><input id="transparency-hex" v-model="transparencyHex" type="text" placeholder="#RRGGBB" maxlength="7" spellcheck="false" autocomplete="off" /></div>
                  </div>
                  <label class="field-label" for="transparency-tolerance">颜色容差（0–255）</label>
                  <input id="transparency-tolerance" v-model.number="transparencyTolerance" type="number" min="0" max="255" step="1"/>
                  <p class="field-hint">容差 0 仅匹配精确颜色。提高容差可处理相近颜色，源数据现有透明度会继续保留。</p>
                </template>
              </div>
            </template>
          </section>
          <section v-else class="form-section">
            <div class="section-heading"><h2>空间定位</h2></div>
            <template v-if="canPlace"><label class="check-option"><input v-model="placeModel" type="checkbox"/> 设置 WGS84 地理位置</label><template v-if="!placeModel && engine.id === 'pointcloud'"><label class="field-label" for="point-crs">源坐标系</label><select id="point-crs" v-model="crs"><option value="">本地坐标</option><option value="EPSG:4326">EPSG:4326（WGS84）</option><option value="EPSG:4979">EPSG:4979（WGS84 三维）</option><option value="EPSG:4978">EPSG:4978（ECEF）</option></select></template><p v-else-if="!placeModel" class="field-hint">保留本地坐标，直接预览模型成果。</p>
            <div v-if="placeModel" class="placement-fields"><div class="field-row"><div><label class="field-label" for="longitude">经度（°）</label><input id="longitude" v-model.number="longitude" type="number" min="-180" max="180" step="any"/></div><div><label class="field-label" for="latitude">纬度（°）</label><input id="latitude" v-model.number="latitude" type="number" min="-90" max="90" step="any"/></div></div><div class="field-row"><div><label class="field-label" for="height">高程（m）</label><input id="height" v-model.number="height" type="number" step="any"/></div><div><label class="field-label" for="heading">朝向（°）</label><input id="heading" v-model.number="heading" type="number" min="-360" max="360" step="any"/></div></div><label class="field-label" for="scale">缩放比例</label><input id="scale" v-model.number="scale" type="number" min="0.000001" step="any"/></div></template>
            <p v-else class="field-hint">使用 OSGB 数据目录内的 metadata.xml 空间参考。</p>
          </section>
          <section v-if="isMesh" class="form-section" aria-labelledby="mesh-heading">
            <div class="section-heading"><h2 id="mesh-heading">模型切片参数</h2></div>
            <template v-if="engine.id === 'model'">
              <div class="field-heading"><label class="field-label">OBJ 空间划分与 LOD</label></div>
              <div class="field-row"><div><label class="field-label" for="obj-divisions">划分深度</label><input id="obj-divisions" v-model.number="meshOptions.obj_divisions" type="number" min="1" max="5" step="1"/></div><div><label class="field-label" for="obj-lods">LOD 数量</label><input id="obj-lods" v-model.number="meshOptions.obj_lods" type="number" min="1" max="8" step="1"/></div></div>
              <label class="check-option" style="margin-top:9px"><input v-model="meshOptions.keep_textures" type="checkbox"/> 保留原始纹理（OBJ）</label>
              <p class="field-hint">增大划分深度或 LOD 数量可提供更多细节层级，也会增加处理量。</p>
              <div class="field-heading"><label class="field-label">FBX 优化</label></div>
            </template>
            <div class="field-row" style="row-gap:10px; margin-top:8px">
              <label class="check-option"><input v-model="meshOptions.simplify" type="checkbox"/> 网格简化</label>
              <label class="check-option"><input v-model="meshOptions.draco" type="checkbox"/> Draco 几何压缩</label>
              <label class="check-option"><input v-model="meshOptions.texture_compress" type="checkbox"/> KTX2 纹理压缩</label>
              <label v-if="engine.id === 'model'" class="check-option"><input v-model="meshOptions.lod" type="checkbox"/> 生成 FBX LOD</label>
            </div>
            <p class="field-hint" v-if="engine.id === 'osgb'">沿用原始 OSGB 场景的 LOD 层级，以上选项可优化几何与纹理。</p>
            <p class="field-hint" v-else>GLTF / GLB 当前为原始静态模型直出，上述配置仅对对应的 OBJ、FBX 输入生效。</p>
          </section>
          <section v-if="engine.id === 'splat'" class="form-section" aria-labelledby="splat-heading">
            <div class="section-heading"><h2 id="splat-heading">高斯切片参数</h2></div>
            <label class="field-label" for="splat-chunk">分块高斯点数量</label><input id="splat-chunk" v-model.number="splatOptions.chunk_size" type="number" min="1000" max="1000000" step="1"/>
            <div class="field-row"><div><label class="field-label" for="splat-leaf">叶节点点数量</label><input id="splat-leaf" v-model.number="splatOptions.leaf_size" type="number" min="100" :max="splatOptions.chunk_size" step="1"/></div><div><label class="field-label" for="splat-lod">LOD 采样点数量</label><input id="splat-lod" v-model.number="splatOptions.lod_sample_size" type="number" min="100" :max="splatOptions.leaf_size" step="1"/></div></div>
            <p class="field-hint">较小的叶节点及 LOD 采样数量能降低单瓦片资源占用。</p>
          </section>
        </fieldset>
        <div v-if="notice" :class="['notice', notice.type]" role="status">{{ notice.text }}</div>
        <div v-if="probeResults.length" class="probe-results"><details v-for="item in probeResults" :key="item.path" :open="probeResults.length === 1 || !item.ok"><summary><span :class="['result-dot', item.ok ? 'good' : 'bad']"></span>{{ basename(item.path) }}</summary><pre>{{ item.message }}</pre></details></div>
      </form>
      <div class="builder-footer">
        <p v-if="validationError && paths.length && output" class="error-text" role="alert">{{ validationError }}</p>
        <div class="form-actions"><button class="secondary-button" type="button" :disabled="!paths.length || Boolean(busy)" @click="check">{{ busy === 'probe' ? '检查中…' : '预检数据' }}</button><button class="primary-button" form="job-form" type="submit" :disabled="Boolean(busy) || Boolean(validationError)">{{ busy === 'submit' ? '加入中…' : paths.length > 1 ? `加入 ${paths.length} 个切片任务` : '加入切片队列' }}<span aria-hidden="true" v-if="!busy">▶</span></button></div>
      </div>
    </section>

    <main class="preview-panel" aria-labelledby="preview-title">
      <div class="panel-heading preview-heading"><div><div class="breadcrumb">成果浏览</div><h2 id="preview-title">{{ previewJob ? basename(previewJob.spec.input) : '成果预览' }}</h2></div><div class="preview-actions"><span v-if="previewJob" class="format-chip">{{ previewJob.spec.format }}</span><button v-if="previewJob" type="button" class="plain-button" @click="closePreview()">关闭预览</button></div></div>
      <div :class="['preview-stage', { 'has-preview': previewUrl }]">
        <Preview v-if="previewUrl" :url="previewUrl" :kind="previewKind" :format="previewFormat"/>
        <div v-else class="preview-empty"><div class="map-crosshair" aria-hidden="true"><span></span><span></span><span></span><span></span><i></i></div><h3>暂无预览成果</h3><p>创建切片任务后，在任务列表中选择已完成的成果进行预览。</p><button v-if="selectedJob?.status === 'completed'" type="button" class="secondary-button" @click="openPreview(selectedJob)">预览所选成果</button></div>
        <p v-if="previewError" class="preview-message" role="alert">{{ previewError }}</p>
      </div>
      <div class="preview-status"><span>{{ previewJob ? '本地瓦片服务' : '二维 / 三维视图' }}</span><span>{{ previewJob ? previewJob.spec.format : '等待加载成果' }}</span></div>
    </main>

    <section class="queue-panel" aria-labelledby="queue-title">
      <div class="queue-toolbar"><h2 id="queue-title">切片任务</h2><div class="queue-filters" aria-label="筛选任务"><button v-for="item in [{ id: 'all', label: '全部', count: jobs.length }, { id: 'active', label: '进行中', count: counts.active }, { id: 'completed', label: '已完成', count: counts.completed }, { id: 'failed', label: '失败 / 取消', count: counts.failed }]" :key="item.id" :class="['filter-button',{ active: filter === item.id }]" type="button" :aria-pressed="filter === item.id" @click="filter = item.id as typeof filter">{{ item.label }} <span>{{ item.count }}</span></button></div><label class="concurrency">并发数 <select v-model.number="concurrency" @change="updateConcurrency"><option v-for="number in 8" :key="number" :value="number">{{ number }}</option></select></label></div>
      <p v-if="queueError && nativeConnected" class="queue-error" role="alert">{{ queueError }}</p>
      <div class="queue-content">
        <div class="task-table-wrap" tabindex="0" aria-label="任务列表">
          <table class="task-table"><thead><tr><th scope="col">输入数据</th><th scope="col">输出格式</th><th scope="col">状态</th><th scope="col">操作</th></tr></thead><tbody>
            <tr v-for="job in filteredJobs" :key="job.id" :class="{selected: selectedJobId === job.id}" @click="selectedJobId = job.id"><td><button type="button" class="job-name" :title="job.spec.input" @click.stop="selectedJobId = job.id"><strong>{{ basename(job.spec.input) }}</strong><span>{{ engineName(job.spec.kind) }}</span></button></td><td class="format-cell">{{ job.spec.format }}</td><td><div :class="['job-status',job.status]"><span class="state-indicator"></span>{{ statusNames[job.status] || job.status }}</div><progress v-if="job.status === 'running'" class="job-progress" aria-label="切片正在运行" /></td><td class="job-action"><button v-if="['queued','running'].includes(job.status)" :disabled="jobBusy" type="button" @click.stop="jobAction('cancel_job', job.id)">取消</button><button v-else-if="['failed','cancelled'].includes(job.status)" :disabled="jobBusy" type="button" @click.stop="jobAction('retry_job',job.id)" title="使用原任务参数重新执行">重试</button><button v-else-if="job.status === 'completed'" type="button" class="preview-link" @click.stop="openPreview(job)">预览</button></td></tr>
          </tbody></table>
          <div v-if="!filteredJobs.length" class="queue-empty">{{ jobs.length ? '当前没有符合筛选条件的任务。' : '暂无任务。配置输入和输出后，将任务加入队列。' }}</div>
        </div>
        <aside class="log-panel" aria-label="任务详情"><div class="log-title"><strong>任务日志</strong><div class="log-title-actions"><span v-if="selectedJob" :class="['log-status',selectedJob.status]">{{ statusNames[selectedJob.status] }}</span><button v-if="selectedJob && ['failed','cancelled','completed'].includes(selectedJob.status)" type="button" class="plain-button" :disabled="Boolean(busy)" @click="editJob(selectedJob)">编辑参数</button></div></div><template v-if="selectedJob"><div class="log-meta"><span>输出成果</span><strong :title="selectedJob.spec.output">{{ selectedJob.spec.output }}</strong></div><pre class="task-log" tabindex="0">{{ selectedJob.log || '等待运行日志…' }}</pre></template><div v-else class="log-empty">选择任务查看运行详情。</div></aside>
      </div>
    </section>
  </div>
</template>




