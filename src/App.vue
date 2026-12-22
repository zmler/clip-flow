<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { check, type Update } from '@tauri-apps/plugin-updater'
import appIcon from '../src-tauri/icons/128x128.png'
import { useNetworkStore } from './stores/network'
import HomeView from './views/HomeView.vue'
import FilesView from './views/FilesView.vue'
import HistoryView from './views/HistoryView.vue'
import LogsView from './views/LogsView.vue'
import SettingsView from './views/SettingsView.vue'

const network = useNetworkStore()
const appVersion = __APP_VERSION__

const active = ref<'home' | 'files' | 'history' | 'logs' | 'settings'>('home')
const tabs = [
  { key: 'home', label: '首页', title: '首页', desc: '本机信息与设备连接' },
  { key: 'files', label: '文件分享', title: '文件分享', desc: '拖放或选择文件发送给已配对设备' },
  { key: 'history', label: '历史记录', title: '历史记录', desc: '最近的同步内容，点击可重新复制' },
  { key: 'logs', label: '日志', title: '日志', desc: '崩溃与错误日志查看' },
  { key: 'settings', label: '设置', title: '设置', desc: '同步开关与调试工具' }
] as const

const current = computed(() => tabs.find((tab) => tab.key === active.value) ?? tabs[0])

// 启动时自动检查一次更新；发现新版本时在侧栏版本号旁显示更新按钮
const updateReady = ref(false)
const updateVersion = ref('')
const updateState = ref<'idle' | 'downloading' | 'installed'>('idle')
let pendingUpdate: Update | null = null

async function checkUpdateOnStartup() {
  try {
    const update = await check()
    if (update) {
      pendingUpdate = update
      updateVersion.value = update.version
      updateReady.value = true
    }
  } catch (err) {
    console.warn('启动检查更新失败', err)
  }
}

async function installUpdate() {
  if (!pendingUpdate || updateState.value !== 'idle') return
  updateState.value = 'downloading'
  try {
    await pendingUpdate.downloadAndInstall()
    updateState.value = 'installed'
  } catch (err) {
    updateState.value = 'idle'
    console.error('下载安装更新失败', err)
  }
}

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

  void checkUpdateOnStartup()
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
        <div class="version-row">
          <span class="version mono">v{{ appVersion }}</span>
          <button
            v-if="updateReady"
            class="update-btn"
            :disabled="updateState !== 'idle'"
            :title="
              updateState === 'installed'
                ? '更新已安装，重启 ClipFlow 后生效'
                : `发现新版本 v${updateVersion}，点击下载安装`
            "
            @click="installUpdate"
          >
            {{
              updateState === 'idle'
                ? `更新 ${updateVersion}`
                : updateState === 'downloading'
                  ? '下载中…'
                  : '重启生效'
            }}
          </button>
        </div>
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
      <LogsView v-else-if="active === 'logs'" />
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

.version-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.update-btn {
  padding: 3px 10px;
  border-radius: var(--radius-chip);
  background: var(--accent);
  color: #fff;
  font-size: 11px;
  white-space: nowrap;
  transition: background var(--transition);
}

.update-btn:hover:not(:disabled) {
  background: var(--accent-hover);
}

.update-btn:disabled {
  opacity: 0.6;
  cursor: default;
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
