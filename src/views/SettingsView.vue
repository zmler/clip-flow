<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import {
  disable as disableAutostart,
  enable as enableAutostart,
  isEnabled as isAutostartEnabled
} from '@tauri-apps/plugin-autostart'
import { check } from '@tauri-apps/plugin-updater'
import { isPermissionGranted, requestPermission } from '@tauri-apps/plugin-notification'
import { open } from '@tauri-apps/plugin-dialog'
import { useNetworkStore } from '../stores/network'
import { deviceLabel, formatSize } from '../api/network'

const net = useNetworkStore()
const appVersion = __APP_VERSION__

const targetId = ref('')
const draft = ref('')
const sending = ref(false)
const sendError = ref('')
const limitDraft = ref(net.settings.historyLimit)
const limitSaving = ref(false)
const settingsError = ref('')
const autostartEnabled = ref(false)
const autostartBusy = ref(false)
const updateStatus = ref('')
const checkingUpdate = ref(false)
const cacheStatus = ref('')
const clearingCache = ref(false)

onMounted(async () => {
  // 每次进入设置页刷新缓存占用，避免展示过期数字
  net.refreshCacheInfo().catch(() => {})
  try {
    autostartEnabled.value = await isAutostartEnabled()
  } catch (err) {
    settingsError.value = `读取开机启动状态失败：${String(err)}`
  }
})

watch(
  () => net.settings.historyLimit,
  (limit) => {
    limitDraft.value = limit
  }
)

async function applyLimit() {
  limitSaving.value = true
  try {
    await net.setHistoryLimit(limitDraft.value)
  } finally {
    limitSaving.value = false
  }
}

async function toggleNotify() {
  settingsError.value = ''
  try {
    if (!net.notifyEnabled) {
      try {
        const granted = await isPermissionGranted()
        if (!granted && (await requestPermission()) !== 'granted') {
          settingsError.value = '系统未授予通知权限'
          return
        }
      } catch {
        // 部分平台无需显式申请权限，继续尝试开启
      }
    }
    await net.setNotify(!net.notifyEnabled)
  } catch (err) {
    settingsError.value = String(err)
  }
}

async function toggleAutostart() {
  settingsError.value = ''
  autostartBusy.value = true
  try {
    if (autostartEnabled.value) {
      await disableAutostart()
      autostartEnabled.value = false
    } else {
      await enableAutostart()
      autostartEnabled.value = true
    }
  } catch (err) {
    settingsError.value = `设置开机启动失败：${String(err)}`
    try {
      autostartEnabled.value = await isAutostartEnabled()
    } catch {
      // 忽略状态刷新失败
    }
  } finally {
    autostartBusy.value = false
  }
}

async function pickSaveDir() {
  settingsError.value = ''
  const dir = await open({ directory: true })
  if (!dir || Array.isArray(dir)) return
  try {
    await net.setDefaultSaveDir(dir)
  } catch (err) {
    settingsError.value = `设置默认保存位置失败：${String(err)}`
  }
}

async function clearSaveDir() {
  settingsError.value = ''
  try {
    await net.setDefaultSaveDir(null)
  } catch (err) {
    settingsError.value = `清除默认保存位置失败：${String(err)}`
  }
}

async function pickCacheDir() {
  settingsError.value = ''
  const dir = await open({ directory: true })
  if (!dir || Array.isArray(dir)) return
  try {
    cacheStatus.value = ''
    await net.setCacheDir(dir)
  } catch (err) {
    settingsError.value = `设置缓存目录失败：${String(err)}`
  }
}

async function resetCacheDir() {
  settingsError.value = ''
  try {
    cacheStatus.value = ''
    await net.setCacheDir(null)
  } catch (err) {
    settingsError.value = `恢复默认缓存目录失败：${String(err)}`
  }
}

async function clearCache() {
  settingsError.value = ''
  cacheStatus.value = ''
  clearingCache.value = true
  try {
    const freed = await net.clearCache()
    cacheStatus.value = freed ? `已释放 ${formatSize(freed)} 缓存空间` : '没有需要清理的缓存'
  } catch (err) {
    settingsError.value = `清理缓存失败：${String(err)}`
  } finally {
    clearingCache.value = false
  }
}

async function checkUpdate() {
  settingsError.value = ''
  checkingUpdate.value = true
  updateStatus.value = '正在检查更新…'
  try {
    const update = await check()
    if (!update) {
      updateStatus.value = '当前已是最新版本'
      return
    }
    updateStatus.value = `发现新版本 ${update.version}，正在下载安装…`
    await update.downloadAndInstall()
    updateStatus.value = '更新已安装，请重启 ClipFlow 生效'
  } catch (err) {
    updateStatus.value = `检查更新失败：${String(err)}。请检查网络或代理设置后重试`
  } finally {
    checkingUpdate.value = false
  }
}

const connectedDevices = computed(() => net.devices.filter((device) => device.connected))

if (connectedDevices.value.length) {
  targetId.value = connectedDevices.value[0].deviceId
}

function formatTime(timestamp: number) {
  return new Date(timestamp).toLocaleTimeString('zh-CN', { hour12: false })
}

async function sendTest() {
  const text = draft.value.trim()
  if (!targetId.value || !text) return
  sending.value = true
  sendError.value = ''
  try {
    await net.sendTest(targetId.value, text)
    draft.value = ''
  } catch (err) {
    sendError.value = String(err)
  } finally {
    sending.value = false
  }
}

function testDeviceName(deviceId: string, deviceName: string) {
  const device = net.devices.find((entry) => entry.deviceId === deviceId)
  return deviceLabel(device, deviceName)
}
</script>

<template>
  <section class="card">
    <div class="card-head">
      <h2>同步开关</h2>
      <span class="tag" :class="{ live: net.settings.enabled }">
        {{ net.settings.enabled ? '同步已开启' : '同步已暂停' }}
      </span>
    </div>

    <div class="switch-row">
      <div class="switch-text">
        <span class="switch-title">同步总开关</span>
        <span class="switch-desc">关闭后暂停收发剪贴板内容</span>
      </div>
      <button
        class="switch"
        :class="{ on: net.settings.enabled }"
        role="switch"
        :aria-checked="net.settings.enabled"
        @click="net.toggleEnabled"
      >
        <span class="knob" />
      </button>
    </div>

    <div class="switch-row">
      <div class="switch-text">
        <span class="switch-title">文字同步</span>
        <span class="switch-desc">复制文字后自动发送给已配对在线设备</span>
      </div>
      <button
        class="switch"
        :class="{ on: net.settings.textEnabled }"
        role="switch"
        :aria-checked="net.settings.textEnabled"
        @click="net.toggleText"
      >
        <span class="knob" />
      </button>
    </div>

    <div class="switch-row">
      <div class="switch-text">
        <span class="switch-title">图片同步</span>
        <span class="switch-desc">复制图片后以 PNG 发送，上限 20 MiB</span>
      </div>
      <button
        class="switch"
        :class="{ on: net.settings.imageEnabled }"
        role="switch"
        :aria-checked="net.settings.imageEnabled"
        @click="net.toggleImage"
      >
        <span class="knob" />
      </button>
    </div>
    <p class="hint">开关会立即生效并写入本地配置。</p>
  </section>

  <section class="card">
    <div class="card-head">
      <h2>历史记录</h2>
      <span class="tag">当前 {{ net.settings.historyLimit }} 条</span>
    </div>
    <div class="limit-row">
      <div class="switch-text">
        <span class="switch-title">条数上限</span>
        <span class="switch-desc">超出后自动删除最早记录；大图暂存缓存目录，启动或退出时清理</span>
      </div>
      <div class="limit-control">
        <input
          v-model.number="limitDraft"
          class="slider"
          type="range"
          min="10"
          max="500"
          step="10"
          :disabled="limitSaving"
          @change="applyLimit"
        />
        <span class="mono limit-value">{{ limitDraft }}</span>
      </div>
    </div>
  </section>

  <section class="card">
    <div class="card-head">
      <h2>文件接收</h2>
      <span class="tag" :class="{ live: !!net.defaultSaveDir }">
        {{ net.defaultSaveDir ? '自动保存已开启' : '需手动确认' }}
      </span>
    </div>

    <div class="switch-row">
      <div class="switch-text">
        <span class="switch-title">默认保存位置</span>
        <span class="switch-desc ellipsis">
          {{ net.defaultSaveDir || '未设置：收到文件后需手动选择保存目录' }}
        </span>
      </div>
      <div class="row-actions">
        <button class="btn" @click="pickSaveDir">选择目录</button>
        <button v-if="net.defaultSaveDir" class="btn ghost" @click="clearSaveDir">清除</button>
      </div>
    </div>

    <div class="switch-row">
      <div class="switch-text">
        <span class="switch-title">缓存目录</span>
        <span class="switch-desc ellipsis">{{ net.cacheDir || '加载中…' }}</span>
      </div>
      <div class="row-actions">
        <button class="btn" @click="pickCacheDir">选择目录</button>
        <button v-if="net.cacheDirCustom" class="btn ghost" @click="resetCacheDir">
          恢复默认
        </button>
      </div>
    </div>

    <div class="switch-row">
      <div class="switch-text">
        <span class="switch-title">缓存占用</span>
        <span class="switch-desc">
          {{
            cacheStatus ||
            `历史图片与传输临时文件共占用 ${formatSize(net.cacheUsage)}，清理会同时清空剪贴板历史`
          }}
        </span>
      </div>
      <button class="btn" :disabled="clearingCache" @click="clearCache">
        {{ clearingCache ? '清理中…' : '清理缓存' }}
      </button>
    </div>
  </section>

  <section class="card">
    <div class="card-head">
      <h2>系统与更新</h2>
      <span class="tag">v{{ appVersion }}</span>
    </div>

    <div class="switch-row">
      <div class="switch-text">
        <span class="switch-title">系统通知</span>
        <span class="switch-desc">收到文字、图片或文件保存完成时提醒</span>
      </div>
      <button
        class="switch"
        :class="{ on: net.notifyEnabled }"
        role="switch"
        :aria-checked="net.notifyEnabled"
        @click="toggleNotify"
      >
        <span class="knob" />
      </button>
    </div>

    <div class="switch-row">
      <div class="switch-text">
        <span class="switch-title">开机自动启动</span>
        <span class="switch-desc">登录 Windows 后自动运行 ClipFlow</span>
      </div>
      <button
        class="switch"
        :class="{ on: autostartEnabled }"
        role="switch"
        :aria-checked="autostartEnabled"
        :disabled="autostartBusy"
        @click="toggleAutostart"
      >
        <span class="knob" />
      </button>
    </div>

    <div class="switch-row">
      <div class="switch-text">
        <span class="switch-title">软件更新</span>
        <span class="switch-desc">{{ updateStatus || '从 GitHub Releases 检查新版本' }}</span>
      </div>
      <button class="btn" :disabled="checkingUpdate" @click="checkUpdate">
        {{ checkingUpdate ? '处理中…' : '检查更新' }}
      </button>
    </div>
    <p v-if="settingsError" class="error">{{ settingsError }}</p>
  </section>

  <section class="card">
    <div class="card-head">
      <h2>调试工具</h2>
      <span class="tag">测试消息</span>
    </div>
    <div class="connect-form">
      <select v-model="targetId" class="input" :disabled="!connectedDevices.length">
        <option v-if="!connectedDevices.length" value="">暂无已连接设备</option>
        <option v-for="device in connectedDevices" :key="device.deviceId" :value="device.deviceId">
          {{ deviceLabel(device) }}
        </option>
      </select>
      <input v-model="draft" class="input" placeholder="测试消息内容" @keyup.enter="sendTest" />
      <button class="btn primary" :disabled="sending || !draft.trim() || !targetId" @click="sendTest">
        {{ sending ? '发送中…' : '发送' }}
      </button>
    </div>
    <p v-if="sendError" class="error">{{ sendError }}</p>

    <ul v-if="net.inbox.length" class="inbox">
      <li v-for="(item, index) in net.inbox.slice(0, 8)" :key="index" class="inbox-item">
        <div class="inbox-head">
          <span class="mono">{{ testDeviceName(item.deviceId, item.deviceName) }}</span>
          <span class="muted mono">{{ formatTime(item.timestamp) }}</span>
        </div>
        <p class="preview">{{ item.text }}</p>
      </li>
    </ul>
    <p v-else class="hint">测试消息仅用于联调，不会写入剪贴板。</p>
  </section>
</template>

<style scoped>
.switch-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  padding: 10px 12px;
  border-radius: 10px;
  background: var(--bg-elevated);
}

.switch-row + .switch-row {
  margin-top: 8px;
}

.switch-text {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.switch-title {
  font-size: 13px;
}

.switch-desc {
  color: var(--text-muted);
  font-size: 11px;
}

.switch {
  position: relative;
  width: 40px;
  height: 22px;
  flex-shrink: 0;
  border-radius: var(--radius-chip);
  background: var(--bg);
  border: 1px solid var(--border-strong);
  transition: background var(--transition), border-color var(--transition);
}

.switch .knob {
  position: absolute;
  top: 2px;
  left: 2px;
  width: 16px;
  height: 16px;
  border-radius: 50%;
  background: var(--text-muted);
  transition: transform var(--transition), background var(--transition);
}

.switch.on {
  background: var(--accent);
  border-color: transparent;
}

.switch.on .knob {
  transform: translateX(18px);
  background: #fff;
}

.limit-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 20px;
  padding: 10px 12px;
  border-radius: 10px;
  background: var(--bg-elevated);
}

.limit-control {
  display: flex;
  align-items: center;
  gap: 10px;
  flex: 0 0 220px;
}

.slider {
  flex: 1;
  accent-color: var(--accent);
}

.limit-value {
  width: 34px;
  text-align: right;
  color: var(--text-secondary);
}

.row-actions {
  display: flex;
  gap: 8px;
  flex-shrink: 0;
}
</style>
