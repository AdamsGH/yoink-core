import { apiClient } from '@core/lib/api-client'
import type {
  StatsGroup,
  StatsOverview,
  TopUser,
  HourActivity,
  DayActivity,
  MessageType,
  WordCount,
  MonthActivity,
  MentionStat,
  AvgMessageLength,
  ResponseTimeData,
  MediaTrend,
  Member,
  UserStats,
} from '@stats/types'



export interface TopReactionGiver {
  user_id: number
  username: string | null
  display_name: string | null
  has_photo?: boolean
  count: number
  reaction_count?: number
}

export interface TopEmoji {
  emoji?: string
  count: number
  reaction_type?: string
  reaction_key?: string
}

export interface TopReactions {
  top_givers: TopReactionGiver[]
  top_emoji: TopEmoji[]
}

export type StatsParams = Record<string, number | string | undefined>

export const statsApi = {
  getOverview: (params: StatsParams, signal?: AbortSignal) =>
    apiClient.get<StatsOverview>('/stats/overview', { params, signal }),

  getGroups: (signal?: AbortSignal) =>
    apiClient.get<StatsGroup[]>('/stats/groups', { signal }),

  getTopUsers: (params: StatsParams & { limit?: number }, signal?: AbortSignal) =>
    apiClient.get<TopUser[]>('/stats/top-users', { params, signal }),

  getActivityByHour: (params: StatsParams, signal?: AbortSignal) =>
    apiClient.get<HourActivity[]>('/stats/activity-by-hour', { params, signal }),

  getActivityByDay: (params: StatsParams, signal?: AbortSignal) =>
    apiClient.get<DayActivity[]>('/stats/activity-by-day', { params, signal }),

  getActivityByMonth: (params: StatsParams, signal?: AbortSignal) =>
    apiClient.get<MonthActivity[]>('/stats/activity-by-month', { params, signal }),

  getDailyActivity: (params: StatsParams, signal?: AbortSignal) =>
    apiClient.get<unknown[]>('/stats/daily-activity', { params, signal }),

  getMessageTypes: (params: StatsParams, signal?: AbortSignal) =>
    apiClient.get<MessageType[]>('/stats/message-types', { params, signal }),

  getWords: (params: StatsParams & { limit?: number }, signal?: AbortSignal) =>
    apiClient.get<WordCount[]>('/stats/words', { params, signal }),

  getMentions: (params: StatsParams & { limit?: number }, signal?: AbortSignal) =>
    apiClient.get<MentionStat[]>('/stats/mention-stats', { params, signal }),

  getMemberEvents: (params: StatsParams, signal?: AbortSignal) =>
    apiClient.get<unknown[]>('/stats/member-events', { params, signal }),

  getAvgMessageLength: (params: StatsParams & { limit?: number }, signal?: AbortSignal) =>
    apiClient.get<AvgMessageLength[]>('/stats/avg-message-length', { params, signal }),

  getResponseTime: (params: StatsParams & { limit?: number }, signal?: AbortSignal) =>
    apiClient.get<ResponseTimeData>('/stats/response-time', { params, signal }),

  getMediaTrend: (params: StatsParams, signal?: AbortSignal) =>
    apiClient.get<MediaTrend[]>('/stats/media-trend', { params, signal }),

  getTopReactions: (params: StatsParams & { limit?: number }, signal?: AbortSignal) =>
    apiClient.get<TopReactions>('/stats/top-reactions', { params, signal }),

  getMembers: (params: { chat_id: number | Record<string, number> }, signal?: AbortSignal) =>
    apiClient.get<Member[]>('/stats/members', { params, signal }),

  syncMembers: (chatId: number) =>
    apiClient.post<Member[]>('/stats/members/sync', null, { params: { chat_id: chatId } }),

  getChatAdmins: (chatId: number) =>
    apiClient.get<Array<{ user_id: number; status: string }>>('/stats/chat-admins', {
      params: { chat_id: chatId },
    }),

  getUserStats: (chatId: number, userId: number) =>
    apiClient.get<UserStats>('/stats/user-stats', { params: { chat_id: chatId, user_id: userId } }),
}

// The native store has one connection. Limit fan-out and stop scheduling
// chart requests when the user leaves Stats or changes the period.
export async function loadPeriod(chatId: number, days: number, admin: boolean, signal: AbortSignal) {
  const p: StatsParams = { chat_id: chatId }
  if (days > 0) p.days = days
  const [users, hour, day] = await Promise.all([
    statsApi.getTopUsers({ ...p, limit: 10 }, signal),
    statsApi.getActivityByHour(p, signal),
    statsApi.getActivityByDay(p, signal),
  ])
  signal.throwIfAborted()
  const [types, words, month] = await Promise.all([
    statsApi.getMessageTypes(p, signal),
    statsApi.getWords({ ...p, limit: 20 }, signal),
    statsApi.getActivityByMonth(p, signal),
  ])
  signal.throwIfAborted()
  const [mentions, daily, events] = await Promise.all([
    statsApi.getMentions({ ...p, limit: 15 }, signal),
    statsApi.getDailyActivity(p, signal),
    statsApi.getMemberEvents(p, signal),
  ])
  signal.throwIfAborted()
  const [length, response, media] = await Promise.all([
    statsApi.getAvgMessageLength({ ...p, limit: 10 }, signal),
    statsApi.getResponseTime({ ...p, limit: 10 }, signal),
    statsApi.getMediaTrend(p, signal),
  ])
  signal.throwIfAborted()
  const reactions = admin ? await statsApi.getTopReactions({ ...p, limit: 10 }, signal).catch(() => null) : null
  return {
    charts: {
      topUsers: users.data, byHour: hour.data, byDay: day.data, types: types.data,
      words: words.data, byMonth: month.data, mentions: mentions.data, avgLength: length.data,
      responseTime: response.data, mediaTrend: media.data, topReactions: reactions?.data ?? null,
    },
    daily: daily.data, memberEvents: events.data,
  }
}
