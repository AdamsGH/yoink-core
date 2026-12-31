import { CircleCheck, CircleX, FileUp, LoaderCircle } from 'lucide-react'
import { useCallback, useEffect, useState } from 'react'

import type { ImportStatus } from '@stats/api/import'
import { useImport } from './useImport'
import { statsApi } from '@stats/api/stats'
import { Button, Card, CardContent, CardHeader, CardTitle, Input, Label } from '@ui'
import { PageContainer } from '@app'
import { toast } from '@core/components/ui/toast'
import type { StatsGroup } from '@stats/types'

function DropZone({
  onFile,
  disabled,
}: {
  onFile: (f: File) => void
  disabled: boolean
}) {
  const [dragging, setDragging] = useState(false)

  const handle = useCallback(
    (f: File | null | undefined) => {
      if (!f) return
      if (!f.name.endsWith('.json')) {
        toast.error('File must be a .json export')
        return
      }
      onFile(f)
    },
    [onFile],
  )

  return (
    <label
      onDragOver={(e) => { e.preventDefault(); setDragging(true) }}
      onDragLeave={() => setDragging(false)}
      onDrop={(e) => {
        e.preventDefault()
        setDragging(false)
        if (!disabled) handle(e.dataTransfer.files[0])
      }}
      className={[
        'flex min-h-24 cursor-pointer flex-col items-center justify-center gap-1.5 rounded-lg border-2 border-dashed p-4 text-center transition-colors focus-within:ring-2 focus-within:ring-ring',
        dragging ? 'border-primary bg-primary/5' : 'border-border hover:border-primary/50',
        disabled ? 'pointer-events-none opacity-50' : '',
      ].join(' ')}
    >
      <FileUp className="size-6" aria-hidden="true" />
      <span className="text-sm font-medium">Drop result.json or click to browse</span>
      <input
        disabled={disabled}
        type="file"
        accept=".json"
        className="sr-only"
        onChange={(e) => handle(e.target.files?.[0])}
      />
    </label>
  )
}

const jobErrors: Record<string, string> = {
  too_many_messages: 'The export contains too many messages. Export a shorter date range.',
  message_too_large: 'An individual message exceeds 2 MiB. Export without embedded media.',
  invalid_export: 'Invalid Telegram Desktop export. Export one chat in JSON format.',
  import_stopped: 'The import stopped or timed out. You can safely retry.',
  access_denied: 'Owner access is required.',
  import_failed: 'The server could not save the import.',
}

function StatusCard({ status }: { status: ImportStatus }) {
  const isRunning = status.status === 'running'
  const isError = status.status === 'error'
  const isDone = status.status === 'done'

  return (
    <div
      className={[
        'rounded-lg border p-4 text-sm',
        isDone ? 'border-green-500/40 bg-green-500/5' : '',
        isError ? 'border-destructive/40 bg-destructive/5' : '',
        isRunning ? 'border-border bg-muted/30' : '',
      ].join(' ')}
    >
      <div role="status" className="flex items-center gap-2 font-medium">
        {isRunning && <LoaderCircle aria-hidden="true" className="size-4 motion-safe:animate-spin" />}
        {isDone && <CircleCheck aria-hidden="true" className="size-4" />}
        {isError && <CircleX aria-hidden="true" className="size-4" />}
        <span>
          {isRunning ? 'Importing...' : isDone ? 'Import complete' : 'Import failed'}
        </span>
      </div>

      {isRunning && status.total > 0 && (
        <div className="mt-3 space-y-1">
          <div className="flex justify-between text-xs text-muted-foreground">
            <span>{status.processed.toLocaleString()} / {status.total.toLocaleString()} messages</span>
            <span>{Math.round((status.processed / status.total) * 100)}%</span>
          </div>
          <div className="h-1.5 w-full rounded-full bg-muted overflow-hidden">
            <div
              className="h-full rounded-full bg-primary transition-all duration-300"
              style={{ width: `${Math.round((status.processed / status.total) * 100)}%` }}
            />
          </div>
        </div>
      )}

      {isRunning && status.total === 0 && (
        <p className="mt-2 text-xs text-muted-foreground">Parsing JSON file...</p>
      )}

      {isDone && (
        <div className="mt-2 grid grid-cols-3 gap-2 text-center">
          <div className="rounded bg-muted/50 p-2">
            <div className="text-lg font-bold">{status.inserted.toLocaleString()}</div>
            <div className="text-xs text-muted-foreground">Inserted</div>
          </div>
          <div className="rounded bg-muted/50 p-2">
            <div className="text-lg font-bold">{status.skipped.toLocaleString()}</div>
            <div className="text-xs text-muted-foreground">Skipped</div>
          </div>
          <div className="rounded bg-muted/50 p-2">
            <div className="text-lg font-bold">{status.total.toLocaleString()}</div>
            <div className="text-xs text-muted-foreground">Export records</div>
          </div>
          {status.duplicates != null && status.unsupported != null && status.skipped > 0 && (
            <p className="col-span-3 text-xs">
              Skipped: {status.duplicates.toLocaleString()} already saved, {status.unsupported.toLocaleString()} unsupported.
            </p>
          )}
          <p className="col-span-3 text-xs text-muted-foreground">
            Membership events saved: {status.events.toLocaleString()}
          </p>
        </div>
      )}

      {isError && (
        <p role="alert" className="mt-2 text-destructive text-xs">
          {jobErrors[status.error ?? ''] ?? status.error}
          {status.inserted > 0 && ` Saved ${status.inserted.toLocaleString()} messages before stopping. Re-import to finish.`}
        </p>
      )}
    </div>
  )
}

type ImportMode = 'upload' | 'path'

export default function ImportPage({ defaultChatId, onComplete }: { defaultChatId?: string; onComplete?: () => void } = {}) {
  const [groups, setGroups] = useState<StatsGroup[]>([])
  const [group, setGroup] = useState('')
  const [manualId, setManualId] = useState('')
  const manual = groups.length === 0 || group === '__custom'
  const chatId = defaultChatId ?? (manual ? manualId.trim() : group)
  const [mode, setMode] = useState<ImportMode>('upload')
  const [file, setFile] = useState<File | null>(null)
  const [serverPath, setServerPath] = useState('')
  const { limits, error, submitting, upload, job, submit, cancel, retryLimits } = useImport(onComplete)
  const uploadPct = upload && file ? Math.floor(upload.received * 100 / file.size) : null
  const tooLarge = !!(file && limits && file.size > limits.max_bytes)
  const selected = mode === 'upload' ? file : serverPath.trim()
  const validChat = /^-[1-9]\d*$/.test(chatId) && Number.isSafeInteger(Number(chatId))
  const canSubmit = limits && validChat && !submitting && (mode === 'upload' ? file?.size && !tooLarge : selected)

  useEffect(() => {
    if (defaultChatId) return
    statsApi
      .getGroups()
      .then((r) => {
        setGroups(r.data)
        if (r.data.length === 1) setGroup(String(r.data[0].chat_id))
      })
      .catch(() => {})
  }, [defaultChatId])

  return (
    <PageContainer>
      <div className="space-y-5">
      <Card>
        <CardHeader className="px-4 py-3">
          <CardTitle className="text-base">Import Telegram Desktop export</CardTitle>
        </CardHeader>
        <CardContent className="px-4 py-3 space-y-4">
          {!defaultChatId && (
            <div className="space-y-1.5">
              <Label>Target group</Label>
              {groups.length > 0 ? (
                <select
                  value={group}
                  onChange={(e) => setGroup(e.target.value)}
                  disabled={submitting}
                  className="w-full rounded-md border border-input bg-background px-3 py-2 text-sm focus:outline-none focus:ring-2 focus:ring-ring"
                >
                  <option value="">Select a group...</option>
                  {groups.map((g) => (
                    <option key={g.chat_id} value={String(g.chat_id)}>
                      {g.title} ({g.chat_id})
                    </option>
                  ))}
                  <option value="__custom">Enter manually...</option>
                </select>
              ) : null}
              {manual && (
                <Input
                  placeholder="e.g. -1001234567890"
                  value={manualId}
                  onChange={(e) => setManualId(e.target.value)}
                  disabled={submitting}
                />
              )}
            </div>
          )}

          <div className="space-y-2">
            <Label>Method</Label>
            <div className="flex rounded-md border w-fit">
              <button
                onClick={() => setMode('upload')}
                className={`h-8 px-3 text-xs rounded-l-md transition-colors ${mode === 'upload' ? 'bg-muted font-semibold' : 'hover:bg-muted/50'}`}
                disabled={submitting}
              >
                File upload
              </button>
              <button
                onClick={() => setMode('path')}
                className={`h-8 px-3 text-xs rounded-r-md transition-colors ${mode === 'path' ? 'bg-muted font-semibold' : 'hover:bg-muted/50'}`}
                disabled={submitting}
              >
                Server path
              </button>
            </div>
          </div>

          {mode === 'upload' ? (
            <div className="space-y-1.5">
              <DropZone onFile={setFile} disabled={submitting} />
              {file && (
                <p className="text-xs text-muted-foreground">
                  Selected: <span className="font-medium">{file.name}</span>{' '}
                  ({(file.size / 1024 / 1024).toFixed(1)} MiB)
                  {tooLarge && <span className="ml-1 text-destructive">File too large. Export a shorter date range.</span>}
                  {!file.size && <span className="ml-1 text-destructive">File is empty.</span>}
                </p>
              )}
            </div>
          ) : (
            <div className="space-y-1.5">
              <Label>Path to result.json inside the container</Label>
              <Input
                placeholder="result.json"
                value={serverPath}
                onChange={(e) => setServerPath(e.target.value)}
                disabled={submitting}
              />
              <p className="text-xs text-muted-foreground">
                Enter a file relative to the configured import folder (Compose: /state/stats-import).
              </p>
            </div>
          )}

          {limits && (
            <p className="text-xs text-muted-foreground">
              Both methods: up to {(limits.max_bytes / 1024 / 1024).toLocaleString(undefined, { maximumSignificantDigits: 4 })} MiB
              {' '}and {limits.max_messages.toLocaleString()} messages per export.
            </p>
          )}
          {upload && (
            <div className="space-y-1" role="status">
              <div className="flex justify-between text-xs text-muted-foreground">
                <span>{upload.direct ? 'LAN' : 'Web'}: uploading part {upload.part} of {upload.parts}{upload.attempt > 1 && ' (retrying)'}</span>
                <span>{uploadPct}% confirmed</span>
              </div>
              <div className="h-2 w-full rounded-full bg-muted overflow-hidden">
                <div
                  className="h-full rounded-full bg-primary transition-all duration-200"
                  style={{ width: `${uploadPct}%` }}
                />
              </div>
            </div>
          )}

          {job && (!error || submitting) && <StatusCard status={job} />}
          {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
          <div className="flex gap-2">
            {!limits && error ? (
              <Button onClick={retryLimits}>Retry</Button>
            ) : (
              <Button
                onClick={() => { if (selected) void submit(Number(chatId), selected) }}
                disabled={!canSubmit}
                className="w-full sm:w-auto"
              >
                {!limits ? 'Checking limits...' : upload ? 'Uploading...' : submitting && !job ? 'Connecting...' : submitting ? 'Importing...' : 'Start import'}
              </Button>
            )}
            {upload && upload.part < upload.parts && (
              <Button variant="outline" onClick={cancel}>Cancel upload</Button>
            )}
            {error && job?.status === 'running' && (
              <Button variant="outline" onClick={() => void submit(Number(chatId), job)}>Check status</Button>
            )}
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="px-4 py-3">
          <CardTitle className="text-base">How to export chat history</CardTitle>
        </CardHeader>
        <CardContent className="space-y-2 text-sm text-muted-foreground">
          <ol className="list-decimal list-inside space-y-1">
            <li>Open Telegram Desktop</li>
            <li>Go to the group chat you want to import</li>
            <li>Click the three-dot menu - Export chat history</li>
            <li>Uncheck all media, select <strong>Machine-readable JSON</strong></li>
            <li>Click Export and wait for it to finish</li>
            <li>Upload the <code className="text-foreground bg-muted px-1 rounded">result.json</code> above</li>
          </ol>
          <p className="pt-1">
            Files are uploaded in parts. If the connection drops, the current part retries automatically.
          </p>
          <p>
            Messages are saved in batches after validation. If interrupted, upload the same file again to finish without duplicates.
          </p>
        </CardContent>
      </Card>
      </div>
    </PageContainer>
  )
}
