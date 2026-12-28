# Connect Shopify

Choose **Connect Shopify**. Enter your store’s original `your-shop.myshopify.com` domain or the `your-shop` part. A custom storefront domain or a Shopify admin URL will not work.

![Shopify connection dialog](shopify.png)

## Published products

Start here to check images visible through the [Storefront API](https://shopify.dev/docs/api/storefront/2026-10#tokenless-access). This does not require a login. For a practice run use **Use Shopify’s demo store** and **Connect & sync**. It reads real network responses from [Shopify's fictional shop](https://shopify.dev/docs/storefronts/headless/mock-shop).

Product visibility varies by sales channel and store configuration. Drafts and other unpublished products may be absent. If Shopify denies public access or the catalog is incomplete, switch to Admin access.

## Admin catalog

1. Install a custom Shopify app you control with the `read_products` scope. Luxor needs no write permissions.
2. Obtain a current **Admin API access token** for that store through your authorized app. Follow Shopify’s [access token guide](https://shopify.dev/docs/apps/build/authentication-authorization/access-tokens). A server-side app belonging to your store's organization can exchange its own credentials for a [24-hour token](https://shopify.dev/docs/apps/build/authentication-authorization/access-tokens/client-credentials-grant).
3. Choose **Admin catalog**, enter your domain and token, then **Connect & sync**. Do not paste a password, client secret, or Storefront token. Keep tokens out of chat, issues, screenshots and source files.

The Admin token stays in memory for this session. Reconnect with a fresh token after expiry or restart. Luxor does not host an OAuth service.

## Sync and review

Sync uses read-only GraphQL queries for products and product media. Shopify serves the image bytes through its CDN. A sync checks the catalog again every 15 minutes while open by default. Adjust this interval or turn it off. **Sync now** refreshes immediately. Initial sync can download many full-size images; watch disk space. Existing copies are reused for unchanged revisions. Shopify's [pagination limits](https://shopify.dev/docs/api/usage/limits) apply.

**Meets standard** covers measurable properties of the downloaded file. Shopify may deliver an optimized format. **Needs processing** lists differences. **Check manually** covers unavailable or ambiguous images, including uncertain solid backgrounds. Select the eye icon on a photo to inspect details. The download button in the catalog header creates a local JSON audit.

Each product keeps its own gallery. If several selected listings share one photo, **Process shared images once** saves one result. See `listing` and `other_listings` in `approved.json` for all selected product and media IDs. Turn grouping off for separate results.

**Disconnect** ends the session. Cached photos remain on disk so saved batches can reopen. Publishing remains a separate action in Shopify.

## Terminal

`product-images shopify mock.shop --limit 3` checks three published images. Add `--catalog-only` for listing metadata without photo downloads. The command reads all catalog pages before applying a limit. Omit `--limit` for a complete audit. Supply `--preset shop.json` for your own standards. Each line of output is a JSON record. Treat audit files as private: they include local paths and product IDs.

For Admin access use `--admin-token-stdin` with a pipe from a trusted secret manager. Never put a token on the command line. Both modes use the same read-only connector as the desktop.
