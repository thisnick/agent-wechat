# Synthetic send-image fixtures

## Large JPEGs

The Zstandard files contain baseline and progressive JPEGs generated with Pillow,
with no camera metadata or personal content. Both are 6,128 × 8,160 RGB images:
blue `(32, 128, 224)` with a red `(224, 64, 32)` lower-right quadrant. They exercise
50-megapixel decoding without storing a large fixture in Git. The grayscale
baseline fixture has the same dimensions and uniform luminance 128.

To regenerate, create an RGB image of that size, draw the quadrant starting at
`(3064, 4080)`, save JPEG with `quality=85`, `optimize=True`, and respectively
`progressive=False` / `True`, then compress each JPEG with `zstd -19`.

## Palette PNGs

`palette-banner.png` (822 × 109, 8-bit indexed color type 3 with `PLTE`, 17,226 B)
and `palette-alpha.png` (128 × 128, 8-bit indexed color type 3 with `PLTE` and
`tRNS`, 690 B) are synthetic PNGs generated externally with Pillow (`optimize=True`),
with no camera metadata or personal content. `palette-banner.png` exercises a small
indexed PNG whose quality-60 JPEG (~28.5 KB) is larger than the source PNG while a
24-bit RGB re-encode (~44 KB) is much larger than the JPEG. `palette-alpha.png`
exercises an indexed PNG with alpha transparency (`tRNS`).
