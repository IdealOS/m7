// The Display section's settings that need more than `value === true`, apart from
// the widgets so they can be tested. The compositor follows the same documents.

/** Whether window title bars are candy canes (red and white stripes). Off with no
 * document. */
export const CANDY_CANE_KEY = "appearance.candy_cane_title_bars";

/** Whether app windows cast a soft shadow. */
export const WINDOW_SHADOWS_KEY = "display.window_shadows";

/**
 * Whether window shadows are on, as the compositor reads the setting: on with no
 * document (the default), otherwise only for the value `true`.
 */
export function shadowsOn(doc: { data: { value?: unknown } } | undefined): boolean {
  return doc === undefined || doc.data.value === true;
}
