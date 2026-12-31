import { useEffect, useRef, useState } from 'react'
import { importApi, type ImportLimits, type ImportStatus, type UploadProgress } from '@stats/api/import'

function failure(error: unknown, tracking: boolean) {
  const status = (error as { response?: { status: number } }).response?.status
  if (status === 403) return 'Only the owner can import chat history.'
  if (tracking) return status === 404
    ? 'This job is no longer available. Check the group stats before importing again.'
    : 'Lost contact with the server. The import may still be running.'
  if (status === 413) return 'The upload exceeds a size limit on the server or proxy.'
  if (status === 400) return 'Invalid or expired upload. Check the file or path and try again.'
  if (status === 404 || status === 502 || status === 504) {
    return 'The upload service is unavailable. Wait for Yoink to reconnect, then retry the same file.'
  }
  if (status === 503) return 'The import service is busy. Try again shortly.'
  return 'Could not confirm the upload. Check your connection and try again.'
}

export function useImport(onComplete?: () => void) {
  const [limits, setLimits] = useState<ImportLimits | null>(null)
  const [reload, setReload] = useState(0)
  const [error, setError] = useState('')
  const [submitting, setSubmitting] = useState(false)
  const [upload, setUpload] = useState<UploadProgress | null>(null)
  const [job, setJob] = useState<ImportStatus | null>(null)
  const current = useRef<AbortController | null>(null)

  useEffect(() => {
    const controller = new AbortController()
    setError('')
    importApi.limits(controller.signal)
      .then(({ data }) => setLimits(data))
      .catch(() => {
        if (!controller.signal.aborted) setError('Could not load import limits.')
      })
    return () => {
      controller.abort()
      current.current?.abort()
    }
  }, [reload])

  async function submit(chatId: number, source: File | string | ImportStatus) {
    if (!limits || current.current) return
    const controller = new AbortController()
    const { signal } = controller
    current.current = controller
    setSubmitting(true)
    setError('')
    setJob(null)
    let tracking = false
    try {
      const started = typeof source === 'string'
        ? (await importApi.startFromPath(source, chatId, signal)).data
        : source instanceof File
          ? await importApi.startFromFile(source, chatId, limits, signal, setUpload)
          : source
      signal.throwIfAborted()
      setUpload(null)
      setJob(started)
      tracking = true
      const result = await importApi.follow(started, signal, setJob)
      if (!signal.aborted && (result.status === 'done' || result.inserted > 0)) onComplete?.()
    } catch (err) {
      if (!signal.aborted) setError(failure(err, tracking))
    } finally {
      current.current = null
      setSubmitting(false)
      setUpload(null)
    }
  }
  return {
    limits, error, submitting, upload, job, submit,
    retryLimits: () => setReload(value => value + 1),
    cancel: () => current.current?.abort(),
  }
}
