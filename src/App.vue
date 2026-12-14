<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import appIcon from '../src-tauri/icons/128x128.png'
import { useNetworkStore } from './stores/network'
import HomeView from './views/HomeView.vue'
import FilesView from './views/FilesView.vue'
import HistoryView from './views/HistoryView.vue'
import SettingsView from './views/SettingsView.vue'

const network = useNetworkStore()
const appVersion = __APP_VERSION__

const active = ref<'home' | 'files' | 'history' | 'settings'>('home')
const tabs = [
  { key: 'home', label: '首页', title: '首页', desc: '本机信息与设备连接' },
  { key: 'files', label: '文件分享', title: '文件分享', desc: '拖放或选择文件发送给已配对设备' },
  { key: 'history', label: '历史记录', title: '历史记录', desc: '最近的同步内容，点击可重新复制' },
  { key: 'settings', label: '设置', title: '设置', desc: '同步开关与调试工具' }
] as const

const current = computed(() => tabs.find((tab) => tab.key === active.value) ?? tabs[0])

onMounted(async () => {
  try {
    await network.init()
  } catch (err) {
    console.error('网络状态初始化失败', err)
  }

  // 全局监听原生文件拖放：放入文件后自动切到文件分享页
  await getCurrentWebview().onDragDropEvent((event) => {
    if (event.payload.type === 'drop' && event.payload.paths.length) {
      network.setDropped(event.payload.paths)
      active.value = 'files'
    }
  })
})
</script>

<template>
  <div class="app-shell">
    <aside class="sidebar">
      <div class="brand">
        <span class="brand-mark">
          <img :src="appIcon" alt="ClipFlow" />
        </span>
        <div class="brand-text">
          <strong>ClipFlow</strong>
          <span>局域网剪贴板</span>
        </div>
      </div>

      <nav class="nav">
        <button
          v-for="tab in tabs"
          :key="tab.key"
          class="nav-item"
          :class="{ active: tab.key === active }"
          @click="active = tab.key"
        >
          <span class="nav-dot" />
          {{ tab.label }}
        </button>
      </nav>

      <div class="sidebar-footer">
        <button class="sync-toggle" @click="network.toggleEnabled">
          <span class="status-dot" :class="{ paused: !network.settings.enabled }" />
          <span>{{ network.settings.enabled ? '同步已开启' : '同步已暂停' }}</span>
        </button>
        <span class="version mono">v{{ appVersion }}</span>
      </div>
    </aside>

    <main class="content">
      <header class="content-header">
        <div>
          <h1>{{ current.title }}</h1>
          <p>{{ current.desc }}</p>
        </div>
        <span class="chip">{{ current.label }}</span>
      </header>

      <HomeView v-if="active === 'home'" />
      <FilesView v-else-if="active === 'files'" />
      <HistoryView v-else-if="active === 'history'" />
      <SettingsView v-else />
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
  display: block;
  width: 34px;
  height: 34px;
  flex-shrink: 0;
}

.brand-mark img {
  display: block;
  width: 100%;
  height: 100%;
  border-radius: 9px;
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

.nav-item:hover {
  background: var(--bg-elevated);
  color: var(--text);
}

.nav-item.active {
  background: var(--accent);
  color: #fff;
  font-weight: 600;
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
