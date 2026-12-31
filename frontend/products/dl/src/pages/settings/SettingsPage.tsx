import { useCallback, useEffect, useState } from 'react'
import { isAxiosError } from 'axios'
import { useForm, Controller } from 'react-hook-form'
import { useTranslation } from 'react-i18next'
import { useGetIdentity } from '@refinedev/core'
import { Coffee, Ghost, Moon, ShieldCheck, Sun } from 'lucide-react'

import { dlSettingsApi } from '@dl/api/settings'
import { CODEC_OPTIONS, CONTAINER_OPTIONS, SPLIT_OPTIONS, settingsChanges, settingsEtag, settingsValues, type SettingsValues } from '@dl/api/settings-values'
import { cookiesApi } from '@dl/api/cookies'
import { userSettingsApi } from '@core/lib/api/user-settings'
import { cn } from '@core/lib/utils'
import { setLanguage, SUPPORTED_LANGUAGES, type SupportedLanguage } from '@core/lib/i18n'
import { PageContainer, SettingRow } from '@app'
import { ControlledSelect, ControlledSwitch } from '@core/components/form'
import type { User } from '@core/types/api'
import { Button, Card, CardContent, CardHeader, CardTitle, Input, Label, Select, SelectContent, SelectItem, SelectTrigger, SelectValue, Skeleton } from '@ui'
import { toast } from '@core/components/ui/toast'
import { useTelegram, type CatppuccinFlavor } from '@core/layout/TelegramProvider'

const THEME_OPTIONS: { value: CatppuccinFlavor; label: string; icon: React.ReactNode }[] = [
  { value: 'latte',     label: 'Latte',     icon: <Sun className="h-3.5 w-3.5" /> },
  { value: 'frappe',    label: 'Frappé',    icon: <Coffee className="h-3.5 w-3.5" /> },
  { value: 'macchiato', label: 'Macchiato', icon: <Moon className="h-3.5 w-3.5" /> },
  { value: 'mocha',     label: 'Mocha',     icon: <Ghost className="h-3.5 w-3.5" /> },
]

const QUALITY_OPTIONS = [
  { value: 'best',  label: 'Best' },
  { value: 'ask',   label: 'Ask' },
  { value: '2160',  label: '4K' },
  { value: '1440',  label: '1440p' },
  { value: '1080',  label: '1080p' },
  { value: '720',   label: '720p' },
  { value: '480',   label: '480p' },
  { value: '360',   label: '360p' },
]

const AUDIO_CODEC_OPTIONS = [
  { value: 'best', label: 'Best' },
  { value: 'opus', label: 'Opus' },
  { value: 'mp4a', label: 'AAC' },
  { value: 'mp3',  label: 'MP3' },
]

const KEYBOARD_OPTIONS = [
  { value: 'OFF',  label: 'Off' },
  { value: '1x3',  label: '1x3' },
  { value: '2x3',  label: '2x3' },
  { value: 'FULL', label: 'Full' },
]

const SUBS_LANG_OPTIONS = ['en', 'ru', 'de', 'fr', 'es', 'it', 'pt', 'ja', 'zh', 'ko']



// Compact section divider inside a card
function SectionLabel({ children }: { children: React.ReactNode }) {
  return (
    <p className="pt-3 pb-1 text-[11px] font-medium uppercase tracking-wide text-muted-foreground/70 first:pt-0">
      {children}
    </p>
  )
}

function SettingsSkeleton() {
  return (
    <div className="space-y-3">
      {[1, 2, 3].map((i) => (
        <Card key={i}>
          <CardHeader className="px-4 py-3"><Skeleton className="h-4 w-28" /></CardHeader>
          <CardContent className="px-4 pb-3 space-y-2">
            {[1, 2, 3].map((j) => (
              <div key={j} className="flex items-center justify-between py-2 border-b border-border last:border-0">
                <Skeleton className="h-4 w-32" />
                <Skeleton className="h-8 w-24" />
              </div>
            ))}
          </CardContent>
        </Card>
      ))}
    </div>
  )
}

export default function SettingsPage() {
  const [loading, setLoading] = useState(true)
  const [currentLang, setCurrentLang] = useState<SupportedLanguage>('en')
  const [langSaving, setLangSaving] = useState(false)
  const [snapshot, setSnapshot] = useState<{ values: SettingsValues; etag: string } | null>(null)
  const [conflict, setConflict] = useState(false)
  const [reloading, setReloading] = useState(false)
  const { t } = useTranslation()
  const { flavor, setFlavor } = useTelegram()
  const { data: identity, isLoading: identityLoading } = useGetIdentity<User>()
  const { handleSubmit, reset, watch, control, formState: { isSubmitting, isDirty } } = useForm<SettingsValues>({
    defaultValues: { quality: 'best', codec: 'avc1', container: 'mp4', audio_codec: 'best' },
  })

  const subsEnabled = watch('subs_enabled')
  const proxyEnabled = watch('proxy_enabled')

  const [hasPoolAccess, setHasPoolAccess] = useState(false)
  const [hasOAuthCookie, setHasOAuthCookie] = useState(false)

  const loadSettings = useCallback(async (signal?: AbortSignal) => {
    const res = await dlSettingsApi.getMine(signal)
    const values = settingsValues(res.data)
    const etag = settingsEtag(res.headers)
    setSnapshot({ values, etag })
    reset(values)
    setHasPoolAccess(res.data.has_pool_access === true)
    setConflict(false)
  }, [reset])

  useEffect(() => {
    if (identityLoading) return
    const controller = new AbortController()
    const { signal } = controller
    const dlPromise = loadSettings(signal)

    const oauthPromise = cookiesApi.listMine()
      .then((res) => {
        if (signal.aborted) return
        setHasOAuthCookie(res.data.some((c: any) => c.is_oauth && c.domain === 'youtube.com' && c.is_valid))
      })

    const corePromise = userSettingsApi
      .get()
      .then((res) => {
        if (signal.aborted) return
        const lang = res.data.language
        if (SUPPORTED_LANGUAGES.includes(lang as SupportedLanguage)) {
          setCurrentLang(lang as SupportedLanguage)
        }
      })

    Promise.allSettled([dlPromise, corePromise, oauthPromise]).then(() => {
      if (!signal.aborted) setLoading(false)
    })
    return () => controller.abort()
  }, [loadSettings, identityLoading, identity?.role])

  const reloadSettings = async () => {
    setReloading(true)
    try {
      await loadSettings()
    } catch {
      toast.error(t('settings.load_error'))
    } finally {
      setReloading(false)
    }
  }

  const onSubmit = async (values: SettingsValues) => {
    if (!snapshot || conflict || reloading) return
    try {
      const res = await dlSettingsApi.patchMine(settingsChanges(values, snapshot.values), snapshot.etag)
      const saved = settingsValues(res.data)
      setSnapshot({ values: saved, etag: settingsEtag(res.headers) })
      reset(saved)
      toast.success(t('settings.saved'))
    } catch (error) {
      if (isAxiosError(error) && error.response?.status === 409) {
        setConflict(true)
        toast.error(t('settings.conflict'))
      } else {
        toast.error(t('settings.save_error'))
      }
    }
  }

  const handleLangChange = async (lang: SupportedLanguage) => {
    if (lang === currentLang) return
    setLangSaving(true)
    try {
      await userSettingsApi.patch({ language: lang })
      setCurrentLang(lang)
      setLanguage(lang)
    } catch {
      toast.error(t('settings.save_error'))
    } finally {
      setLangSaving(false)
    }
  }

  if (loading) return <PageContainer><SettingsSkeleton /></PageContainer>

  if (!snapshot) return (
    <PageContainer>
      <p role="alert">{t('settings.load_error')}</p>
      <Button onClick={reloadSettings} disabled={reloading}>{t('settings.retry_load')}</Button>
    </PageContainer>
  )

  return (
    <PageContainer>
    <form onSubmit={handleSubmit(onSubmit)} className="space-y-3">

      {conflict && (
        <div role="alert" className="space-y-2">
          <p>{t('settings.conflict')}</p>
          <Button type="button" onClick={reloadSettings} disabled={reloading}>{t('settings.reload')}</Button>
        </div>
      )}

      <fieldset disabled={isSubmitting || reloading} className="space-y-3">

      {/* Video + Audio - merged */}
      <Card>
        <CardHeader className="px-4 py-3">
          <CardTitle className="text-base">{t('settings.video_quality')}</CardTitle>
        </CardHeader>
        <CardContent className="px-4 pb-2">
          <SettingRow label={t('settings.resolution_label')}>
            <ControlledSelect name="quality" options={QUALITY_OPTIONS} control={control} />
          </SettingRow>
          <SettingRow label={t('settings.codec_label')}>
            <ControlledSelect name="codec" options={CODEC_OPTIONS} control={control} />
          </SettingRow>
          <SettingRow label={t('settings.container_label')}>
            <ControlledSelect name="container" options={CONTAINER_OPTIONS} control={control} />
          </SettingRow>
          <SectionLabel>{t('settings.audio', { defaultValue: 'Audio' })}</SectionLabel>
          <SettingRow label={t('settings.audio_codec_label', { defaultValue: 'Codec' })} hint={t('settings.audio_codec_hint', { defaultValue: 'Used for audio-only downloads.' })}>
            <ControlledSelect name="audio_codec" options={AUDIO_CODEC_OPTIONS} control={control} />
          </SettingRow>
        </CardContent>
      </Card>

      {/* Delivery */}
      <Card>
        <CardHeader className="px-4 py-3">
          <CardTitle className="text-base">{t('settings.delivery')}</CardTitle>
        </CardHeader>
        <CardContent className="px-4 pb-2">
          <SettingRow label={t('settings.split_label')} hint={t('settings.split_hint')}>
            <ControlledSelect name="split_size" options={SPLIT_OPTIONS} control={control} onChangeTransform={(v) => Number(v)} />
          </SettingRow>
          <SettingRow label={t('settings.keyboard_label')} hint={t('settings.keyboard_hint')}>
            <ControlledSelect name="keyboard" options={KEYBOARD_OPTIONS} control={control} />
          </SettingRow>
          <SectionLabel>{t('settings.options', { defaultValue: 'Options' })}</SectionLabel>
          <div className="divide-y divide-border">
            <ControlledSwitch name="send_as_file" label={t('settings.send_as_file')} hint={t('settings.send_as_file_hint')} control={control} />
            <ControlledSwitch name="nsfw_blur" label={t('settings.nsfw_blur')} hint={t('settings.nsfw_blur_hint')} control={control} />
            <ControlledSwitch name="mediainfo" label={t('settings.mediainfo')} hint={t('settings.mediainfo_hint')} control={control} />
            <ControlledSwitch name="gallery_zip" label={t('settings.gallery_zip')} hint={t('settings.gallery_zip_hint')} control={control} />
          </div>
        </CardContent>
      </Card>

      {/* Cookies - only when relevant */}
      {(hasPoolAccess || hasOAuthCookie) && (
        <Card>
          <CardHeader className="px-4 py-3">
            <CardTitle className="flex items-center gap-2 text-base">
              <ShieldCheck className="h-4 w-4 text-muted-foreground" />
              {t('settings.cookies', { defaultValue: 'Cookies' })}
            </CardTitle>
          </CardHeader>
          <CardContent className="px-4 pb-2">
            <div className="divide-y divide-border">
              {hasPoolAccess && (
                <ControlledSwitch
                  name="use_pool_cookies"
                  label={t('settings.use_pool_cookies', { defaultValue: 'Use shared cookie pool' })}
                  hint={t('settings.use_pool_cookies_hint', { defaultValue: 'Include shared accounts in rotation alongside your personal cookies' })}
                  control={control}
                />
              )}
              {hasOAuthCookie && (
                <Controller
                  name="youtube_auth_mode"
                  control={control}
                  render={({ field }) => (
                    <SettingRow
                      label={t('settings.youtube_auth_mode', { defaultValue: 'YouTube auth' })}
                      hint={t('settings.youtube_auth_mode_hint', { defaultValue: 'OAuth uses your Google account via YouTube TV flow.' })}
                    >
                      <Select value={field.value ?? 'cookies'} onValueChange={field.onChange}>
                        <SelectTrigger className="h-8 text-xs w-36">
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value="cookies" className="text-xs">Netscape cookies</SelectItem>
                          <SelectItem value="oauth" className="text-xs">YouTube TV OAuth</SelectItem>
                        </SelectContent>
                      </Select>
                    </SettingRow>
                  )}
                />
              )}
            </div>
          </CardContent>
        </Card>
      )}

      {/* Subtitles */}
      <Card>
        <CardHeader className="px-4 py-3">
          <CardTitle className="text-base">{t('settings.subtitles')}</CardTitle>
        </CardHeader>
        <CardContent className="px-4 pb-2">
          <div className="divide-y divide-border">
            <ControlledSwitch name="subs_enabled" label={t('settings.subs_enabled')} hint={t('settings.subs_enabled_hint')} control={control} />
            {subsEnabled && (
              <>
                <SettingRow label={t('settings.subs_lang_label')}>
                  <ControlledSelect
                    name="subs_lang"
                    options={SUBS_LANG_OPTIONS.map((c) => ({ value: c, label: c }))}
                    control={control}
                    className="w-20"
                  />
                </SettingRow>
                <ControlledSwitch name="subs_auto" label={t('settings.subs_auto')} hint={t('settings.subs_auto_hint')} control={control} />
                <ControlledSwitch name="subs_always_ask" label={t('settings.subs_ask')} control={control} />
              </>
            )}
          </div>
        </CardContent>
      </Card>

      {/* Network */}
      <Card>
        <CardHeader className="px-4 py-3">
          <CardTitle className="text-base">{t('settings.network')}</CardTitle>
        </CardHeader>
        <CardContent className="px-4 pb-2">
          <div className="divide-y divide-border">
            <ControlledSwitch name="proxy_enabled" label={t('settings.use_proxy')} hint={t('settings.use_proxy_hint')} control={control} />
          </div>
          {proxyEnabled && (
            <div className="pt-2 pb-2 space-y-1.5">
              <Label htmlFor="proxy_url" className="text-xs text-muted-foreground">Proxy URL</Label>
              <Controller
                name="proxy_url"
                control={control}
                render={({ field }) => (
                  <Input
                    id="proxy_url"
                    className="h-8 text-xs font-mono"
                    placeholder="http://user:pass@host:port"
                    value={field.value ?? ''}
                    onChange={(e) => field.onChange(e.target.value || null)}
                  />
                )}
              />
            </div>
          )}
        </CardContent>
      </Card>

      {/* Interface */}
      <Card>
        <CardHeader className="px-4 py-3">
          <CardTitle className="text-base">{t('settings.interface')}</CardTitle>
        </CardHeader>
        <CardContent className="px-4 pb-3">
          <div className="divide-y divide-border">
            <SettingRow label={t('settings.language_label')}>
              <Select
                value={currentLang}
                onValueChange={(v) => handleLangChange(v as SupportedLanguage)}
                disabled={langSaving}
              >
                <SelectTrigger className="h-8 text-xs w-28">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {SUPPORTED_LANGUAGES.map((lang) => (
                    <SelectItem key={lang} value={lang} className="text-xs">
                      {lang === 'en' ? 'English' : 'Русский'}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </SettingRow>
          </div>

          <SectionLabel>{t('settings.theme_label')}</SectionLabel>
          <div className="grid grid-cols-4 gap-1.5 pb-1">
            {THEME_OPTIONS.map((th) => (
              <button
                key={th.value}
                type="button"
                onClick={() => setFlavor(th.value)}
                className={cn(
                  'flex flex-col items-center gap-1 rounded-lg border px-1 py-2 text-[11px] font-medium transition-all',
                  flavor === th.value
                    ? 'border-primary bg-primary/10 text-primary'
                    : 'border-border bg-muted/30 text-muted-foreground hover:border-primary/50 hover:text-foreground'
                )}
              >
                {th.icon}
                {th.label}
              </button>
            ))}
          </div>
        </CardContent>
      </Card>

      <div className={cn(
        'pb-4 transition-opacity',
        isDirty ? 'opacity-100' : 'pointer-events-none opacity-0',
      )}>
        <Button type="submit" disabled={isSubmitting || !isDirty || conflict || reloading} className="w-full">
          {isSubmitting ? t('common.loading') : t('common.save')}
        </Button>
      </div>
      </fieldset>
    </form>
    </PageContainer>
  )
}
