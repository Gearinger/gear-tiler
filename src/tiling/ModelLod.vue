<script setup lang="ts">
import type { LodLevel } from './config';

const levels = defineModel<LodLevel[]>({ required: true });
function addLevel() {
  const index = levels.value.length;
  levels.value.push(index === 0 ? { kind: 'box' } : { kind: 'percent', value: Math.min(index * 25, 99) });
}
</script>

<template>
  <p class="field-hint">从远到近排列。简化层使用静态网格，原始层保留 GLB / glTF 动画。</p>
  <div v-for="(level, i) in levels" :key="i" class="lod-row">
    <label :for="'lod-' + i">LOD {{ i }}</label>
    <select :id="'lod-' + i" v-model="level.kind"
      @change="level.value = level.kind === 'faces' ? 1000 : level.kind === 'percent' ? 50 : undefined">
      <option v-if="!i" value="box">外包框</option>
      <option v-if="!i" value="sphere">外包球</option>
      <option value="percent">剩余比例（%）</option>
      <option value="faces">剩余面数</option>
    </select>
    <input v-if="level.kind === 'percent' || level.kind === 'faces'" v-model.number="level.value"
      type="number" min="1" :max="level.kind === 'percent' ? 99 : undefined" step="1"
      :aria-label="level.kind === 'percent' ? '剩余比例' : '剩余面数'" />
    <button type="button" class="icon-button" :aria-label="'删除 LOD ' + i" @click="levels.splice(i, 1)">×</button>
  </div>
  <div class="lod-row">
    <span>LOD {{ levels.length }}</span>
    <span>原始模型</span>
    <button type="button" class="plain-button" :disabled="levels.length >= 7" @click="addLevel">添加简化层</button>
  </div>
</template>

<style scoped>
.lod-row { display: flex; align-items: center; gap: 8px; margin: 8px 0; }
.lod-row label, .lod-row span, .lod-row button { white-space: nowrap; }
.lod-row select { min-width: 0; flex: 1; }
.lod-row input { width: 85px; }
.lod-row .plain-button { margin-left: auto; }
</style>
