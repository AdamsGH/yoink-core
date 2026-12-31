// The last segment stays editable until Enter or a comma. Save includes it too.
export function aliasTags(value: string): string[] {
  return [...new Set(value.split(',').map(tag => tag.trim().toLowerCase()).filter(Boolean))]
}
