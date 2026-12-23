# Lyot identity

Open the [offline kit](index.html) to compare backgrounds, inspect spacing and choose files. The [export inventory](exports.json) lists dimensions and SHA-256 checksums for all 29 assets.

| Use | Light background | Dark background |
|---|---|---|
| Header, document or slide | [Logo SVG](logo.svg) | [Reverse logo SVG](logo.reverse.svg) |
| Standalone identifier | [Mark SVG](mark.svg) | [Reverse mark SVG](mark.reverse.svg) |
| Transparent logo, 864 × 288 | [Logo PNG](png/logo-864.png) | [Reverse logo PNG](png/logo.reverse-864.png) |
| Browser tab | [16 px](png/mark-16.png) · [32 px](png/mark-32.png) | [16 px](png/mark.reverse-16.png) · [32 px](png/mark.reverse-32.png) |
| Compact navigation | [20 px](png/mark-20.png) · [24 px](png/mark-24.png) | [20 px](png/mark.reverse-20.png) · [24 px](png/mark.reverse-24.png) |
| Large icon | [180 px](png/mark-180.png) · [512 px](png/mark-512.png) | [180 px](png/mark.reverse-180.png) · [512 px](png/mark.reverse-512.png) |
| Single-ink vector | Black [logo](mono/logo.black.svg) · [mark](mono/mark.black.svg) | White [logo](mono/logo.white.svg) · [mark](mono/mark.white.svg) |
| Single-ink transparent raster | Black [logo](mono/logo.black-864.png) · [mark](mono/mark.black-512.png) | White [logo](mono/logo.white-864.png) · [mark](mono/mark.white-512.png) |

For a circular profile crop, use the [800 px avatar](png/avatar-800.png). The forest backing preserves the L and its circle of light. Check the final crop before changing an account.

## Size and spacing

The mint L curves around a single circle of light. It echoes how a tunable filter selects a narrow band of light, just as an agent selects fields for a task. Keep the curve, the cream circle and the forest plate together. On dark backgrounds use the reverse artwork with its mint rim and cream lettering. The rim separates the forest plate from the dark canvas, where the two greens alone measure only 1.33 to 1.

- Leave at least one quarter of the mark height clear on all sides. At 108 × 36 px, the full logo needs 9 px of space around it. The files have tight bounds, so add that space in the layout.
- Below 84 px of available logo width, switch to the standalone mark. Reserve 16 px for tiny tabs and prefer at least 24 px in navigation. Keep the proportions fixed.
- Use the logo alone for a home link. When the name is already next to the mark, set the image alt text to empty.

These examples use paths relative to this directory. Choose the variant for the actual background.

```html
<a href="/" style="display:inline-block;padding:9px;background:#f7f8f0">
  <img src="logo.svg" width="108" height="36" alt="Lyot" style="display:block">
</a>
<a href="/" style="display:inline-flex;align-items:center;gap:8px;padding:6px;background:#0a231e;color:#fffbea">
  <img src="mark.reverse.svg" width="24" height="24" alt="">Lyot
</a>
```

## One ink and print

For black ink on light stock, place the [logo PDF](mono/logo.black.pdf) or [mark PDF](mono/mark.black.pdf). Both are scalable grayscale vectors with outlined letters where applicable. The page boxes are 324 × 108 pt and 144 × 144 pt. Set clear space in the layout and check the final size on the intended stock.

The black and white SVGs have one editable fill. The L and the circle are transparent cutouts in the plate, so the background shows through. Preserve the compound path and its even-odd fill rule. A white SVG can disappear on a white preview canvas. Check it against a solid dark field. For opaque white ink on dark stock, ask the printer to map the white artwork to the press spot color and proof the result.

## Color and typography

Keep the left edge of a token comparison fixed and use the L’s angled tip at the changing end. Use text alongside color to identify omitted fields and failed checks.

Use [type.css](type.css) for local Instrument Sans and a monospace font for commands. [Tokens](tokens.json) and [scoped CSS](theme.css) define light and dark roles for the exhibit. Apply `class="lyot" data-theme="light"` or `dark` to a container. The kit does not override site or console styles.

[Contrast measurements](contrast.json) cover 50 solid interface pairs. Text uses a minimum ratio of 4.5 to 1 and controls and focus use 3 to 1. Separately, the mint L and cream circle measure 9.40 and 11.95 to 1 against forest. These solid color values exclude antialiasing, images and browser overrides.

## Source and verification

The [original mark](sources/original/mark.svg) matches the site, dashboard and team console. The [custom lettering](sources/original/lettering.svg) repeats the mark’s curved L and its angled tip. A 9 px gap follows the 36 px mark. Use Instrument Sans for surrounding type. The logo files need no installed fonts. Copy the two logo SVGs and the mark to `site/brand/`. Copy the mark to `team-web/` and `web/public/`. See the [source inventory](sources/inventory.json) and [font license](fonts/OFL.txt). The mark and lettering are original designs for the Lyot rebrand. The identity and derived variants are for review. No independent trademark clearance is implied.

From the kit root, run the read-only check with Node 26. It verifies the recorded source hashes, file set, dimensions and export checksums.

```sh
node brand/sources/exports.mjs
```

To rebuild the additional reverse PNGs and single-ink files, use a source checkout with the locked web dependencies, Playwright Chromium and Ghostscript installed. The following command also updates the export inventory. Compare the new artwork against the originals before accepting changed checksums. Renderer versions can affect file bytes.

```sh
node brand/sources/exports.mjs --write
```

To rebuild the SVGs from the original drawings, use Python 3 with its standard library. Run `python3 brand/sources/lockup.py`, followed by `node brand/sources/render.mjs` for the original PNGs. Finally, rebuild the additional exports. Use a scratch checkout and compare the results before you replace any file.
