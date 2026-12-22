<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { HISTORY_PAGE_SIZE, useNetworkStore } from '../stores/network'
import { deviceLabel, formatSize } from '../api/network'
import type { HistoryItem } from '../api/network'

const net = useNetworkStore()

const copyError = ref('')
const copiedId = ref('')
let copiedTimer: number | undefined

const lightboxItem = ref<HistoryItem | null>(null)
const lightboxSrc = ref('')
const lightboxLoading = ref(false)
const paging = ref(false)

const pageCount = computed(() =>
  Math.max(1, Math.ceil(net.historyTotal / HISTORY_PAGE_SIZE))
)

function formatTime(timestamp: number) {
  return new Date(timestamp).toLocaleTimeString('zh-CN', { hour12: false })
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

async function goPage(page: number) {
  if (paging.value || page < 1 || page > pageCount.value) return
  paging.value = true
  copyError.value = ''
  try {
    await net.loadHistory(page)
  } catch (err) {
    copyError.value = String(err)
  } finally {
    paging.value = false
  }
}

async function openImage(item: HistoryItem) {
  copyError.value = ''
  lightboxItem.value = item
  lightboxSrc.value = ''
  lightboxLoading.value = true
  try {
    lightboxSrc.value = await net.loadHistoryImage(item.id)
  } catch (err) {
    copyError.value = String(err)
    lightboxItem.value = null
  } finally {
    lightboxLoading.value = false
  }
}

function closeImage() {
  lightboxItem.value = null
  lightboxSrc.value = ''
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape' && lightboxItem.value) closeImage()
}

onMounted(() => window.addEventListener('keydown', onKeydown))
onUnmounted(() => window.removeEventListener('keydown', onKeydown))
</script>

<template>
  <section class="card">
    <div class="card-head">
      <h2>同步记录</h2>
      <span class="tag">{{ net.historyTotal }} 条</span>
    </div>

    <p v-if="copyError" class="error">{{ copyError }}</p>

    <ul v-if="net.history.length" class="history-list">
      <li v-for="item in net.history" :key="item.id" class="history-row">
        <button
          v-if="item.thumbnail"
          class="thumb-btn"
          type="button"
          title="点击放大查看"
          @click="openImage(item)"
        >
          <img class="thumb" :src="item.thumbnail" alt="图片预览" />
        </button>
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

    <div v-if="pageCount > 1" class="pager">
      <button class="btn" :disabled="paging || net.historyPageNo <= 1" @click="goPage(net.historyPageNo - 1)">
        上一页
      </button>
      <span class="muted mono">{{ net.historyPageNo }} / {{ pageCount }}</span>
      <button
        class="btn"
        :disabled="paging || net.historyPageNo >= pageCount"
        @click="goPage(net.historyPageNo + 1)"
      >
        下一页
      </button>
    </div>

    <p class="hint">
      历史记录会持久化保存在本机配置目录：文字与图片可点击「复制」重新写入剪贴板，图片点击可放大查看，清空历史或清理缓存会删除本地文件。
    </p>
  </section>

  <Teleport to="body">
    <div v-if="lightboxItem" class="lightbox" @click.self="closeImage">
      <button class="lightbox-close" type="button" @click="closeImage">关闭</button>
      <img v-if="lightboxSrc" class="lightbox-image" :src="lightboxSrc" alt="历史图片" />
      <p v-else class="lightbox-tip">{{ lightboxLoading ? '加载中…' : '图片不可用' }}</p>
    </div>
  </Teleport>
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

.thumb-btn {
  flex-shrink: 0;
  padding: 0;
  border: none;
  background: none;
  cursor: zoom-in;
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

.pager {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 12px;
  margin-top: 12px;
  font-size: 12px;
}

.lightbox {
  position: fixed;
  inset: 0;
  z-index: 60;
  display: grid;
  place-items: center;
  padding: 40px;
  background: rgba(10, 10, 12, 0.86);
}

.lightbox-image {
  max-width: 92vw;
  max-height: 86vh;
  border-radius: 10px;
  box-shadow: 0 12px 40px rgba(0, 0, 0, 0.45);
  object-fit: contain;
}

.lightbox-close {
  position: absolute;
  top: 20px;
  right: 24px;
  padding: 6px 14px;
  border: 1px solid var(--border);
  border-radius: 999px;
  background: var(--bg-elevated);
  color: var(--text);
  font-size: 12px;
  cursor: pointer;
}

.lightbox-tip {
  color: var(--text-secondary);
  font-size: 13px;
}
</style>
