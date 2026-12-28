# Luxor Product Images

**Free, MIT-licensed desktop software for managing Shopify product photos.** Check a whole catalog against your image standards, run background removal locally, and review each export beside the original. Also works with folders and individual images. No Luxor account or per-image fees.

[Download for Windows, macOS or Linux](https://github.com/Luxorium/product-images/releases/latest) · [Connect Shopify](docs/shopify.md) · [Models](docs/models.md) · [Review and correct](docs/review.md) · [CLI and source builds](docs/cli.md)

![Side-by-side review of a sample perfume bottle](docs/review.png)

## First batch

1. **Open the app.** Extract the entire download. Keep the executable and runtime together. See [platform notes](docs/install.md).
2. **Try the sample catalog**, add your own photos, or choose **Connect Shopify**. Published products can sync by store domain. The Admin catalog requires `read_products`. Connections are read-only.
3. **Set image standards.** Defaults: trim transparent padding, preserve aspect ratio, fit the entire product group to a 1,700 px longest side, and center it on a transparent 2,000 × 2,000 PNG. Choose a different canvas, alignment, background, JPEG quality, WebP, or enlargement policy.
4. **Select needs processing** and start a batch. Existing cutouts can skip inference. For opaque photos, the desktop downloads BiRefNet Lite 512 (183 MiB) from Hugging Face on first use. To check it ahead of time, open **Local models → Check & use**.
5. **Review** your results. Open **New masks** to check every model cutout. Scroll through the gallery or open a photo and press **Shift+A** to approve and advance, **Shift+F** to flag and advance. **Export approved** collects your approved copies in a new folder.

![Desktop catalog with the sample import controls](docs/welcome.png)

## What stays local

Models estimate the foreground. Rust applies that mask to the oriented, full-resolution source, resizes with premultiplied alpha, and writes new files. Every batch has separate cutouts, normalized photos, settings, and a review log. In **Batches**, name a batch or reopen it later. **Reuse cutouts** applies another layout to your latest masks. **Run again** uses the batch inputs with the current model. Both respect your review filters and keep the old results.

**Check mask** flags possible clipping, distant pixels, unusually soft masks and complex outlines. These checks leave every pixel intact. They can miss occlusions, reflections and incorrectly selected props. Inspect transparent glass and multi-item sets. A separate warning appears by default when enlargement exceeds 10%. A bigger file cannot recover detail missing in the source.

Shopify sync and model downloads require network access. Built-in inference sends no photos to a cloud service. External adapters run with your permissions. Only open trusted models, adapters and batch folders.

## License

[MIT](LICENSE) for Luxor Product Images. See [third-party notices](docs/notices.md) for fonts, runtime, models and other components. No model weights or merchant data are included. This is an independent project, unaffiliated with Shopify.
