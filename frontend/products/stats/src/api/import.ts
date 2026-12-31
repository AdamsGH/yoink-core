import { apiClient } from '@core/lib/api-client'

export interface ImportStatus {
  job_id: string
  status: 'running' | 'done' | 'error'
  inserted: number
  skipped: number
  duplicates?: number
  unsupported?: number
  events: number
  processed: number
  total: number
  error: string | null
}

export interface ImportLimits {
  max_bytes: number
  max_messages: number
  chunk_bytes: number
  lan_origin: string | null
}

interface Receipt {
  received: number
  job: ImportStatus | null
}

export interface UploadProgress {
  received: number
  part: number
  parts: number
  attempt: number
  direct: boolean
}

function delay(ms: number, signal: AbortSignal) {
  return new Promise<void>((resolve, reject) => {
    signal.throwIfAborted()
    const timer = setTimeout(() => {
      signal.removeEventListener('abort', abort)
      resolve()
    }, ms)
    function abort() {
      clearTimeout(timer)
      reject(signal.reason)
    }
    signal.addEventListener('abort', abort, { once: true })
  })
}

async function retry<T>(request: () => Promise<T>, signal: AbortSignal, onRetry?: (attempt: number) => void) {
  for (let attempt = 1; ; attempt++) {
    signal.throwIfAborted()
    try {
      return await request()
    } catch (error) {
      const status = (error as { response?: { status: number } }).response?.status
      if (attempt >= 3 || (status && status < 500 && status !== 408 && status !== 429)) throw error
      onRetry?.(attempt + 1)
      await delay(500 * attempt, signal)
    }
  }
}

// Never discover hosts from the client network or URL parameters. Only the
// owner-authenticated server config may nominate an alternate credential target.
async function directBase(limits: ImportLimits, signal: AbortSignal) {
  const origin = limits.lan_origin
  if (!origin) return
  try {
    const url = new URL(origin)
    if (url.protocol !== 'https:' || url.origin !== origin || origin === location.origin) return
    const baseURL = origin + '/api/v1'
    const { data } = await apiClient.get<ImportLimits>('/stats/import/limits', {
      baseURL, signal, timeout: 2500,
    })
    if (data.lan_origin === origin && data.chunk_bytes === limits.chunk_bytes
      && data.max_bytes === limits.max_bytes && data.max_messages === limits.max_messages) return baseURL
  } catch {
    signal.throwIfAborted()
  }
  return undefined
}

export const importApi = {
  limits: (signal: AbortSignal) =>
    apiClient.get<ImportLimits>('/stats/import/limits', { signal, timeout: 15_000 }),

  async startFromFile(file: File, chatId: number, limits: ImportLimits, signal: AbortSignal,
    progress: (value: UploadProgress) => void): Promise<ImportStatus> {
    const size = limits.chunk_bytes
    if (!Number.isSafeInteger(size) || size <= 0 || !file.size || file.size > limits.max_bytes) {
      throw new Error('Invalid upload size')
    }
    const id = Array.from(crypto.getRandomValues(new Uint8Array(16)), n => n.toString(16).padStart(2, '0')).join('')
    const url = '/stats/import/uploads/' + id
    const parts = Math.ceil(file.size / size)
    let baseURL = await directBase(limits, signal)
    try {
      for (let offset = 0; offset < file.size; offset += size) {
        const part = offset / size + 1
        const update = (attempt: number) => progress({ received: offset, part, parts, attempt, direct: !!baseURL })
        update(1)
        const chunk = file.slice(offset, offset + size, 'application/octet-stream')
        const { data } = await retry(() => apiClient.put<Receipt>(url, chunk, {
          ...(baseURL && { baseURL }),
          params: { chat_id: chatId, offset, total: file.size },
          timeout: baseURL ? 15_000 : 60_000, signal,
        }), signal, attempt => {
          // Both origins terminate at the same job manager. Keep the ID and offset.
          baseURL = undefined
          update(attempt)
        })
        // Only acknowledged bytes count. A browser upload event is not a receipt.
        if (data.received !== offset + chunk.size || !!data.job !== (data.received === file.size)) {
          throw new Error('Invalid upload receipt')
        }
        if (data.job) return data.job
      }
      throw new Error('Missing import job')
    } catch (error) {
      // Only discards unfinished uploads. The server also expires idle sessions.
      void apiClient.delete(url, { timeout: 5000 }).catch(() => {})
      throw error
    }
  },

  startFromPath: (path: string, chatId: number, signal: AbortSignal) =>
    apiClient.post<ImportStatus>('/stats/import/by-path?batched=true', { path, chat_id: chatId }, { timeout: 60_000, signal }),

  async follow(initial: ImportStatus, signal: AbortSignal, update: (job: ImportStatus) => void) {
    let job = initial
    while (job.status === 'running') {
      await delay(1500, signal)
      const { data } = await retry(() =>
        apiClient.get<ImportStatus>('/stats/import/' + job.job_id, { timeout: 15_000, signal }), signal)
      job = data
      update(job)
    }
    return job
  },
}
