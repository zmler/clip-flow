<script setup lang="ts">
import { computed, ref } from 'vue'
import { open } from '@tauri-apps/plugin-dialog'
import { deviceLabel, formatSize, formatSpeed, revealFile } from '../api/network'
import { useNetworkStore } from '../stores/network'
import type { TransferView } from '../stores/network'
import type { ShareOffer } from '../api/network'

const net = useNetworkStore()

const shareTargetId = ref('')
const shareError = ref('')
const sharing = ref(false)

const pendingPaths = computed(() => net.droppedPaths)
const connectedDevices = computed(() => net.devices.filter((device) => device.connected))
const progressList = computed(() => Object.values(net.transfers))

if (connectedDevices.value.length) {
  shareTargetId.value = connectedDevices.value[0].deviceId
}

function fileName(path: string) {
  return path.split(/[\\/]/).pop() ?? path
}

function percent(item: TransferView) {
  if (!item.total) return 0
  return Math.min(100, Math.round((item.received / item.total) * 100))
}

function statusLabel(status: string, message: string | null) {
  if (status === 'downloading') return '接收中'
  if (status === 'sent') return '已发送'
  if (status === 'completed') return '已保存'
  if (status === 'failed') return '失败'
  if (status === 'rejected') return '已被拒绝'
  if (status === 'cancelled') return '已取消'
  return message ?? '已发送'
}

function offerDeviceName(offer: ShareOffer) {
  const device = net.devices.find((entry) => entry.deviceId === offer.deviceId)
  return deviceLabel(device, offer.deviceName)
}

async function pickFiles() {
  shareError.value = ''
  const selected = await open({ multiple: true, directory: false })
  if (!selected) return
  net.setDropped(Array.isArray(selected) ? selected : [selected])
}

async function pickFolder() {
  shareError.value = ''
  const selected = await open({ multiple: true, directory: true })
  if (!selected) return
  net.setDropped(Array.isArray(selected) ? selected : [selected])
}

async function shareNow() {
  if (!shareTargetId.value || !pendingPaths.value.length) return
  sharing.value = true
  shareError.value = ''
  try {
    const device = net.devices.find((item) => item.deviceId === shareTargetId.value)
    await net.share(shareTargetId.value, deviceLabel(device), pendingPaths.value)
    net.setDropped([])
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

async function cancelTransfer(item: TransferView) {
  shareError.value = ''
  try {
    await net.cancelTransfer(item.shareId, item.fileId)
  } catch (err) {
    shareError.value = String(err)
  }
}

async function openSavedFile(path: string) {
  if (!path) return
  try {
    await revealFile(path)
  } catch (err) {
    shareError.value = String(err)
  }
}
</script>

<template>
  <section class="card">
    <div class="card-head">
      <h2>发送文件</h2>
      <span class="tag">{{ net.offers.length }} 个待接收</span>
    </div>

    <div class="dropzone" @click="pickFiles">
      <span class="drop-title">拖放文件或文件夹到窗口，或点击选择文件</span>
      <span class="drop-desc">单次最多 200 个文件，大小仅受接收方磁盘剩余空间限制；文件夹会递归展开</span>
    </div>
    <button class="btn ghost small folder-btn" @click="pickFolder">选择文件夹</button>

    <ul v-if="pendingPaths.length" class="file-list">
      <li v-for="path in pendingPaths" :key="path" class="file-row">
        <span class="mono ellipsis">{{ fileName(path) }}</span>
      </li>
    </ul>

    <div class="connect-form share-form">
      <select v-model="shareTargetId" class="input" :disabled="!connectedDevices.length">
        <option v-if="!connectedDevices.length" value="">暂无已连接设备</option>
        <option v-for="device in connectedDevices" :key="device.deviceId" :value="device.deviceId">
          {{ deviceLabel(device) }}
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
    <p v-if="!connectedDevices.length" class="hint">暂无已连接设备，请先在首页完成配对连接。</p>
  </section>

  <section class="card">
    <div class="card-head">
      <h2>待接收</h2>
      <span class="tag">{{ net.defaultSaveDir ? '自动保存已开启' : '确认后才会传输' }}</span>
    </div>

    <div v-if="net.offers.length" class="offers">
      <div v-for="offer in net.offers" :key="offer.shareId" class="offer">
        <div class="offer-head">
          <span>{{ offerDeviceName(offer) }} 发来 {{ offer.files.length }} 个文件</span>
          <div class="pairing-actions">
            <button class="btn primary" @click="acceptOffer(offer)">选择目录并接收</button>
            <button class="btn ghost" @click="rejectOffer(offer)">拒绝</button>
          </div>
        </div>
        <ul class="file-list">
          <li v-for="file in offer.files" :key="file.fileId" class="file-row">
            <span class="mono ellipsis">{{ file.relativePath || file.name }}</span>
            <span class="muted mono">{{ formatSize(file.size) }}</span>
          </li>
        </ul>
      </div>
    </div>
    <p v-if="net.defaultSaveDir" class="hint">
      已设置默认保存位置，收到的文件会自动保存到 {{ net.defaultSaveDir }}（可在设置中修改）。
    </p>
    <p v-else class="hint">文件不会自动保存；对方确认并选择目录后才开始传输。</p>
    <p class="hint">单次最多 200 个文件，传输大小仅受目标磁盘剩余空间限制。</p>

    <ul v-if="progressList.length" class="inbox">
      <li v-for="item in progressList" :key="item.shareId + item.fileId" class="inbox-item">
        <div class="inbox-head">
          <span class="mono ellipsis">{{ item.name }}</span>
          <span class="status-right">
            <span class="muted mono">{{ formatSpeed(item.speed) }}</span>
            <span class="muted mono">{{ percent(item) }}%</span>
            <button class="btn small ghost" @click="cancelTransfer(item)">取消</button>
          </span>
        </div>
        <div class="bar"><span :style="{ width: percent(item) + '%' }" /></div>
      </li>
    </ul>

    <ul v-if="net.shareStatuses.length" class="inbox">
      <li
        v-for="(item, index) in net.shareStatuses.slice(0, 8)"
        :key="item.shareId + '-' + index"
        class="inbox-item"
      >
        <div class="inbox-head">
          <span class="mono ellipsis">{{ item.name ?? '共享文件' }}</span>
          <span class="status-right">
            <span class="muted mono">{{ statusLabel(item.status, item.message) }}</span>
            <button
              v-if="item.status === 'completed' && item.message"
              class="btn small"
              @click="openSavedFile(item.message ?? '')"
            >
              打开目录
            </button>
          </span>
        </div>
        <p v-if="item.message && item.status === 'completed'" class="preview">{{ item.message }}</p>
      </li>
    </ul>
  </section>
</template>

<style scoped>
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

.dropzone:hover {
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
  max-height: 240px;
  overflow-y: auto;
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

.folder-btn {
  margin-top: 8px;
}

.share-form {
  margin-top: 12px;
}

.offers {
  display: flex;
  flex-direction: column;
  gap: 10px;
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

.pairing-actions {
  display: flex;
  gap: 8px;
  flex-shrink: 0;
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

.btn.small {
  padding: 2px 9px;
  font-size: 11px;
}

.status-right {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
}
</style>
