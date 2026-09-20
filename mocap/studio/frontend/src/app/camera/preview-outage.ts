/* Preview error-reporting policy.
 *
 * Extracted so the rule is testable without mounting the camera page: the bug
 * it encodes was invisible in every frame-count metric and only showed up as a
 * banner flashing over a perfectly good canvas.
 *
 * Measured on the live fleet at 720p/10 fps: delivery gaps ranged 68-178 ms
 * against a 100 ms cadence, and the node discards ~50% of captured frames by
 * design (the FREX trigger matcher selects the correctly-phased one). So an
 * occasional failed fetch is NORMAL, not an error worth showing.
 */

/** How long delivery must stay broken before the UI calls it an outage. */
export const OUTAGE_GRACE_MS = 1500;

/**
 * Should a failed frame fetch be surfaced to the user?
 *
 * @param lastSuccessAt timestamp of the last good frame, or null if none yet
 * @param now current timestamp, same clock as lastSuccessAt
 */
export function shouldReportOutage(
  lastSuccessAt: number | null,
  now: number,
): boolean {
  /* Never seen a frame: the caller is still starting up, and an error here
   * would fire before the first frame could possibly arrive. The page tracks
   * this as 0 rather than null, so treat both as "no frame yet" - otherwise a
   * falsy 0 silently means "1970" and every startup miss is an outage. */
  if (!lastSuccessAt) return false;
  return now - lastSuccessAt > OUTAGE_GRACE_MS;
}
