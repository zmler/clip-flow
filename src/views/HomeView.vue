<script setup lang="ts">
import { computed, ref } from 'vue'
import { useNetworkStore } from '../stores/network'
import { deviceLabel, DEFAULT_TCP_PORT } from '../api/network'
import type { Device, PendingPairing } from '../api/network'

const net = useNetworkStore()

const manualIp = ref('')
const manualPort = ref(DEFAULT_TCP_PORT)
const connecting = ref(false)
const connectError = ref('')

const pairedDevices = computed(() => net.devices.filter((device) => device.trusted))
const unpairedDevices = computed(() => net.devices.filter((device) => !device.trusted))
const onlineCount = computed(() => net.devices.filter((device) => device.online).length)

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

async function manualConnect() {
  const ip = manualIp.value.trim()
  if (!ip) {
    connectError.value = '请输入对端 IPv4 地址'
    return
  }
  connecting.value = true
  connectError.value = ''
  try {
    await net.connect(ip, Number(manualPort.value) || DEFAULT_TCP_PORT)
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
  if (!window.confirm(`确认移除与「${deviceLabel(device)}」的配对？移除后将拒绝其同步。`)) return
  connectError.value = ''
  try {
    await net.removeTrusted(device.deviceId)
  } catch (err) {
    connectError.value = String(err)
  }
}

async function editAlias(device: Device) {
  const input = window.prompt(
    `为「${device.deviceName}」设置别名（留空恢复原名）`,
    device.alias ?? ''
  )
  if (input === null) return
  connectError.value = ''
  try {
    const alias = input.trim()
    await net.setAlias(device.deviceId, alias ? alias : null)
  } catch (err) {
    connectError.value = String(err)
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
      <h2>已配对设备</h2>
      <span class="tag">{{ pairedDevices.length }} 台</span>
    </div>

    <ul v-if="pairedDevices.length" class="device-list">
      <li v-for="device in pairedDevices" :key="device.deviceId" class="device-row">
        <span class="status-dot" :class="{ offline: !device.connected }" />
        <div class="device-main">
          <div class="device-title">
            <span>{{ deviceLabel(device) }}</span>
            <span v-if="device.alias" class="tag small">{{ device.deviceName }}</span>
            <span class="tag small accent">{{ device.connected ? '已连接' : '离线' }}</span>
          </div>
          <div class="device-meta mono">
            {{ device.ip ?? '地址未知' }}:{{ device.tcpPort ?? '—' }} · {{ shortId(device.deviceId) }}
          </div>
        </div>
        <button class="btn ghost" @click="editAlias(device)">别名</button>
        <button v-if="device.connected" class="btn ghost" @click="disconnectDevice(device)">断开</button>
        <button
          v-else
          class="btn ghost"
          :disabled="!device.ip || !device.tcpPort"
          @click="connectDevice(device)"
        >
          立即重连
        </button>
        <button class="btn danger" @click="removeTrusted(device)">移除配对</button>
      </li>
    </ul>
    <div v-else class="empty">
      <p>还没有已配对设备</p>
      <span>连接一台设备并确认配对后，会出现在这里；重启后自动尝试重连。</span>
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
            <span>{{ deviceLabel(device) }}</span>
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
      <input
        v-model.number="manualPort"
        class="input mono port"
        type="number"
        placeholder="端口"
      />
      <button class="btn primary" :disabled="connecting" @click="manualConnect">
        {{ connecting ? '连接中…' : '连接' }}
      </button>
    </div>
    <p class="hint">
      默认端口 {{ net.local?.tcpPort ?? DEFAULT_TCP_PORT }}；连接后若对方未配对，将弹出配对确认。
    </p>
  </section>
</template>

<style scoped>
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

.input.port {
  flex: 0 0 96px;
}
</style>
