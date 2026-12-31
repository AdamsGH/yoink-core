import { apiClient } from '@core/lib/api-client'
import type { UserStats } from '@core/types/product'

/** Product manifests select the endpoint. Its UserStats differs from the admin response. */
export const meApi = {
  getStats: (statsEndpoint: string) =>
    apiClient.get<UserStats>(statsEndpoint),
}
