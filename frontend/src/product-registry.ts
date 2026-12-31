import type { ProductManifest } from './types/product'

import { coreProduct }   from '@core-root/manifest.tsx'
import { dlProduct }     from '@dl-root/manifest.tsx'
import { statsProduct }  from '@stats-root/manifest.tsx'
import { insightProduct } from '@insight-root/manifest.tsx'
import { inboxProduct } from '@inbox-root/manifest.tsx'

export const products: ProductManifest[] = [
  coreProduct,
  dlProduct,
  statsProduct,
  insightProduct,
  inboxProduct,
]
