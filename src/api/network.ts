import { invoke } from '@tauri-apps/api/core'

export interface NetInterface {
  name: string
  ip: string
  netmask: string
}

export interface LocalInfo {
  deviceId: string
  deviceName: string
  tcpPort: number
  udpPort: number
  fingerprint: string
  shortCode: string
  interfaces: NetInterface[]
}

export interface Device {
  deviceId: string
  deviceName: string
  alias: string | null
  ip: string | null
  tcpPort: number | null
  online: boolean
  connected: boolean
  trusted: boolean
  source: string
  remoteAddr: string | null
}

/** 设备显示名：优先使用用户设置的别名，统一在此处映射 */
export function deviceLabel(
  device?: Pick<Device, 'alias' | 'deviceName'> | null,
  fallback?: string | null
): string {
  return device?.alias?.trim() || device?.deviceName || fallback?.trim() || '设备'
}

/** 默认 TCP 端口，与 Rust 端 storage::DEFAULT_TCP_PORT 保持一致 */
export const DEFAULT_TCP_PORT = 38671

/** 字节数格式化，用于文件大小、缓存大小等展示 */
export function formatSize(bytes: number) {
  if (bytes >= 1024 * 1024 * 1024) return (bytes / 1024 / 1024 / 1024).toFixed(2) + ' GB'
  if (bytes >= 1024 * 1024) return (bytes / 1024 / 1024).toFixed(1) + ' MB'
  if (bytes >= 1024) return (bytes / 1024).toFixed(1) + ' KB'
  return bytes + ' B'
}

/** 传输速率格式化 */
export function formatSpeed(bytesPerSecond: number) {
  if (!bytesPerSecond || bytesPerSecond < 1) return '—'
  return formatSize(Math.round(bytesPerSecond)) + '/s'
}

export interface PendingPairing {
  deviceId: string
  deviceName: string
  ip: string
  tcpPort: number
  fingerprint: string
  shortCode: string
  role: 'inbound' | 'outbound'
  createdAt: number
}

export interface TestMessage {
  deviceId: string
  deviceName: string
  text: string
  timestamp: number
}

export interface SyncSettings {
  enabled: boolean
  textEnabled: boolean
  imageEnabled: boolean
  historyLimit: number
}

export interface ClipboardActivity {
  direction: 'sent' | 'received'
  preview: string
  size: number
  deviceName: string | null
  timestamp: number
}

export interface ShareFileMeta {
  fileId: string
  name: string
  size: number
  hash: string
  /** 文件夹分享时的相对路径（含根目录名），单文件分享为空 */
  relativePath?: string | null
}

export interface ShareOffer {
  shareId: string
  deviceId: string
  deviceName: string
  files: ShareFileMeta[]
  createdAt: number
}

export interface TransferProgress {
  shareId: string
  fileId: string
  name: string
  received: number
  total: number
}

export interface ShareStatus {
  shareId: string
  fileId: string | null
  name: string | null
  status: 'sent' | 'downloading' | 'completed' | 'failed' | 'rejected' | 'cancelled'
  message: string | null
}

export interface HistoryItem {
  id: string
  direction: 'sent' | 'received'
  contentType: 'text' | 'image'
  preview: string
  size: number
  deviceId: string | null
  deviceName: string | null
  timestamp: number
  thumbnail: string | null
}

export const getLocalInfo = () => invoke<LocalInfo>('get_local_info')

export const listDevices = () => invoke<Device[]>('list_devices')

export const listPendingPairings = () =>
  invoke<PendingPairing[]>('list_pending_pairings')

export const connectDevice = (ip: string, port: number) =>
  invoke<void>('connect_device', { ip, port })

export const disconnectDevice = (deviceId: string) =>
  invoke<void>('disconnect_device', { deviceId })

export const acceptPairing = (deviceId: string) =>
  invoke<void>('accept_pairing', { deviceId })

export const rejectPairing = (deviceId: string) =>
  invoke<void>('reject_pairing', { deviceId })

export const removeTrustedDevice = (deviceId: string) =>
  invoke<void>('remove_trusted_device', { deviceId })

export const sendTestMessage = (deviceId: string, text: string) =>
  invoke<void>('send_test_message', { deviceId, text })

export const getSyncSettings = () => invoke<SyncSettings>('get_sync_settings')

export const setSyncSettings = (
  enabled: boolean,
  textEnabled: boolean,
  imageEnabled: boolean
) => invoke<SyncSettings>('set_sync_settings', { enabled, textEnabled, imageEnabled })

export const shareFiles = (deviceId: string, deviceName: string, paths: string[]) =>
  invoke<ShareOffer>('share_files', { deviceId, deviceName, paths })

export const listShareOffers = () => invoke<ShareOffer[]>('list_share_offers')

export const acceptShare = (shareId: string, fileIds: string[], targetDir: string) =>
  invoke<void>('accept_share', { shareId, fileIds, targetDir })

export const rejectShare = (shareId: string) =>
  invoke<void>('reject_share', { shareId })

export const cancelShare = (shareId: string, fileId?: string) =>
  invoke<void>('cancel_share', { shareId, fileId: fileId ?? null })

export const getNotifyEnabled = () => invoke<boolean>('get_notify_enabled')

export const getDefaultSaveDir = () => invoke<string | null>('get_default_save_dir')

export const setDefaultSaveDir = (dir: string | null) =>
  invoke<string | null>('set_default_save_dir', { dir })

/** 清理接收传输残留的临时文件，返回释放的字节数 */
export const clearTransferCache = () => invoke<number>('clear_transfer_cache')

export interface CacheInfo {
  /** 当前生效的缓存目录 */
  dir: string
  /** 是否为用户自定义目录 */
  custom: boolean
  /** 当前缓存占用字节数 */
  usage: number
}

export const getCacheInfo = () => invoke<CacheInfo>('get_cache_info')

/** 设置缓存目录；传 null 恢复默认（系统临时目录） */
export const setCacheDir = (dir: string | null) =>
  invoke<CacheInfo>('set_cache_dir', { dir })

/** 清理历史图片与传输临时缓存，返回释放的字节数 */
export const clearCache = () => invoke<number>('clear_cache')

export const setNotifyEnabled = (enabled: boolean) =>
  invoke<boolean>('set_notify_enabled', { enabled })

export interface HistoryPage {
  items: HistoryItem[]
  /** 历史记录总条数，用于翻页 */
  total: number
}

export const historyPage = (offset: number, limit: number) =>
  invoke<HistoryPage>('history_page', { offset, limit })

/** 读取历史图片原图（data URL），用于点击放大查看 */
export const historyImage = (id: string) => invoke<string>('history_image', { id })

export const copyHistoryItem = (id: string) =>
  invoke<void>('copy_history_item', { id })

export const setHistoryLimit = (limit: number) =>
  invoke<SyncSettings>('set_history_limit', { limit })

export const setDeviceAlias = (deviceId: string, alias: string | null) =>
  invoke<void>('set_device_alias', { deviceId, alias })

export const revealFile = (path: string) => invoke<void>('reveal_file', { path })

export interface DiagnosticLogs {
  /** 崩溃日志内容（crash.log 末尾），无记录时为空 */
  crashLog: string
  /** 运行日志中的 WARN/ERROR 行，按时间正序 */
  errorLines: string[]
  /** 日志目录，用于提示文件位置 */
  logDir: string
}

export const readDiagnosticLogs = () => invoke<DiagnosticLogs>('read_diagnostic_logs')

export const clearCrashLog = () => invoke<void>('clear_crash_log')

export const openLogDir = () => invoke<void>('open_log_dir')
