import { defineStore } from 'pinia'
import { ref } from 'vue'
import { listen } from '@tauri-apps/api/event'
import * as api from '../api/network'
import type {
  ClipboardActivity,
  Device,
  HistoryItem,
  LocalInfo,
  PendingPairing,
  ShareOffer,
  ShareStatus,
  SyncSettings,
  TestMessage,
  TransferProgress
} from '../api/network'

/** 传输条目：在进度事件基础上附加实时速率（字节/秒） */
export type TransferView = TransferProgress & { speed: number }

/** 历史记录每页条数 */
export const HISTORY_PAGE_SIZE = 20

export const useNetworkStore = defineStore('network', () => {
  const local = ref<LocalInfo | null>(null)
  const devices = ref<Device[]>([])
  const pending = ref<PendingPairing[]>([])
  const inbox = ref<TestMessage[]>([])
  const activities = ref<ClipboardActivity[]>([])
  const history = ref<HistoryItem[]>([])
  /** 历史记录总条数 */
  const historyTotal = ref(0)
  /** 历史记录当前页码，从 1 开始 */
  const historyPageNo = ref(1)
  const droppedPaths = ref<string[]>([])
  const offers = ref<ShareOffer[]>([])
  const transfers = ref<Record<string, TransferView>>({})
  /** 每个文件的上一帧进度采样，用于计算速率 */
  const transferSamples = new Map<string, { bytes: number; at: number }>()
  const shareStatuses = ref<ShareStatus[]>([])
  const settings = ref<SyncSettings>({
    enabled: true,
    textEnabled: true,
    imageEnabled: true,
    historyLimit: 100
  })
  const notifyEnabled = ref(true)
  const defaultSaveDir = ref<string | null>(null)
  const cacheDir = ref('')
  const cacheDirCustom = ref(false)
  const cacheUsage = ref(0)
  const ready = ref(false)

  async function refresh() {
    local.value = await api.getLocalInfo()
    devices.value = await api.listDevices()
    pending.value = await api.listPendingPairings()
    offers.value = await api.listShareOffers()
    await loadHistory(1)
    settings.value = await api.getSyncSettings()
    notifyEnabled.value = await api.getNotifyEnabled()
    defaultSaveDir.value = await api.getDefaultSaveDir()
    await refreshCacheInfo()
  }

  /** 分页加载历史记录；传入页码，从 1 开始 */
  async function loadHistory(page = historyPageNo.value) {
    const target = Math.max(1, page)
    const result = await api.historyPage((target - 1) * HISTORY_PAGE_SIZE, HISTORY_PAGE_SIZE)
    history.value = result.items
    historyTotal.value = result.total
    historyPageNo.value = target
    // 记录变少时回退到最后一页，避免停留在空白页
    if (!result.items.length && target > 1) {
      await loadHistory(target - 1)
    }
  }

  /** 读取历史图片原图（data URL） */
  async function loadHistoryImage(id: string) {
    return api.historyImage(id)
  }

  async function refreshCacheInfo() {
    const info = await api.getCacheInfo()
    cacheDir.value = info.dir
    cacheDirCustom.value = info.custom
    cacheUsage.value = info.usage
  }

  async function init() {
    if (ready.value) return
    ready.value = true
    await listen<Device[]>('device-list-updated', (event) => {
      devices.value = event.payload
    })
    await listen<PendingPairing[]>('pairing-updated', (event) => {
      pending.value = event.payload
    })
    await listen<TestMessage>('test-message', (event) => {
      inbox.value.unshift(event.payload)
      inbox.value = inbox.value.slice(0, 20)
    })
    await listen<ClipboardActivity>('clipboard-sync', (event) => {
      activities.value.unshift(event.payload)
      activities.value = activities.value.slice(0, 20)
    })
    await listen<number>('history-updated', () => {
      // 后端只推送总条数，列表按当前页重新拉取
      void loadHistory()
    })
    await listen<SyncSettings>('sync-settings-updated', (event) => {
      settings.value = event.payload
    })
    await listen<boolean>('notify-settings-updated', (event) => {
      notifyEnabled.value = event.payload
    })
    await listen<ShareOffer[]>('share-offer', (event) => {
      offers.value = event.payload
    })
    await listen<TransferProgress>('transfer-progress', (event) => {
      const key = event.payload.shareId + ':' + event.payload.fileId
      const now = performance.now()
      const sample = transferSamples.get(key)
      const previous = transfers.value[key]
      let speed = previous?.speed ?? 0
      if (sample) {
        const seconds = (now - sample.at) / 1000
        if (seconds > 0) {
          const instant = Math.max(0, event.payload.received - sample.bytes) / seconds
          // 进度约每 1 MiB 上报一次，做轻度平滑避免数字频繁跳动
          speed = previous ? previous.speed * 0.5 + instant * 0.5 : instant
        }
      }
      transferSamples.set(key, { bytes: event.payload.received, at: now })
      transfers.value = { ...transfers.value, [key]: { ...event.payload, speed } }
    })
    await listen<ShareStatus>('share-status', (event) => {
      const key = event.payload.shareId + ':' + (event.payload.fileId ?? '')
      // 同一文件的状态就地更新，避免「接收中」与「已保存」等旧状态同时残留
      shareStatuses.value = [
        event.payload,
        ...shareStatuses.value.filter(
          (item) => item.shareId + ':' + (item.fileId ?? '') !== key
        )
      ].slice(0, 20)
      if (
        event.payload.status === 'completed' ||
        event.payload.status === 'sent' ||
        event.payload.status === 'failed' ||
        event.payload.status === 'cancelled'
      ) {
        const next = { ...transfers.value }
        if (event.payload.fileId) {
          delete next[key]
          transferSamples.delete(key)
        } else {
          // 整单取消/失败时不带 fileId，需要清掉该共享下所有进度条目
          const prefix = event.payload.shareId + ':'
          for (const transferKey of Object.keys(next)) {
            if (transferKey.startsWith(prefix)) {
              delete next[transferKey]
              transferSamples.delete(transferKey)
            }
          }
        }
        transfers.value = next
      }
    })
    await refresh()
  }

  async function connect(ip: string, port: number) {
    await api.connectDevice(ip, port)
    devices.value = await api.listDevices()
  }

  async function disconnect(deviceId: string) {
    await api.disconnectDevice(deviceId)
    devices.value = await api.listDevices()
  }

  async function accept(deviceId: string) {
    await api.acceptPairing(deviceId)
  }

  async function reject(deviceId: string) {
    await api.rejectPairing(deviceId)
  }

  async function removeTrusted(deviceId: string) {
    await api.removeTrustedDevice(deviceId)
    devices.value = await api.listDevices()
  }

  async function sendTest(deviceId: string, text: string) {
    await api.sendTestMessage(deviceId, text)
  }

  async function toggleEnabled() {
    settings.value = await api.setSyncSettings(
      !settings.value.enabled,
      settings.value.textEnabled,
      settings.value.imageEnabled
    )
  }

  async function toggleText() {
    settings.value = await api.setSyncSettings(
      settings.value.enabled,
      !settings.value.textEnabled,
      settings.value.imageEnabled
    )
  }

  async function toggleImage() {
    settings.value = await api.setSyncSettings(
      settings.value.enabled,
      settings.value.textEnabled,
      !settings.value.imageEnabled
    )
  }

  async function share(deviceId: string, deviceName: string, paths: string[]) {
    await api.shareFiles(deviceId, deviceName, paths)
  }

  async function acceptOffer(shareId: string, fileIds: string[], targetDir: string) {
    await api.acceptShare(shareId, fileIds, targetDir)
    offers.value = offers.value.filter((offer) => offer.shareId !== shareId)
  }

  async function rejectOffer(shareId: string) {
    await api.rejectShare(shareId)
    offers.value = offers.value.filter((offer) => offer.shareId !== shareId)
  }

  async function cancelTransfer(shareId: string, fileId?: string) {
    await api.cancelShare(shareId, fileId)
  }

  async function setNotify(enabled: boolean) {
    notifyEnabled.value = await api.setNotifyEnabled(enabled)
  }

  async function setDefaultSaveDir(dir: string | null) {
    defaultSaveDir.value = await api.setDefaultSaveDir(dir)
  }

  async function setCacheDir(dir: string | null) {
    const info = await api.setCacheDir(dir)
    cacheDir.value = info.dir
    cacheDirCustom.value = info.custom
    cacheUsage.value = info.usage
  }

  async function clearCache() {
    const freed = await api.clearCache()
    await loadHistory(1)
    await refreshCacheInfo()
    return freed
  }

  async function copyHistory(id: string) {
    await api.copyHistoryItem(id)
  }

  async function setHistoryLimit(limit: number) {
    settings.value = await api.setHistoryLimit(limit)
  }

  async function setAlias(deviceId: string, alias: string | null) {
    await api.setDeviceAlias(deviceId, alias)
    devices.value = await api.listDevices()
  }

  function setDropped(paths: string[]) {
    droppedPaths.value = paths
  }

  return {
    local,
    devices,
    pending,
    inbox,
    activities,
    history,
    historyTotal,
    historyPageNo,
    droppedPaths,
    offers,
    transfers,
    shareStatuses,
    settings,
    notifyEnabled,
    defaultSaveDir,
    cacheDir,
    cacheDirCustom,
    cacheUsage,
    ready,
    init,
    refresh,
    refreshCacheInfo,
    connect,
    disconnect,
    accept,
    reject,
    removeTrusted,
    sendTest,
    toggleEnabled,
    toggleText,
    toggleImage,
    share,
    acceptOffer,
    rejectOffer,
    cancelTransfer,
    setNotify,
    setDefaultSaveDir,
    setCacheDir,
    clearCache,
    copyHistory,
    loadHistory,
    loadHistoryImage,
    setHistoryLimit,
    setAlias,
    setDropped
  }
})
