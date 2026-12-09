<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { open } from '@tauri-apps/plugin-dialog'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { useNetworkStore } from '../stores/network'
import type { Device, PendingPairing, ShareOffer, ShareStatus, TransferProgress } from '../api/network'

const net = useNetworkStore()

const manualIp = ref('')
const manualPort = ref(38671)
const connecting = ref(false)
const connectError = ref('')

const targetId = ref('')
const draft = ref('')
const sending = ref(false)
const sendError = ref('')

const shareTargetId = ref('')
const pendingPaths = ref<string[]>([])
const shareError = ref('')
const sharing = ref(false)
const dragging = ref(false)
let unlistenDrag: (() => void) | undefined

const pairedDevices = computed(() => net.devices.filter((device) => device.trusted))
const unpairedDevices = computed(() => net.devices.filter((device) => !device.trusted))
const connectedDevices = computed(() => net.devices.filter((device) => device.connected))
const onlineCount = computed(() => net.devices.filter((device) => device.online).length)
const progressList = computed(() => Object.values(net.transfers))

onMounted(async () => {
  unlistenDrag = await getCurrentWebview().onDragDropEvent((event) => {
    if (event.payload.type === 'enter' || event.payload.type === 'over') {
      dragging.value = true
      return
    }
    dragging.value = false
    if (event.payload.type === 'drop') {
      pendingPaths.value = event.payload.paths
      shareError.value = ''
    }
  })
})

onUnmounted(() => {
  if (unlistenDrag) unlistenDrag()
})

watch(
  connectedDevices,
  (list) => {
    if (!list.some((device) => device.deviceId === shareTargetId.value)) {
      shareTargetId.value = list[0]?.deviceId ?? ''
    }
    if (!list.some((device) => device.deviceId === targetId.value)) {
      targetId.value = list[0]?.deviceId ?? ''
    }
  },
  { immediate: true }
)

function sourceLabel(source: string) {
  if (source === 'discovery') return '自动发现'
  if (source === 'manual') return '手动添加'
  if (source === 'paired') return '已配对'
  return '已连接'
}

function shortId(id: string) {
  return id.slice(0, 8)
}

function shortFingerprint(fingerprint: string) {
  return fingerprint.slice(0, 16)
}

function formatTime(timestamp: number) {
  return new Date(timestamp).toLocaleTimeString('zh-CN', { hour12: false })
}

function formatSize(bytes: number) {
  if (bytes >= 1024 * 1024 * 1024) return (bytes / 1024 / 1024 / 1024).toFixed(2) + ' GB'
  if (bytes >= 1024 * 1024) return (bytes / 1024 / 1024).toFixed(1) + ' MB'
  if (bytes >= 1024) return (bytes / 1024).toFixed(1) + ' KB'
  return bytes + ' B'
}

function fileName(path: string) {
  return path.split(/[\\/]/).pop() ?? path
}

function percent(item: TransferProgress) {
  if (!item.total) return 0
  return Math.min(100, Math.round((item.received / item.total) * 100))
}

function statusLabel(status: ShareStatus['status']) {
  if (status === 'downloading') return '接收中'
  if (status === 'completed') return '已保存'
  if (status === 'failed') return '失败'
  if (status === 'rejected') return '已拒绝'
  return '已发送'
}

async function pickFiles() {
  shareError.value = ''
  const selected = await open({ multiple: true, directory: false })
  if (!selected) return
  pendingPaths.value = Array.isArray(selected) ? selected : [selected]
}

async function shareNow() {
  if (!shareTargetId.value || !pendingPaths.value.length) return
  sharing.value = true
  shareError.value = ''
  try {
    const device = net.devices.find((item) => item.deviceId === shareTargetId.value)
    await net.share(shareTargetId.value, device?.deviceName ?? '设备', pendingPaths.value)
    pendingPaths.value = []
  } catch (err) {
    shareError.value = String(err)
  } finally {
    sharing.value = false
  }
}

async function acceptOffer(offer: ShareOffer) {
  shareError.value = ''
  const dir = await open({ directory: true })
  if (!dir || Array.isArray(dir)) return
  try {
    await net.acceptOffer(offer.shareId, offer.files.map((file) => file.fileId), dir)
  } catch (err) {
    shareError.value = String(err)
  }
}

async function rejectOffer(offer: ShareOffer) {
  shareError.value = ''
  try {
    await net.rejectOffer(offer.shareId)
  } catch (err) {
    shareError.value = String(err)
  }
}

async function manualConnect() {
  const ip = manualIp.value.trim()
  if (!ip) {
    connectError.value = '请输入对端 IPv4 地址'
    return
  }
  connecting.value = true
  connectError.value = ''
  try {
    await net.connect(ip, Number(manualPort.value) || 38671)
  } catch (err) {
    connectError.value = String(err)
  } finally {
    connecting.value = false
  }
}

async function connectDevice(device: Device) {
  if (!device.ip || !device.tcpPort) return
  connectError.value = ''
  try {
    await net.connect(device.ip, device.tcpPort)
  } catch (err) {
    connectError.value = String(err)
  }
}

async function disconnectDevice(device: Device) {
  try {
    await net.disconnect(device.deviceId)
  } catch (err) {
    connectError.value = String(err)
  }
}

async function acceptPairing(item: PendingPairing) {
  connectError.value = ''
  try {
    await net.accept(item.deviceId)
  } catch (err) {
    connectError.value = String(err)
  }
}

async function rejectPairing(item: PendingPairing) {
  connectError.value = ''
  try {
    await net.reject(item.deviceId)
  } catch (err) {
    connectError.value = String(err)
  }
}

async function removeTrusted(device: Device) {
  if (!window.confirm(`确认移除与「${device.deviceName}」的配对？移除后将拒绝其同步。`)) return
  connectError.value = ''
  try {
    await net.removeTrusted(device.deviceId)
  } catch (err) {
    connectError.value = String(err)
  }
}

async function send() {
  if (!targetId.value || !draft.value.trim()) return
  sending.value = true
  sendError.value = ''
  try {
    await net.sendTest(targetId.value, draft.value.trim())
    draft.value = ''
  } catch (err) {
    sendError.value = String(err)
  } finally {
    sending.value = false
  }
}
</script>

<template>
  <p v-if="connectError" class="error banner">{{ connectError }}</p>

  <section v-if="net.pending.length" class="card pairing-card">
    <div class="card-head">
      <h2>配对请求</h2>
      <span class="tag accent">{{ net.pending.length }} 个待确认</span>
    </div>
    <div v-for="item in net.pending" :key="item.deviceId" class="pairing-row">
      <div class="pairing-main">
        <div class="device-title">
          <span>{{ item.deviceName }}</span>
          <span class="tag small">{{ item.role === 'inbound' ? '对方请求连接' : '等待对方确认' }}</span>
        </div>
        <div class="device-meta mono">{{ item.ip }}:{{ item.tcpPort }} · {{ shortId(item.deviceId) }}</div>
        <div class="fingerprint">
          <span>安全码</span>
          <strong class="mono code">{{ item.shortCode }}</strong>
          <span class="muted mono">证书指纹 {{ shortFingerprint(item.fingerprint) }}…</span>
        </div>
      </div>
      <div class="pairing-actions">
        <button v-if="item.role === 'inbound'" class="btn primary" @click="acceptPairing(item)">
          接受配对
        </button>
        <button class="btn ghost" @click="rejectPairing(item)">
          {{ item.role === 'inbound' ? '拒绝' : '取消' }}
        </button>
      </div>
    </div>
    <p class="hint">请先与对方核对安全码一致，再接受配对；接受后双方进入可信列表，未配对设备无法同步。</p>
  </section>

  <section class="card">
    <div class="card-head">
      <h2>本机设备</h2>
      <span class="tag" :class="{ live: net.local }">{{ net.local ? '监听中' : '未就绪' }}</span>
    </div>

    <template v-if="net.local">
      <div class="field-grid">
        <div class="field">
          <span class="field-label">设备名称</span>
          <span class="field-value">{{ net.local.deviceName }}</span>
        </div>
        <div class="field">
          <span class="field-label">设备 ID</span>
          <span class="field-value mono" :title="net.local.deviceId">{{ net.local.deviceId }}</span>
        </div>
        <div class="field">
          <span class="field-label">本机安全码</span>
          <span class="field-value mono">{{ net.local.shortCode }}</span>
        </div>
        <div class="field">
          <span class="field-label">TCP / UDP 端口</span>
          <span class="field-value mono">{{ net.local.tcpPort }} / {{ net.local.udpPort }}</span>
        </div>
      </div>

      <div class="interfaces">
        <span class="field-label">本机 IPv4 地址</span>
        <div class="chips">
          <span v-for="iface in net.local.interfaces" :key="iface.name" class="iface-chip">
            <span class="mono">{{ iface.ip }}</span>
            <span class="iface-name">{{ iface.name }}</span>
          </span>
          <span v-if="!net.local.interfaces.length" class="muted">未找到可用网卡</span>
        </div>
      </div>
    </template>
    <p v-else class="hint">正在读取本机网络信息…</p>
  </section>

  <section class="card">
    <div class="card-head">
      <h2>文字同步</h2>
      <span class="tag" :class="{ live: net.settings.enabled && (net.settings.textEnabled || net.settings.imageEnabled) }">
        {{ !net.settings.enabled ? '总开关关闭' : net.settings.textEnabled || net.settings.imageEnabled ? '同步中' : '同步项已关闭' }}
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

    <ul v-if="net.activities.length" class="inbox">
      <li
        v-for="(item, index) in net.activities.slice(0, 6)"
        :key="item.timestamp + '-' + index"
        class="inbox-item"
      >
        <div class="inbox-head">
          <span class="mono">
            {{ item.direction === 'sent' ? '已发送' : '已接收' }}
            <span class="muted">· {{ item.deviceName || '本机' }}</span>
          </span>
          <span class="muted mono">{{ formatTime(item.timestamp) }} · {{ item.size }} B</span>
        </div>
        <p class="preview">{{ item.preview }}</p>
      </li>
    </ul>
    <p v-else class="hint">复制一段文字后，已配对设备会自动同步；此处显示最近活动。</p>
  </section>

  <section class="card">
    <div class="card-head">
      <h2>文件分享</h2>
      <span class="tag">{{ net.offers.length }} 个待接收</span>
    </div>

    <div class="dropzone" :class="{ dragging }" @click="pickFiles">
      <span class="drop-title">{{ dragging ? '松开以加入待分享文件' : '拖放文件到窗口，或点击选择文件' }}</span>
      <span class="drop-desc">单文件不超过 2 GiB，单次最多 20 个；不支持文件夹</span>
    </div>

    <ul v-if="pendingPaths.length" class="file-list">
      <li v-for="path in pendingPaths" :key="path" class="file-row">
        <span class="mono ellipsis">{{ fileName(path) }}</span>
      </li>
    </ul>

    <div class="connect-form share-form">
      <select v-model="shareTargetId" class="input" :disabled="!connectedDevices.length">
        <option v-if="!connectedDevices.length" value="">暂无已连接设备</option>
        <option v-for="device in connectedDevices" :key="device.deviceId" :value="device.deviceId">
          {{ device.deviceName }}
        </option>
      </select>
      <button
        class="btn primary"
        :disabled="sharing || !pendingPaths.length || !shareTargetId"
        @click="shareNow"
      >
        {{ sharing ? '发送中…' : '分享' }}
      </button>
    </div>
    <p v-if="shareError" class="error">{{ shareError }}</p>

    <div v-if="net.offers.length" class="offers">
      <div v-for="offer in net.offers" :key="offer.shareId" class="offer">
        <div class="offer-head">
          <span>{{ offer.deviceName }} 发来 {{ offer.files.length }} 个文件</span>
          <div class="pairing-actions">
            <button class="btn primary" @click="acceptOffer(offer)">选择目录并接收</button>
            <button class="btn ghost" @click="rejectOffer(offer)">拒绝</button>
          </div>
        </div>
        <ul class="file-list">
          <li v-for="file in offer.files" :key="file.fileId" class="file-row">
            <span class="mono ellipsis">{{ file.name }}</span>
            <span class="muted mono">{{ formatSize(file.size) }}</span>
          </li>
        </ul>
      </div>
    </div>

    <ul v-if="progressList.length" class="inbox">
      <li v-for="item in progressList" :key="item.shareId + item.fileId" class="inbox-item">
        <div class="inbox-head">
          <span class="mono ellipsis">{{ item.name }}</span>
          <span class="muted mono">{{ percent(item) }}%</span>
        </div>
        <div class="bar"><span :style="{ width: percent(item) + '%' }" /></div>
      </li>
    </ul>

    <ul v-if="net.shareStatuses.length" class="inbox">
      <li
        v-for="(item, index) in net.shareStatuses.slice(0, 5)"
        :key="item.shareId + '-' + index"
        class="inbox-item"
      >
        <div class="inbox-head">
          <span class="mono">{{ item.name ?? '共享文件' }}</span>
          <span class="muted mono">{{ statusLabel(item.status) }}</span>
        </div>
        <p class="preview">{{ item.message ?? '' }}</p>
      </li>
    </ul>
    <p v-else class="hint">接收方确认并选择保存目录后才会开始传输，文件不会自动保存。</p>
  </section>

  <section class="card">
    <div class="card-head">
      <h2>已配对设备</h2>
      <span class="tag">{{ pairedDevices.length }} 台</span>
    </div>

    <ul v-if="pairedDevices.length" class="device-list">
      <li v-for="device in pairedDevices" :key="device.deviceId" class="device-row">
        <span class="status-dot" :class="{ offline: !device.connected }" />
        <div class="device-main">
          <div class="device-title">
            <span>{{ device.deviceName }}</span>
            <span class="tag small accent">{{ device.connected ? '已连接' : '离线' }}</span>
          </div>
          <div class="device-meta mono">
            {{ device.ip ?? '地址未知' }}:{{ device.tcpPort ?? '—' }} · {{ shortId(device.deviceId) }}
          </div>
        </div>
        <button v-if="device.connected" class="btn ghost" @click="disconnectDevice(device)">断开</button>
        <button class="btn danger" @click="removeTrusted(device)">移除配对</button>
      </li>
    </ul>
    <div v-else class="empty">
      <p>还没有已配对设备</p>
      <span>连接一台设备并在下方确认配对后，会出现在这里；重启后自动尝试重连。</span>
    </div>
  </section>

  <section class="card">
    <div class="card-head">
      <h2>局域网设备</h2>
      <span class="tag">{{ onlineCount }} 在线 / {{ net.devices.length }} 台</span>
    </div>

    <ul v-if="unpairedDevices.length" class="device-list">
      <li v-for="device in unpairedDevices" :key="device.deviceId" class="device-row">
        <span class="status-dot" :class="{ offline: !device.online }" />
        <div class="device-main">
          <div class="device-title">
            <span>{{ device.deviceName }}</span>
            <span class="tag small">{{ sourceLabel(device.source) }}</span>
            <span class="tag small">未配对</span>
          </div>
          <div class="device-meta mono">
            {{ device.ip ?? '地址未知' }}:{{ device.tcpPort ?? '—' }} · {{ shortId(device.deviceId) }}
          </div>
        </div>
        <button
          class="btn"
          :disabled="!device.ip || !device.tcpPort"
          @click="connectDevice(device)"
        >
          配对连接
        </button>
      </li>
    </ul>
    <div v-else class="empty">
      <p>暂未发现未配对设备</p>
      <span>保持两台电脑在同一局域网；若自动发现被网络隔离，请使用下方手动连接。</span>
    </div>
  </section>

  <section class="card">
    <div class="card-head">
      <h2>手动连接</h2>
      <span class="tag">手动 IP 为必选能力</span>
    </div>
    <div class="connect-form">
      <input v-model="manualIp" class="input mono" placeholder="对端 IPv4，如 192.168.1.8" />
      <input v-model.number="manualPort" class="input mono port" type="number" placeholder="端口" />
      <button class="btn primary" :disabled="connecting" @click="manualConnect">
        {{ connecting ? '连接中…' : '连接' }}
      </button>
    </div>
    <p class="hint">
      默认端口 {{ net.local?.tcpPort ?? 38671 }}；连接后若对方未配对，将弹出配对确认。
    </p>
  </section>

  <section class="card">
    <div class="card-head">
      <h2>测试消息</h2>
      <span class="tag">{{ net.inbox.length }} 条</span>
    </div>

    <div class="connect-form">
      <select v-model="targetId" class="input" :disabled="!connectedDevices.length">
        <option v-if="!connectedDevices.length" value="">暂无已连接设备</option>
        <option v-for="device in connectedDevices" :key="device.deviceId" :value="device.deviceId">
          {{ device.deviceName }}
        </option>
      </select>
      <input
        v-model="draft"
        class="input"
        placeholder="输入测试消息"
        :disabled="!connectedDevices.length"
        @keyup.enter="send"
      />
      <button class="btn primary" :disabled="sending || !connectedDevices.length" @click="send">
        发送
      </button>
    </div>
    <p v-if="sendError" class="error">{{ sendError }}</p>

    <ul v-if="net.inbox.length" class="inbox">
      <li v-for="(item, index) in net.inbox" :key="item.timestamp + '-' + index" class="inbox-item">
        <div class="inbox-head">
          <span class="mono">{{ item.deviceName }}</span>
          <span class="muted mono">{{ formatTime(item.timestamp) }}</span>
        </div>
        <p>{{ item.text }}</p>
      </li>
    </ul>
    <p v-else class="hint">收到的测试消息会显示在这里，用于验证双向通信。</p>
  </section>
</template>

<style scoped>
.card {
  padding: 18px 20px;
  margin-bottom: 14px;
  border: 1px solid var(--border);
  border-radius: var(--radius-card);
  background: var(--bg-card);
}

.pairing-card {
  border-color: rgba(124, 92, 252, 0.45);
  background: linear-gradient(180deg, rgba(124, 92, 252, 0.1), var(--bg-card) 60%);
}

.card-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 16px;
}

.card-head h2 {
  margin: 0;
  font-size: 14px;
  font-weight: 600;
}

.tag {
  padding: 3px 9px;
  border-radius: var(--radius-chip);
  background: var(--bg-elevated);
  color: var(--text-secondary);
  font-size: 11px;
}

.tag.live {
  background: rgba(52, 211, 153, 0.14);
  color: var(--success);
}

.tag.small {
  padding: 1px 7px;
  font-size: 10px;
}

.tag.accent {
  background: var(--accent-soft);
  color: #b9a6ff;
}

.field-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px 16px;
}

.field {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 10px 12px;
  border-radius: 10px;
  background: var(--bg-elevated);
  min-width: 0;
}

.field-label {
  color: var(--text-muted);
  font-size: 11px;
}

.field-value {
  color: var(--text);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.interfaces {
  margin-top: 14px;
}

.chips {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 8px;
}

.iface-chip {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 4px 10px;
  border: 1px solid var(--border);
  border-radius: var(--radius-chip);
  background: var(--bg-elevated);
  font-size: 11px;
}

.iface-name {
  color: var(--text-muted);
}

.device-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin: 0;
  padding: 0;
  list-style: none;
}

.device-row {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 10px 12px;
  border-radius: 10px;
  background: var(--bg-elevated);
}

.status-dot {
  width: 8px;
  height: 8px;
  flex-shrink: 0;
  border-radius: 50%;
  background: var(--success);
}

.status-dot.offline {
  background: var(--text-muted);
}

.device-main {
  flex: 1;
  min-width: 0;
}

.device-title {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
}

.device-meta {
  margin-top: 3px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.pairing-row {
  display: flex;
  align-items: center;
  gap: 14px;
  padding: 12px;
  border-radius: 10px;
  background: var(--bg-elevated);
}

.pairing-row + .pairing-row {
  margin-top: 8px;
}

.pairing-main {
  flex: 1;
  min-width: 0;
}

.pairing-actions {
  display: flex;
  gap: 8px;
  flex-shrink: 0;
}

.fingerprint {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 6px;
  color: var(--text-secondary);
  font-size: 11px;
}

.fingerprint .code {
  padding: 2px 8px;
  border-radius: 6px;
  background: var(--accent-soft);
  color: #c4b5fd;
  letter-spacing: 1px;
}

.btn {
  padding: 6px 14px;
  border-radius: var(--radius-chip);
  background: var(--bg-card);
  border: 1px solid var(--border-strong);
  color: var(--text-secondary);
  font-size: 12px;
  transition: background var(--transition), color var(--transition);
}

.btn:hover:not(:disabled) {
  background: var(--accent);
  border-color: transparent;
  color: #fff;
}

.btn:disabled {
  opacity: 0.45;
  cursor: default;
}

.btn.primary {
  background: var(--accent);
  border-color: transparent;
  color: #fff;
}

.btn.primary:hover:not(:disabled) {
  background: var(--accent-hover);
}

.btn.ghost {
  background: transparent;
}

.btn.danger {
  color: var(--danger);
  border-color: rgba(248, 113, 113, 0.35);
}

.btn.danger:hover:not(:disabled) {
  background: rgba(248, 113, 113, 0.16);
  border-color: transparent;
  color: var(--danger);
}

.connect-form {
  display: flex;
  gap: 8px;
}

.input {
  flex: 1;
  min-width: 0;
  padding: 8px 12px;
  border: 1px solid var(--border);
  border-radius: 10px;
  background: var(--bg-elevated);
  color: var(--text);
  font-size: 12px;
  outline: none;
  transition: border-color var(--transition);
}

.input:focus {
  border-color: var(--accent);
}

.input:disabled {
  opacity: 0.5;
}

.input.port {
  flex: 0 0 96px;
}

.hint {
  margin: 12px 0 0;
  color: var(--text-muted);
  font-size: 11px;
}

.error {
  margin: 10px 0 0;
  color: var(--danger);
  font-size: 11px;
}

.error.banner {
  margin: 0 0 12px;
  padding: 8px 12px;
  border: 1px solid rgba(248, 113, 113, 0.35);
  border-radius: 10px;
  background: rgba(248, 113, 113, 0.1);
}

.muted {
  color: var(--text-muted);
}

.empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 6px;
  padding: 24px 12px;
  border: 1px dashed var(--border-strong);
  border-radius: 10px;
  text-align: center;
}

.empty p {
  margin: 0;
  color: var(--text-secondary);
}

.empty span {
  color: var(--text-muted);
  font-size: 11px;
}

.inbox {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin: 14px 0 0;
  padding: 0;
  list-style: none;
}

.inbox-item {
  padding: 10px 12px;
  border-radius: 10px;
  background: var(--bg-elevated);
}

.inbox-head {
  display: flex;
  justify-content: space-between;
  color: var(--text-secondary);
  font-size: 11px;
}

.inbox-item p {
  margin: 6px 0 0;
  font-size: 13px;
  word-break: break-all;
}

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

.preview {
  margin: 6px 0 0;
  font-size: 13px;
  color: var(--text);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.dropzone {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 6px;
  padding: 22px 12px;
  border: 1px dashed var(--border-strong);
  border-radius: 10px;
  background: var(--bg-elevated);
  cursor: pointer;
  transition: border-color var(--transition), background var(--transition);
}

.dropzone:hover,
.dropzone.dragging {
  border-color: var(--accent);
  background: var(--accent-soft);
}

.drop-title {
  color: var(--text-secondary);
  font-size: 13px;
}

.drop-desc {
  color: var(--text-muted);
  font-size: 11px;
}

.file-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin: 10px 0 0;
  padding: 0;
  list-style: none;
}

.file-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 6px 10px;
  border-radius: 8px;
  background: var(--bg-elevated);
  font-size: 12px;
}

.ellipsis {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.share-form {
  margin-top: 12px;
}

.offers {
  display: flex;
  flex-direction: column;
  gap: 10px;
  margin-top: 14px;
}

.offer {
  padding: 12px;
  border: 1px solid var(--border-strong);
  border-radius: 10px;
  background: var(--bg-elevated);
}

.offer-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  font-size: 13px;
}

.bar {
  height: 4px;
  margin-top: 8px;
  border-radius: 999px;
  background: var(--bg);
  overflow: hidden;
}

.bar span {
  display: block;
  height: 100%;
  background: var(--accent);
  transition: width 0.2s linear;
}
</style>
