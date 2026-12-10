<script setup lang="ts">
import { ref } from 'vue'
import { useNetworkStore } from '../stores/network'
import { deviceLabel } from '../api/network'
import type { HistoryItem } from '../api/network'

const net = useNetworkStore()

const copyError = ref('')
const copiedId = ref('')
let copiedTimer: number | undefined

function formatTime(timestamp: number) {
  return new Date(timestamp).toLocaleTimeString('zh-CN', { hour12: false })
}

function formatSize(bytes: number) {
  if (bytes >= 1024 * 1024) return (bytes / 1024 / 1024).toFixed(1) + ' MB'
  if (bytes >= 1024) return (bytes / 1024).toFixed(1) + ' KB'
  return bytes + ' B'
}

function displayDevice(item: HistoryItem) {
  if (!item.deviceId) return item.deviceName ?? '设备'
  const device = net.devices.find((entry) => entry.deviceId === item.deviceId)
  return deviceLabel(device, item.deviceName)
}

async function copyItem(item: HistoryItem) {
  copyError.value = ''
  try {
    await net.copyHistory(item.id)
    copiedId.value = item.id
    window.clearTimeout(copiedTimer)
    copiedTimer = window.setTimeout(() => {
      copiedId.value = ''
    }, 1500)
  } catch (err) {
    copyError.value = String(err)
  }
}
</script>

<template>
  <section class="card">
    <div class="card-head">
      <h2>同步记录</h2>
      <span class="tag">{{ net.history.length }} 条</span>
    </div>

    <p v-if="copyError" class="error">{{ copyError }}</p>

    <ul v-if="net.history.length" class="history-list">
      <li v-for="item in net.history" :key="item.id" class="history-row">
        <img v-if="item.thumbnail" class="thumb" :src="item.thumbnail" alt="图片预览" />
        <div v-else class="thumb text-thumb">{{ item.contentType === 'image' ? '图' : '文' }}</div>
        <div class="history-main">
          <div class="history-head">
            <span class="tag small" :class="{ accent: item.direction === 'received' }">
              {{ item.direction === 'sent' ? '本机发送' : '接收自 ' + displayDevice(item) }}
            </span>
            <span class="tag small">{{ item.contentType === 'image' ? '图片' : '文字' }}</span>
            <span class="muted mono">{{ formatTime(item.timestamp) }} · {{ formatSize(item.size) }}</span>
          </div>
          <p class="preview">{{ item.preview }}</p>
        </div>
        <button class="btn" @click="copyItem(item)">
          {{ copiedId === item.id ? '已复制' : '复制' }}
        </button>
      </li>
    </ul>
    <div v-else class="empty">
      <p>还没有同步记录</p>
      <span>复制文字或图片后，记录会按时间显示在这里，点击「复制」可重新写入剪贴板。</span>
    </div>

    <p class="hint">历史记录仅保留在本次运行内存中，退出应用后清空，不会写入磁盘。</p>
  </section>
</template>

<style scoped>
.history-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin: 0;
  padding: 0;
  list-style: none;
}

.history-row {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 10px 12px;
  border-radius: 10px;
  background: var(--bg-elevated);
}

.history-main {
  flex: 1;
  min-width: 0;
}

.thumb {
  width: 44px;
  height: 44px;
  flex-shrink: 0;
  border-radius: 8px;
  object-fit: cover;
  background: var(--bg);
}

.text-thumb {
  display: grid;
  place-items: center;
  color: var(--text-muted);
  font-size: 12px;
}

.history-head {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  font-size: 11px;
}

.history-row .preview {
  color: var(--text-secondary);
}
</style>
