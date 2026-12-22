<template>
  <div class="arch-explorer" ref="container">
    <div class="arch-toolbar">
      <button @click="zoomIn" title="Zoom in">+</button>
      <button @click="zoomOut" title="Zoom out">&minus;</button>
      <button @click="resetView" title="Reset view">Reset</button>
      <span class="arch-legend">
        <span v-for="tier in tiers" :key="tier.id" class="legend-item">
          <span class="legend-dot" :style="{ background: tier.color }"></span>
          {{ tier.label }}
        </span>
      </span>
    </div>

    <svg
      ref="svg"
      :viewBox="viewBox"
      class="arch-svg"
      @mousedown="onPanStart"
      @mousemove="onPanMove"
      @mouseup="onPanEnd"
      @mouseleave="onPanEnd"
      @wheel.prevent="onWheel"
    >
      <defs>
        <marker
          id="arrowhead"
          markerWidth="8"
          markerHeight="6"
          refX="8"
          refY="3"
          orient="auto"
        >
          <polygon points="0 0, 8 3, 0 6" fill="#6b7280" />
        </marker>
        <marker
          id="arrowhead-highlight"
          markerWidth="8"
          markerHeight="6"
          refX="8"
          refY="3"
          orient="auto"
        >
          <polygon points="0 0, 8 3, 0 6" fill="#f59e0b" />
        </marker>
        <filter id="node-shadow" x="-20%" y="-20%" width="140%" height="140%">
          <feDropShadow dx="1" dy="2" stdDeviation="2" flood-opacity="0.15" />
        </filter>
        <filter id="node-glow" x="-30%" y="-30%" width="160%" height="160%">
          <feGaussianBlur in="SourceAlpha" stdDeviation="4" result="blur" />
          <feFlood flood-color="#f59e0b" flood-opacity="0.35" result="color" />
          <feComposite in="color" in2="blur" operator="in" result="glow" />
          <feMerge>
            <feMergeNode in="glow" />
            <feMergeNode in="SourceGraphic" />
          </feMerge>
        </filter>
      </defs>

      <g :transform="transformStr">
        <!-- Tier background bands -->
        <rect
          v-for="band in tierBands"
          :key="'band-' + band.tier"
          :x="band.x"
          :y="band.y"
          :width="band.width"
          :height="band.height"
          :fill="band.fill"
          rx="8"
        />
        <text
          v-for="band in tierBands"
          :key="'band-label-' + band.tier"
          :x="band.x + 12"
          :y="band.y + 20"
          class="tier-label"
          :fill="band.labelColor"
        >{{ band.label }}</text>

        <!-- Edges -->
        <path
          v-for="edge in edges"
          :key="edge.id"
          :d="edge.path"
          class="edge-line"
          :class="{
            'edge-optional': edge.optional,
            'edge-highlighted': isEdgeHighlighted(edge),
            'edge-dimmed': hoveredCrate && !isEdgeHighlighted(edge),
          }"
          :marker-end="isEdgeHighlighted(edge) ? 'url(#arrowhead-highlight)' : 'url(#arrowhead)'"
        />

        <!-- Nodes -->
        <g
          v-for="node in nodes"
          :key="node.id"
          :transform="`translate(${node.x}, ${node.y})`"
          class="crate-node"
          :class="{
            'node-selected': selectedCrate === node.id,
            'node-hovered': hoveredCrate === node.id,
            'node-related': isRelated(node.id),
            'node-dimmed': hoveredCrate && hoveredCrate !== node.id && !isRelated(node.id),
          }"
          @click.stop="selectCrate(node.id)"
          @mouseenter="hoveredCrate = node.id"
          @mouseleave="hoveredCrate = null"
          :filter="selectedCrate === node.id ? 'url(#node-glow)' : 'url(#node-shadow)'"
        >
          <rect
            :width="node.width"
            :height="node.height"
            :rx="6"
            :fill="node.color"
            class="node-rect"
          />
          <text
            :x="node.width / 2"
            :y="22"
            text-anchor="middle"
            class="node-name"
          >{{ node.shortName }}</text>
          <text
            :x="node.width / 2"
            :y="38"
            text-anchor="middle"
            class="node-stats"
          >{{ node.depCount }} deps &middot; used by {{ node.dependentCount }}</text>
        </g>
      </g>
    </svg>

    <!-- Detail panel -->
    <transition name="panel-slide">
      <div v-if="selectedCrate" class="detail-panel" @click.stop>
        <button class="panel-close" @click="selectedCrate = null">&times;</button>
        <h3>{{ crateData[selectedCrate].name }}</h3>
        <p class="panel-desc">{{ crateData[selectedCrate].description }}</p>

        <div class="panel-stats">
          <div class="stat">
            <span class="stat-value">{{ tierLabel(crateData[selectedCrate].tier) }}</span>
            <span class="stat-label">Tier</span>
          </div>
          <div class="stat" :title="layerTitle">
            <span class="stat-value">{{ crateData[selectedCrate].layer ?? 'none' }}</span>
            <span class="stat-label">Layer</span>
          </div>
        </div>

        <div class="panel-link">
          <a :href="withBase(crateData[selectedCrate].page)">
            View documentation &rarr;
          </a>
        </div>

        <div class="panel-deps" v-if="crateData[selectedCrate].deps.length">
          <h4>Dependencies ({{ crateData[selectedCrate].deps.length }})</h4>
          <div class="dep-tags">
            <span
              v-for="dep in crateData[selectedCrate].deps"
              :key="dep"
              class="dep-tag"
              :class="{ 'dep-tag--optional': optionalNote(selectedCrate, dep) }"
              :title="optionalNote(selectedCrate, dep)"
              :style="{ borderColor: getCrateColor(dep) }"
              @click="selectCrate(dep)"
            >{{ dep }}</span>
          </div>
        </div>

        <div class="panel-deps" v-if="getDependentNames(selectedCrate).length">
          <h4>Dependents ({{ getDependentNames(selectedCrate).length }})</h4>
          <div class="dep-tags">
            <span
              v-for="dep in getDependentNames(selectedCrate)"
              :key="dep"
              class="dep-tag dependent-tag"
              :class="{ 'dep-tag--optional': optionalNote(dep, selectedCrate) }"
              :title="optionalNote(dep, selectedCrate)"
              :style="{ borderColor: getCrateColor(dep) }"
              @click="selectCrate(dep)"
            >{{ dep }}</span>
          </div>
        </div>
      </div>
    </transition>
  </div>
</template>

<script setup>
// The 2D crate graph on explorer/architecture.md: one row per tier, an edge per dependency.
//
// Every crate's tier, docs page, description, layer and dependencies come from crates.json,
// which tools/docs_integrity/crate_graph.py writes from data/crates.toml and the workspace
// manifests, and Docs Lint checks; this component only draws them. CrateGraph3D.vue draws the
// same data in 3D.
import { ref, computed, onMounted, onUnmounted } from 'vue'
import { withBase } from 'vitepress'
import crateGraph from '../data/crates.json'

// --- Tiers: crates.json names and orders them; the colors are this drawing's ---
const tierPalette = {
  primitives: '#6366f1',
  kernel: '#3b82f6',
  engine: '#22c55e',
  agent: '#f97316',
  cognitive: '#a855f7',
  surface: '#ec4899',
  infra: '#64748b',
}
const otherColor = '#64748b'
const tiers = crateGraph.tiers.map(t => ({ ...t, color: tierPalette[t.id] || otherColor }))
const tierColors = Object.fromEntries(tiers.map(t => [t.id, t.color]))

const crateData = Object.fromEntries(crateGraph.crates.map(c => [c.name, c]))

const dependentsOf = Object.fromEntries(crateGraph.crates.map(c => [c.name, []]))
for (const crate of crateGraph.crates) {
  for (const dep of crate.deps) dependentsOf[dep]?.push(crate.name)
}

const layerTitle =
  'The layer its Cargo.toml declares ([package.metadata.roko] layer). ' +
  'The Layer Check fails a dependency on a crate of a higher layer.'

// --- Layout: one row per tier, top to bottom in tier order, each row centered ---
const layout = {
  nodeWidth: 140,
  nodeHeight: 48,
  gap: 24,
  rowGap: 130,
  top: 40,
  margin: 40,
  minWidth: 1400,
}

const tierRows = tiers
  .map(tier => ({
    tier: tier.id,
    crates: crateGraph.crates.filter(c => c.tier === tier.id).map(c => c.name),
  }))
  .filter(row => row.crates.length)
  .map((row, i) => ({ ...row, y: layout.top + i * layout.rowGap }))

function rowWidth(count) {
  return count * layout.nodeWidth + (count - 1) * layout.gap
}

layout.width = Math.max(
  layout.minWidth,
  ...tierRows.map(row => rowWidth(row.crates.length) + 2 * layout.margin),
)
layout.height = layout.top * 2 + layout.nodeHeight + (tierRows.length - 1) * layout.rowGap

function computeNodePositions() {
  const positions = {}
  for (const row of tierRows) {
    const startX = (layout.width - rowWidth(row.crates.length)) / 2
    row.crates.forEach((crateId, i) => {
      positions[crateId] = {
        x: startX + i * (layout.nodeWidth + layout.gap),
        y: row.y,
      }
    })
  }
  return positions
}

const nodePositions = computeNodePositions()

const nodes = computed(() => {
  return crateGraph.crates.map(data => {
    const pos = nodePositions[data.name]
    return {
      id: data.name,
      x: pos.x,
      y: pos.y,
      width: layout.nodeWidth,
      height: layout.nodeHeight,
      color: tierColors[data.tier] || otherColor,
      shortName: data.name.replace('roko-', ''),
      depCount: data.deps.length,
      dependentCount: dependentsOf[data.name].length,
    }
  })
})

// Tier background bands
const tierBands = computed(() => {
  return tierRows.map(row => {
    const tier = tiers.find(t => t.id === row.tier)
    const positions = row.crates.map(c => nodePositions[c])
    const minX = Math.min(...positions.map(p => p.x)) - 16
    const maxX = Math.max(...positions.map(p => p.x)) + layout.nodeWidth + 16
    return {
      tier: tier.id,
      x: minX,
      y: row.y - 16,
      width: maxX - minX,
      height: layout.nodeHeight + 32,
      fill: tier.color + '0a',
      labelColor: tier.color + '80',
      label: tier.label,
    }
  })
})

// One edge per dependency, from the crate to the crate it depends on, so the arrowhead marks the
// dependency. It leaves the side of the box that faces the dependency's row; a dependency in the
// same row is reached by an arc over the row. An optional dependency (behind a feature) is dashed.
const edges = computed(() => {
  const result = []
  for (const crate of crateGraph.crates) {
    const from = nodePositions[crate.name]
    for (const dep of crate.deps) {
      const to = nodePositions[dep]
      if (!to) continue

      const fromX = from.x + layout.nodeWidth / 2
      const toX = to.x + layout.nodeWidth / 2
      let path
      if (to.y === from.y) {
        const lift = Math.min(48, 24 + Math.abs(toX - fromX) * 0.04)
        path = `M ${fromX} ${from.y} C ${fromX} ${from.y - lift}, ${toX} ${to.y - lift}, ${toX} ${to.y}`
      } else {
        const below = to.y > from.y
        const fromY = below ? from.y + layout.nodeHeight : from.y
        const toY = below ? to.y : to.y + layout.nodeHeight
        const midY = (fromY + toY) / 2
        path = `M ${fromX} ${fromY} C ${fromX} ${midY}, ${toX} ${midY}, ${toX} ${toY}`
      }

      result.push({
        id: `${crate.name}->${dep}`,
        from: crate.name,
        to: dep,
        optional: dep in crate.optional,
        path,
      })
    }
  }
  return result
})

// --- Interaction state ---
const selectedCrate = ref(null)
const hoveredCrate = ref(null)

// Pan and zoom state
const scale = ref(1)
const panX = ref(0)
const panY = ref(0)
const isPanning = ref(false)
const panStartX = ref(0)
const panStartY = ref(0)
const panStartPanX = ref(0)
const panStartPanY = ref(0)

const container = ref(null)
const svg = ref(null)

const viewBox = computed(() => `0 0 ${layout.width} ${layout.height}`)

const transformStr = computed(() => {
  return `translate(${panX.value}, ${panY.value}) scale(${scale.value})`
})

function zoomIn() {
  scale.value = Math.min(scale.value * 1.2, 3)
}

function zoomOut() {
  scale.value = Math.max(scale.value / 1.2, 0.3)
}

function resetView() {
  scale.value = 1
  panX.value = 0
  panY.value = 0
}

function onWheel(e) {
  const delta = e.deltaY > 0 ? 0.9 : 1.1
  scale.value = Math.max(0.3, Math.min(3, scale.value * delta))
}

function onPanStart(e) {
  if (e.target.closest('.crate-node')) return
  isPanning.value = true
  panStartX.value = e.clientX
  panStartY.value = e.clientY
  panStartPanX.value = panX.value
  panStartPanY.value = panY.value
}

function onPanMove(e) {
  if (!isPanning.value) return
  const dx = e.clientX - panStartX.value
  const dy = e.clientY - panStartY.value
  panX.value = panStartPanX.value + dx / scale.value
  panY.value = panStartPanY.value + dy / scale.value
}

function onPanEnd() {
  isPanning.value = false
}

// --- Selection / hover helpers ---
function selectCrate(id) {
  // A dependency on a crate crates.toml leaves out has no box: it is listed, not selectable.
  if (!crateData[id]) return
  selectedCrate.value = selectedCrate.value === id ? null : id
}

function isRelated(id) {
  if (!hoveredCrate.value) return false
  const hovered = crateData[hoveredCrate.value]
  if (!hovered) return false
  // Direct dependency
  if (hovered.deps.includes(id)) return true
  // Direct dependent
  const target = crateData[id]
  if (target && target.deps.includes(hoveredCrate.value)) return true
  return false
}

function isEdgeHighlighted(edge) {
  if (!hoveredCrate.value) return false
  return edge.from === hoveredCrate.value || edge.to === hoveredCrate.value
}

function getDependentNames(id) {
  return dependentsOf[id] || []
}

// For a dependency behind a feature, which features turn it on; null for one that is always on.
function optionalNote(from, to) {
  const features = crateData[from]?.optional[to]
  return features ? `optional (feature ${features.join(' or ')})` : null
}

function getCrateColor(id) {
  const data = crateData[id]
  return data ? tierColors[data.tier] || otherColor : otherColor
}

function tierLabel(tierId) {
  const tier = tiers.find(t => t.id === tierId)
  return tier ? tier.label : tierId
}

// Keyboard navigation
function onKeyDown(e) {
  if (e.key === 'Escape') {
    selectedCrate.value = null
  }
}

onMounted(() => {
  document.addEventListener('keydown', onKeyDown)
})

onUnmounted(() => {
  document.removeEventListener('keydown', onKeyDown)
})
</script>

<style scoped>
.arch-explorer {
  position: relative;
  width: 100%;
  border: 1px solid var(--vp-c-divider, #e2e8f0);
  border-radius: 8px;
  overflow: hidden;
  background: var(--vp-c-bg, #ffffff);
  margin: 1.5rem 0;
}

.arch-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 12px;
  border-bottom: 1px solid var(--vp-c-divider, #e2e8f0);
  background: var(--vp-c-bg-soft, #f8fafc);
  flex-wrap: wrap;
}

.arch-toolbar button {
  padding: 4px 12px;
  border: 1px solid var(--vp-c-divider, #e2e8f0);
  border-radius: 4px;
  background: var(--vp-c-bg, #ffffff);
  color: var(--vp-c-text-1, #1e293b);
  cursor: pointer;
  font-size: 14px;
  font-weight: 500;
  transition: background 0.15s;
}

.arch-toolbar button:hover {
  background: var(--vp-c-bg-elv, #f1f5f9);
}

.arch-legend {
  display: flex;
  gap: 12px;
  margin-left: auto;
  flex-wrap: wrap;
}

.legend-item {
  display: flex;
  align-items: center;
  gap: 4px;
  font-size: 12px;
  color: var(--vp-c-text-2, #64748b);
}

.legend-dot {
  width: 10px;
  height: 10px;
  border-radius: 50%;
  flex-shrink: 0;
}

.arch-svg {
  width: 100%;
  height: 600px;
  cursor: grab;
  user-select: none;
}

.arch-svg:active {
  cursor: grabbing;
}

/* Tier labels */
.tier-label {
  font-size: 11px;
  font-weight: 600;
  text-transform: uppercase;
  letter-spacing: 0.05em;
}

/* Edges */
.edge-line {
  fill: none;
  stroke: #cbd5e1;
  stroke-width: 1.2;
  transition: stroke 0.2s, stroke-width 0.2s, opacity 0.2s;
}

.edge-optional {
  stroke-dasharray: 5 4;
}

.edge-highlighted {
  stroke: #f59e0b;
  stroke-width: 2.2;
  opacity: 1 !important;
}

.edge-dimmed {
  opacity: 0.12;
}

/* Nodes */
.crate-node {
  cursor: pointer;
  transition: opacity 0.2s;
}

.crate-node .node-rect {
  stroke: transparent;
  stroke-width: 2;
  transition: stroke 0.15s, fill-opacity 0.15s;
}

.crate-node:hover .node-rect {
  stroke: #f59e0b;
}

.node-selected .node-rect {
  stroke: #f59e0b;
  stroke-width: 2.5;
}

.node-dimmed {
  opacity: 0.25;
}

.node-related {
  opacity: 1;
}

.node-name {
  fill: #ffffff;
  font-size: 12px;
  font-weight: 600;
  pointer-events: none;
}

.node-stats {
  fill: rgba(255, 255, 255, 0.75);
  font-size: 9px;
  pointer-events: none;
}

/* Detail panel */
.detail-panel {
  position: absolute;
  top: 56px;
  right: 12px;
  width: 300px;
  max-height: calc(100% - 68px);
  overflow-y: auto;
  background: var(--vp-c-bg, #ffffff);
  border: 1px solid var(--vp-c-divider, #e2e8f0);
  border-radius: 8px;
  padding: 16px;
  box-shadow: 0 4px 16px rgba(0, 0, 0, 0.1);
  z-index: 10;
}

.panel-close {
  position: absolute;
  top: 8px;
  right: 8px;
  background: none;
  border: none;
  font-size: 20px;
  cursor: pointer;
  color: var(--vp-c-text-2, #64748b);
  line-height: 1;
  padding: 4px;
}

.panel-close:hover {
  color: var(--vp-c-text-1, #1e293b);
}

.detail-panel h3 {
  margin: 0 0 8px;
  font-size: 16px;
  font-weight: 700;
  color: var(--vp-c-text-1, #1e293b);
}

.panel-desc {
  margin: 0 0 12px;
  font-size: 13px;
  line-height: 1.5;
  color: var(--vp-c-text-2, #64748b);
}

.panel-stats {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 8px;
  margin-bottom: 12px;
}

.stat {
  text-align: center;
  padding: 8px 4px;
  background: var(--vp-c-bg-soft, #f8fafc);
  border-radius: 6px;
}

.stat-value {
  display: block;
  font-size: 16px;
  font-weight: 700;
  color: var(--vp-c-text-1, #1e293b);
}

.stat-label {
  display: block;
  font-size: 10px;
  color: var(--vp-c-text-3, #94a3b8);
  margin-top: 2px;
}

.panel-link {
  margin-bottom: 12px;
}

.panel-link a {
  display: inline-block;
  padding: 6px 12px;
  background: var(--vp-c-brand-1, #3b82f6);
  color: #ffffff;
  border-radius: 4px;
  font-size: 13px;
  font-weight: 500;
  text-decoration: none;
  transition: background 0.15s;
}

.panel-link a:hover {
  background: var(--vp-c-brand-2, #2563eb);
}

.panel-deps {
  margin-bottom: 12px;
}

.panel-deps h4 {
  margin: 0 0 6px;
  font-size: 12px;
  font-weight: 600;
  color: var(--vp-c-text-2, #64748b);
  text-transform: uppercase;
  letter-spacing: 0.04em;
}

.dep-tags {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
}

.dep-tag {
  display: inline-block;
  padding: 2px 8px;
  border: 1.5px solid #cbd5e1;
  border-radius: 12px;
  font-size: 11px;
  font-weight: 500;
  color: var(--vp-c-text-1, #1e293b);
  cursor: pointer;
  transition: background 0.15s;
}

.dep-tag:hover {
  background: var(--vp-c-bg-soft, #f8fafc);
}

.dependent-tag {
  border-style: dashed;
}

.dep-tag--optional {
  font-style: italic;
  opacity: 0.75;
}

/* Panel transition */
.panel-slide-enter-active,
.panel-slide-leave-active {
  transition: transform 0.2s ease, opacity 0.2s ease;
}

.panel-slide-enter-from,
.panel-slide-leave-to {
  transform: translateX(20px);
  opacity: 0;
}

/* Dark mode overrides */
.dark .arch-explorer {
  border-color: #334155;
}

.dark .arch-toolbar {
  background: #1e293b;
  border-color: #334155;
}

.dark .arch-toolbar button {
  background: #0f172a;
  border-color: #334155;
  color: #e2e8f0;
}

.dark .arch-toolbar button:hover {
  background: #1e293b;
}

.dark .edge-line {
  stroke: #475569;
}

.dark .detail-panel {
  background: #1e293b;
  border-color: #334155;
}

.dark .detail-panel h3 {
  color: #f1f5f9;
}

.dark .stat {
  background: #0f172a;
}

.dark .stat-value {
  color: #f1f5f9;
}

.dark .dep-tag {
  color: #e2e8f0;
}

.dark .dep-tag:hover {
  background: #334155;
}
</style>
