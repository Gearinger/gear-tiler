<script setup lang="ts">
defineProps<{ kind: string }>();
const mode = defineModel<string>('mode', { required: true });
const crs = defineModel<string>('crs', { required: true });
const origin = defineModel<(string | number)[]>('origin', { required: true });
const fields = [
  { label: '经度（°）', min: -180, max: 180 },
  { label: '纬度（°）', min: -90, max: 90 },
  { label: '椭球高（m）' },
  { label: '朝向（°）', min: -360, max: 360 },
  { label: '每源单位对应米数', min: 0.000001 },
];
</script>

<template>
  <label class="field-label" for="placement">定位方式</label>
  <select id="placement" v-model="mode">
    <option disabled value="">请选择定位方式</option>
    <option v-if="kind === 'osgb'" value="metadata">读取 metadata.xml</option>
    <template v-if="kind === 'pointcloud'">
      <option value="AUTO">自动读取 LAS / LAZ 坐标系</option>
      <option value="EPSG:4326">EPSG:4326 · 经度、纬度、椭球高</option>
      <option value="EPSG:4979">EPSG:4979 · WGS84 三维</option>
      <option value="EPSG:4978">EPSG:4978 · 地心坐标（米）</option>
      <option value="custom">自定义源坐标系</option>
    </template>
    <option value="enu">{{ kind === 'osgb' ? '手动定位（覆盖 metadata.xml）' : '手动设置 WGS84 原点' }}</option>
    <option value="LOCAL">本地坐标（仅用于局部场景）</option>
  </select>
  <template v-if="mode === 'custom'">
    <label class="field-label" for="point-crs">源坐标系</label>
    <input id="point-crs" v-model.trim="crs" placeholder="EPSG:4547 或 WKT" />
    <p class="field-hint">输入顺序为东、北、高。高程含独立基准时请填写复合坐标系。</p>
  </template>
  <p v-else-if="mode === 'AUTO'" class="field-hint">缺少坐标系时请手动指定。PLY 请直接选择源坐标系或设置原点。</p>
  <p v-else-if="mode === 'metadata'" class="field-hint">请选择含 metadata.xml 的工程目录。缺少文件时请手动定位。</p>
  <p v-else-if="mode === 'LOCAL'" class="field-hint">输出使用本地坐标。预览中的临时位置仅供查看。</p>
  <div v-else-if="mode === 'enu'" class="placement-fields">
    <p class="field-hint">填写局部原点 (0, 0, 0) 的位置。朝向从正北顺时针计算。{{ kind === 'splat' || kind === 'model' ? 'GLB 的 +X、−Z、+Y 分别对应东、北、上。' : '源数据的 +X、+Y、+Z 分别对应东、北、上。' }}</p>
    <div class="field-row">
      <div v-for="(field, index) in fields" :key="field.label">
        <label class="field-label" :for="'origin-' + index">{{ field.label }}</label>
        <input :id="'origin-' + index" v-model.number="origin[index]" type="number" :min="field.min" :max="field.max" step="any" />
      </div>
    </div>
  </div>
</template>
