# Luxor Product Images

**Free, MIT-licensed desktop software for managing Shopify product photos.** Check a whole catalog against your image standards, run background removal locally, and review each export beside the original. Also works with folders and individual images. No Luxor account or per-image fees.

[Download for Windows, macOS or Linux](https://github.com/Luxorium/product-images/releases/latest) · [Connect Shopify](docs/shopify.md) · [Models](docs/models.md) · [Review and correct](docs/review.md) · [CLI and source builds](docs/cli.md)

![Originals and normalized sample products in the scrollable review gallery](docs/gallery.png)

## First batch

1. **Open the app.** Extract the entire download. Keep the executable and runtime together. See [platform notes](docs/install.md).
2. **Try the sample catalog**, add your own photos, or choose **Connect Shopify**. Published products can sync by store domain. The Admin catalog requires `read_products`. Connections are read-only.
3. **Set image standards.** Defaults: trim transparent padding, preserve aspect ratio, fit the entire product group to a 1,700 px longest side, and center it on a transparent 2,000 × 2,000 PNG. Choose a different canvas, alignment, background, JPEG quality, WebP, or enlargement policy.
4. **Select needs processing** and choose **Process selected**. Pick **Transparent**, **White**, **Black** or **Custom** and preview the layout. The samples work offline. Opaque photos use BiRefNet Lite 512 by default (183 MiB from Hugging Face on first use). To test loading, open **Local models → Check & use**.
5. **Review** your results. Choose **Compare originals** and sort by **Check first** or **Most enlarged**. Use **New masks** to check every model cutout. Open a photo and press **Shift+A** to approve and advance or **Shift+F** to flag and advance. **Export approved** collects approved copies in a new folder.

![Desktop catalog with the sample import controls](docs/welcome.png)

**Need another background?** Open a result and choose **Background** for one photo, or **Reuse cutouts** for all results matching your filters. Both keep the original batch. [Preview, colors and file formats](docs/backgrounds.md)

## What stays local

Models estimate the foreground. Rust applies that mask to the oriented, full-resolution source, resizes with premultiplied alpha, and writes new files. Every batch has separate cutouts, normalized photos, settings, and a review log. In **Batches**, name a batch or reopen it later. **Reuse cutouts** applies another layout to your latest masks. **Run again** uses the batch inputs with the current model. Both respect your review filters and keep the old results.

**Check mask** flags possible clipping, distant pixels, soft masks, complex outlines and missing packaging on plain backgrounds. These checks leave the pixels untouched. Inspect glass, reflections, props and multi-item sets even when no warning appears. A separate warning appears by default when enlargement exceeds 10%. A bigger file cannot recover detail missing in the source.

Shopify sync and model downloads require network access. Built-in inference runs on your computer, with ONNX Runtime telemetry disabled. External adapters run with your permissions. Only open trusted models, adapters and batch folders.

## License

[MIT](LICENSE) for Luxor Product Images. See [third-party notices](docs/notices.md) for fonts, runtime, models and other components. No model weights or merchant data are included. This is an independent project, unaffiliated with Shopify.
