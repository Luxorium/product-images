# Connect Shopify

Choose **Connect Shopify**. Enter `your-shop`, `your-shop.myshopify.com`, or `https://admin.shopify.com/store/your-shop`. Check the domain against **Settings → Domains**. Use your original Shopify address.

![Shopify connection dialog](shopify.png)

## Published products

Use the [Storefront API](https://shopify.dev/docs/api/storefront/2026-10#tokenless-access) without signing in. For practice choose **Use Shopify’s demo store** and **Connect & sync**.

Visibility depends on sales channels and store settings. Drafts can be absent. **Manage store → Connect to this published catalog at startup** remembers only the domain for reconnecting.

## Admin catalog

1. Install a Shopify app you control with `read_products`. No write permissions are required.
2. Obtain an [Admin API access token](https://shopify.dev/docs/apps/build/authentication-authorization/access-tokens) for this store. Eligible server-side apps can request [24-hour tokens](https://shopify.dev/docs/apps/build/authentication-authorization/access-tokens/client-credentials-grant).
3. Choose **Admin catalog**, enter the store and token, then **Connect & sync**. Never paste passwords, client secrets or Storefront tokens. Keep credentials out of chat, screenshots and source files.

Admin access lasts one session. After expiry, choose **Manage store → Renew Admin access**. Luxor switches tokens after a successful sync. If verification fails or you cancel, your previous session and refresh schedule stay in place. Reconnect after restarting.

## Sync and changes

Luxor checks products and media every 15 minutes while open. Change the interval, disable it or choose **Sync now**. Allow space for full-size photos. Unchanged files are reused. If a cached file changes or loses its checksum, Luxor downloads a separate copy. Sync stops at Shopify’s [25,000-product limit](https://shopify.dev/docs/api/usage/limits).

**Manage store** shows the last sync, products without photos and changes since the first complete sync or **Mark changes as seen**. Selections persist for unchanged files. **New or changed** finds additions, replacements and moves. Removed placements are counted separately. Published and Admin histories store hashed IDs, checksums and positions separately.

An interrupted refresh keeps the previous catalog. Stopping the first sync may leave a partial catalog. **Sync now** rechecks it. Temporary failures retry automatically during a sync. Check **Unavailable** for missing or unreadable uploads before clearing changes.

**Meets standard** covers measurable properties of the downloaded file. **Needs processing** lists differences. **Check manually** covers unavailable or ambiguous images. The eye opens details. The download button saves a JSON audit.

**All positions** filters first photos, other images and shared photos. Counts refer to listing placements.

**Process shared images once** groups identical files across media IDs. Catalog’s **Shared photos** uses shared IDs. Review’s **Shared** shows grouped results. **Listings** finds associated products. One decision covers all selected placements.

Export compares all approvals with the last sync. It warns about changed, absent or unverified listings. **Export saved copies** keeps the batch’s IDs, handles, positions and hashes in `approved.json`. Check live positions before publishing.

Switching to local photos ends the session and clears selections after confirmation. An enabled startup connection stays enabled. **Disconnect** also forgets this store’s startup connection. The cache stays on disk so batches can reopen. Luxor leaves Shopify unchanged.

## Terminal

`product-images shopify mock.shop --limit 3` reads all pages, then checks three images. Use `--catalog-only` for metadata or `--preset shop.json` for custom standards. JSON audit records contain private paths and IDs.

Pipe Admin tokens from a trusted secret manager into `--admin-token-stdin`. Keep tokens off the command line.
