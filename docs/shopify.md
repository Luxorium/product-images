# Connect Shopify

Choose **Connect Shopify**. Paste `https://admin.shopify.com/store/your-shop/products/123`, enter `your-shop.myshopify.com`, or type `your-shop`. Check the displayed domain against **Settings → Domains**. Use the original Shopify address. Custom domains are unsupported.

![Shopify connection dialog](shopify.png)

## Published products

Use the [Storefront API](https://shopify.dev/docs/api/storefront/2026-10#tokenless-access) without signing in. For practice choose **Use Shopify’s demo store** and **Connect & sync**.

Visibility depends on sales channels and store settings. Drafts can be absent. For automatic startup sync, enable **Connect to this published catalog at startup** in **Manage store**. This saves only the public domain for reconnecting.

## Admin catalog

1. Install a Shopify app you control with `read_products`. No write permissions are required.
2. Obtain an [Admin API access token](https://shopify.dev/docs/apps/build/authentication-authorization/access-tokens) for this store. Eligible server-side apps can request [24-hour tokens](https://shopify.dev/docs/apps/build/authentication-authorization/access-tokens/client-credentials-grant).
3. Choose **Admin catalog**, enter the store and token, then **Connect & sync**. Never paste passwords, client secrets or Storefront tokens. Keep credentials out of chat, screenshots and source files.

Admin access lasts one session. After expiry, choose **Manage store → Renew Admin access**. Verify a new token while keeping the catalog open. Reconnect after restarting.

## Sync and changes

Luxor queries products and media every 15 minutes while open by default. Change the interval or disable it. **Sync now** refreshes immediately. Allow space for full-size photos from Shopify’s CDN. Luxor reuses unchanged files. At Shopify’s [25,000-product pagination limit](https://shopify.dev/docs/api/usage/limits) a full comparison is unavailable.

**Manage store** shows the last completed sync, products without photos and changes since the first complete sync or **Mark changes as seen**. Refreshes preserve these changes and selections with unchanged files. **New or changed** finds additions, replacements and moves. Removed placements are counted separately. Comparison files contain hashed IDs, image checksums and positions. Published and Admin views have separate histories.

An interrupted refresh keeps the previous catalog. Temporary network failures retry during sync and again at the next scheduled refresh. After a manual stop, select **Sync now** to resume. Check **Unavailable** for missing or unreadable uploads before clearing changes.

**Meets standard** covers measurable properties of the downloaded file. **Needs processing** lists differences. **Check manually** covers unavailable or ambiguous images. The eye opens details. The download button saves a JSON audit.

**All positions** filters first photos, other images and shared photos. Counts refer to listing placements.

**Process shared images once** groups byte-identical uploads, even across media IDs. Turn it off for separate results. The catalog’s **Shared photos** filter uses the same media ID across products. In Review, **Shared** shows grouped results. Open a result and choose **Listings** to search all associated products. One decision covers every selected placement. `approved.json` includes product and media IDs, handles and positions. Check current positions before publishing.

**Disconnect** ends the session and forgets this store’s startup connection. Cached photos stay on disk so batches can reopen. Luxor makes no changes to Shopify.

## Terminal

`product-images shopify mock.shop --limit 3` reads all pages, then checks three images. Use `--catalog-only` for metadata or `--preset shop.json` for custom standards. JSON audit records contain private paths and IDs.

Pipe Admin tokens from a trusted secret manager into `--admin-token-stdin`. Keep tokens off the command line.
