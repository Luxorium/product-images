# Choose an export background

In Catalog, select photos and choose **Process selected**. The background here applies to this batch. To change the default and the catalog checks, use **Image standards** instead.

- **Transparent** keeps the alpha channel in PNG or lossless WebP. The checkerboard represents transparency.
- **White** and **Black** place the product on pure white or black.
- **Custom** uses a color picker, swatches or a six-digit hex value such as `#2758A4`. Luxor remembers the last five custom colors locally.

Use the arrows below the preview to try other photos. **Sample layout** uses an illustration. Choose **Preview photo** to run your model on one photo first. This may download weights. The preview is a scaled layout estimate. Check the full export in Review. External adapters run only in a batch.

**JPEG** needs a solid color. Selecting it with a transparent background selects white. Choosing transparency again switches to PNG. JPEG compression can change exact color values. Choose PNG or WebP for exact fills.

Luxor keeps the native cutout separate and blends soft edges onto the chosen background after resizing. **Keep background** preserves the original photo; the chosen color then fills padding and any transparent areas.

## Change a finished result

Open a result and choose **Background** to make another version of that photo. For several, filter the review gallery and choose **Reuse cutouts**. This starts with the saved layout and latest corrected masks. Choose **My standards** to switch to your current default layout. The new batch starts with fresh decisions.

**View only** in the comparison window changes the inspection surface. It has no effect on exported files. A solid export already contains its background. Use **Edit mask** to inspect the cutout itself.

Opaque photos can hide edges or have JPEG artifacts. Luxor can check format and dimensions but asks you to confirm ambiguous product boundaries.
