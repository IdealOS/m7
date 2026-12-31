/** The web or email address that `to` is, if it's one. */
export function webAddress(to: string): string | null {
  if (/^(https?|mailto):/i.test(to)) return to;
  if (/^www\./i.test(to)) return `https://${to}`;
  return /^[^\s:/@]+@[^\s:/@]+\.[^\s:/@]+$/.test(to) ? `mailto:${to}` : null;
}
