<script setup lang="ts">
import { onMounted } from 'vue'
import { useNetworkStore } from './stores/network'
import HomeView from './views/HomeView.vue'

const network = useNetworkStore()

onMounted(async () => {
  try {
    await network.init()
  } catch (err) {
    console.error('网络状态初始化失败', err)
  }
})

const navItems = [
  { key: 'home', label: '首页', enabled: true },
  { key: 'devices', label: '设备', enabled: false },
  { key: 'share', label: '文件分享', enabled: false },
  { key: 'settings', label: '设置', enabled: false }
]
</script>

<template>
  <div class="app-shell">
    <aside class="sidebar">
      <div class="brand">
        <span class="brand-mark">CF</span>
        <div class="brand-text">
          <strong>ClipFlow</strong>
          <span>局域网剪贴板</span>
        </div>
      </div>

      <nav class="nav">
        <button
          v-for="item in navItems"
          :key="item.key"
          class="nav-item"
          :class="{ active: item.key === 'home' }"
          :disabled="!item.enabled"
          :title="item.enabled ? item.label : '后续阶段实现'"
        >
          <span class="nav-dot" />
          {{ item.label }}
        </button>
      </nav>

      <div class="sidebar-footer">
        <button class="sync-toggle" @click="network.toggleEnabled">
          <span class="status-dot" :class="{ paused: !network.settings.enabled }" />
          <span>{{ network.settings.enabled ? '同步已开启' : '同步已暂停' }}</span>
        </button>
        <span class="version mono">v0.1.0 · P0-6</span>
      </div>
    </aside>

    <main class="content">
      <header class="content-header">
        <div>
          <h1>首页</h1>
          <p>本机信息与已配对设备</p>
        </div>
        <span class="chip">文件分享</span>
      </header>

      <HomeView />
    </main>
  </div>
</template>

<style scoped>
.app-shell {
  display: flex;
  height: 100%;
}

.sidebar {
  display: flex;
  flex-direction: column;
  width: 232px;
  flex-shrink: 0;
  padding: 18px 14px;
  background: var(--bg-sidebar);
  border-right: 1px solid var(--border);
}

.brand {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 4px 6px 18px;
}

.brand-mark {
  display: grid;
  place-items: center;
  width: 34px;
  height: 34px;
  border-radius: 10px;
  background: linear-gradient(135deg, #8b5cf6, #6d28d9);
  font-size: 12px;
  font-weight: 700;
  letter-spacing: 0.5px;
}

.brand-text {
  display: flex;
  flex-direction: column;
  line-height: 1.3;
}

.brand-text strong {
  font-size: 14px;
}

.brand-text span {
  color: var(--text-muted);
  font-size: 11px;
}

.nav {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.nav-item {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 9px 12px;
  border-radius: var(--radius-chip);
  color: var(--text-secondary);
  text-align: left;
  transition: background var(--transition), color var(--transition);
}

.nav-item:hover:not(:disabled) {
  background: var(--bg-elevated);
  color: var(--text);
}

.nav-item.active {
  background: var(--accent);
  color: #fff;
  font-weight: 600;
}

.nav-item:disabled {
  opacity: 0.4;
  cursor: default;
}

.nav-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: currentColor;
  opacity: 0.6;
}

.sidebar-footer {
  display: flex;
  flex-direction: column;
  gap: 10px;
  margin-top: auto;
  padding: 12px 6px 4px;
  border-top: 1px solid var(--border);
}

.sync-toggle {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 10px;
  border-radius: 10px;
  background: var(--bg-card);
  color: var(--text-secondary);
  font-size: 12px;
  transition: background var(--transition);
}

.sync-toggle:hover {
  background: var(--bg-elevated);
}

.status-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--success);
}

.status-dot.paused {
  background: var(--text-muted);
}

.version {
  color: var(--text-muted);
  padding-left: 10px;
}

.content {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  padding: 22px 26px;
  overflow-y: auto;
}

.content-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  margin-bottom: 18px;
}

.content-header h1 {
  margin: 0;
  font-size: 18px;
  font-weight: 600;
}

.content-header p {
  margin: 4px 0 0;
  color: var(--text-muted);
  font-size: 12px;
}

.chip {
  padding: 4px 10px;
  border-radius: var(--radius-chip);
  background: var(--accent-soft);
  color: #b9a6ff;
  font-size: 11px;
}
</style>
