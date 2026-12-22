<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import {
  clearCrashLog,
  openLogDir,
  readDiagnosticLogs,
  type DiagnosticLogs
} from '../api/network'

const logs = ref<DiagnosticLogs | null>(null)
const loading = ref(false)
const clearing = ref(false)
const loadError = ref('')
const actionError = ref('')

interface CrashEntry {
  time: string
  detail: string
}

/** 崩溃日志按行解析为「时间 + 内容」，最新记录排在最前 */
const crashEntries = computed(() => {
  return (logs.value?.crashLog ?? '')
    .split('\n')
    .map((line) => line.trim())
    .filter(Boolean)
    .map((line) => {
      const match = line.match(/^\[(\d+)\]\s*(.*)$/)
      if (!match) {
        return { time: '', detail: line }
      }
      const time = new Date(Number(match[1])).toLocaleString('zh-CN', { hour12: false })
      return { time, detail: match[2] }
    })
    .reverse()
})

const errorLines = computed(() => (logs.value?.errorLines ?? []).slice().reverse())

async function load() {
  loading.value = true
  loadError.value = ''
  try {
    logs.value = await readDiagnosticLogs()
  } catch (err) {
    loadError.value = `读取日志失败：${String(err)}`
  } finally {
    loading.value = false
  }
}

async function clearCrash() {
  actionError.value = ''
  clearing.value = true
  try {
    await clearCrashLog()
    await load()
  } catch (err) {
    actionError.value = String(err)
  } finally {
    clearing.value = false
  }
}

async function openDir() {
  actionError.value = ''
  try {
    await openLogDir()
  } catch (err) {
    actionError.value = String(err)
  }
}

onMounted(load)
</script>

<template>
  <section class="card">
    <div class="card-head">
      <h2>崩溃日志</h2>
      <span class="tag" :class="{ live: crashEntries.length }">
        {{ crashEntries.length ? `${crashEntries.length} 条记录` : '无记录' }}
      </span>
    </div>
    <p v-if="logs" class="log-dir muted ellipsis">日志目录：{{ logs.logDir }}</p>
    <ul v-if="crashEntries.length" class="log-list">
      <li v-for="(entry, index) in crashEntries" :key="index" class="log-item">
        <span v-if="entry.time" class="log-time mono">{{ entry.time }}</span>
        <span class="log-text mono is-error">{{ entry.detail }}</span>
      </li>
    </ul>
    <div v-else class="empty">
      <p>暂无崩溃记录</p>
      <span>应用发生 panic 时会自动记录到 crash.log</span>
    </div>
    <div class="log-actions">
      <button class="btn" :disabled="loading" @click="load">
        {{ loading ? '刷新中…' : '刷新' }}
      </button>
      <button
        v-if="crashEntries.length"
        class="btn danger"
        :disabled="clearing"
        @click="clearCrash"
      >
        {{ clearing ? '清空中…' : '清空崩溃日志' }}
      </button>
      <button class="btn ghost" @click="openDir">打开日志目录</button>
    </div>
    <p v-if="actionError" class="error">{{ actionError }}</p>
  </section>

  <section class="card">
    <div class="card-head">
      <h2>运行错误</h2>
      <span class="tag" :class="{ live: errorLines.length }">
        {{ errorLines.length ? `最近 ${errorLines.length} 条` : '无记录' }}
      </span>
    </div>
    <ul v-if="errorLines.length" class="log-list">
      <li v-for="(line, index) in errorLines" :key="index" class="log-item">
        <span
          class="log-text mono"
          :class="line.includes('ERROR') ? 'is-error' : 'is-warn'"
        >{{ line }}</span>
      </li>
    </ul>
    <div v-else class="empty">
      <p>暂无错误与警告</p>
      <span>展示运行日志中最近的 WARN / ERROR 条目</span>
    </div>
    <div class="log-actions">
      <button class="btn" :disabled="loading" @click="load">刷新</button>
      <button class="btn ghost" @click="openDir">打开日志目录</button>
    </div>
    <p v-if="loadError" class="error">{{ loadError }}</p>
  </section>
</template>

<style scoped>
.log-dir {
  margin: -8px 0 12px;
  font-size: 11px;
}

.log-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
  max-height: 320px;
  margin: 0;
  padding: 10px 12px;
  overflow-y: auto;
  border: 1px solid var(--border);
  border-radius: 10px;
  background: var(--bg-elevated);
  list-style: none;
}

.log-item {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.log-time {
  color: var(--text-muted);
  font-size: 11px;
}

.log-text {
  font-size: 11px;
  line-height: 1.5;
  white-space: pre-wrap;
  word-break: break-all;
  user-select: text;
}

.log-text.is-error {
  color: var(--danger);
}

.log-text.is-warn {
  color: #fbbf24;
}

.log-actions {
  display: flex;
  gap: 8px;
  margin-top: 12px;
}
</style>
