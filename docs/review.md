# Review and correct a batch

Each photo starts **To review**. The gallery scrolls through the results in input order. Search by filename, Shopify product, handle or ID. A grouped result can match any of its listings.

In Catalog, click a photo and Shift-click another to select a range. This skips hidden and unavailable photos. Filters keep earlier selections. The batch confirmation counts hidden selections; **Deselect hidden photos** limits processing to visible matches. The circular arrow beside **Add images** rechecks local files. Replaced and missing files lose their selection. To compare again, restore the original file and choose **Retry preview**.

## Choose what to inspect first

- **Failed**: open a card to read the reason. Restore missing files before using **Resume / retry**. For a different model, enlargement policy or source, start another batch.
- **Check mask**: the crop may include a speck, clipped object or reflection. Check the gap between a bottle and its box before removing anything. Separate pieces can belong together.
- **New masks**: inspect every model or adapter result here, including those with no warnings. Look for missing parts, hands, text and background props.
- **Enlarged**: compare native subject dimensions with the export. For example, a 700 px bottle in a 2000 px photograph needs over twice its original size to reach 1700 px. Look for a sharper original or select **Keep native size**.
- **Shared**: open a result and choose **Listings**. One decision applies to all its selected placements.

## Compare and edit

Open a card. Use **←** and **→** to move through the filtered results. Scroll over a detail to zoom and drag to pan. Check pale edges against **Dark**, then switch to **White** to look for dark fringes. Toggle **Show original** for more space.

In **Edit mask**, press **M** to cycle the cutout, red overlay and grayscale mask. Use **E** to erase or **R** to restore pixels from the original. Adjust the radius with **[** and **]**. **Space + drag** moves the view. **Remove piece** erases one isolated region. Even a faint connecting pixel can join two areas. Undo with **Ctrl/Cmd+Z**, redo with **Ctrl/Cmd+Shift+Z**.

For a box edge or a prop touching the product, choose **Outline** (**P**). Click at least three corners on the photo. Use **Backspace** to remove a point or **Esc** to clear the outline. **Erase inside** removes that area, **Restore inside** brings back original pixels and **Keep inside** removes everything outside the outline. Check every item in a set before using **Keep inside**. Each applied outline is one undo step.

**Save revision** writes new files and returns the photo to pending review. **Original mask** returns to the first saved cutout. Your source files stay unchanged.

## Decide and export

**A** approves; **F** flags. Repeat a key to undo that decision. Hold **Shift** with either key to advance to the next pending result.

For a group, use the checkboxes and Shift-click to select a range. Only pending, completed results are eligible. Confirm the count, warnings and listing coverage. Review recovered decisions individually.

**Export approved** verifies and copies every approved result in the batch, including approvals outside the current filter. The separate `approved.json` contains hashes and listing details. Treat it as private. No Shopify uploads occur.

## Continue later

**Batches** keeps 20 shortcuts. Name a batch with the pencil. Removing a shortcut leaves the folder on disk. Use **Open batch** to find it again.

To make a thumbnail set, filter to **Approved**, choose **Reuse cutouts** and change the layout. To try another model, choose **Run again** after changing **Local models**. Both make a new batch of matches. Running again on a reused batch starts from its cutout inputs. For the original photos, reopen the first batch.
