/* Which blueprint a recording should load.
 *
 * `source` is parsed from the filename, so it is NOT a closed set: a labelled
 * capture yields "preview-slotfix" and an unlabelled one the bare stem.
 * Requesting a blueprint that was never generated 404s and leaves the viewer
 * on its auto-layout, which is the bug the blueprint exists to fix - so an
 * unknown source falls back to a file that does exist.
 *
 * Extracted from the page so the check can import the shipped code. */
const BLUEPRINTS = new Set(["preview", "intrinsic", "extrinsic", "tracking"]);

export function blueprintFor(source: string): string {
  const base = source.split("-")[0];
  return BLUEPRINTS.has(base) ? base : "preview";
}
