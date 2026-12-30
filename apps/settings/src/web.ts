// The Web section, apart from the widgets so it can be tested.

/** The setting for blocking adverts and trackers in Web and Web Lite, which
 * browser-host and weblited follow (crates/webfilter). */
export const BLOCK_ADS_KEY = "web.block_ads";

/** Whether the setting's value blocks them: only `false` doesn't. */
export function blocksAds(value: unknown): boolean {
  return value !== false;
}
