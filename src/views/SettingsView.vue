<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useNetworkStore } from '../stores/network'

const net = useNetworkStore()

const targetId = ref('')
const draft = ref('')
const sending = ref(false)
const sendError = ref('')
const limitDraft = ref(net.settings.historyLimit)
const limitSaving = ref(false)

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
  return device?.alias || deviceName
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
        <span class="switch-desc">超出后自动删除最早记录，仅存于内存，退出即清空</span>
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
      <h2>调试工具</h2>
      <span class="tag">测试消息</span>
    </div>
    <div class="connect-form">
      <select v-model="targetId" class="input" :disabled="!connectedDevices.length">
        <option v-if="!connectedDevices.length" value="">暂无已连接设备</option>
        <option v-for="device in connectedDevices" :key="device.deviceId" :value="device.deviceId">
          {{ device.deviceName }}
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
</style>
