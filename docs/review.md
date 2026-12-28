# Review and correct a batch

Choose **Compare originals** in Review to see both photos as you scroll. Search by filename, Shopify product, handle or ID, including any listing in a group.

**Check first** puts failures and interrupted reviews first, followed by mask warnings, new masks and other warnings. **Most enlarged** sorts by scale; **Smallest subject** uses the longest trimmed side before resizing. **Name A–Z** sorts by label. Sorting changes the review order only.

## Choose what to inspect first

- **Failed**: open the card for the reason. Restore missing files before **Resume / retry**. A different model, policy or source needs a new batch.
- **Check mask**: look for clipping, specks, reflections or missing packaging. Check faded box edges and any second product removed from a plain backdrop.
- **New masks**: inspect every model or adapter result here, including those with no warnings. Look for missing parts, hands, text and background props.
- **Enlarged**: a 700 px bottle in a 2000 px photo still needs over twice its native size to reach 1700 px. Look for a sharper original or select **Keep native size**.
- **Shared**: open a result and choose **Listings**. One decision applies to all its selected placements.

## Compare and edit

![Sample bottle before and after normalization](review.png)

If detection failed, choose **Draw mask**. Outline each item and **Restore inside**. **Save mask** uses the batch standards. Find the result under **Edited**.

Open a card. **←** and **→** follow your filters and sort order. Scroll to zoom and drag to pan. Check edges against **Dark** and **White**. If a file is missing or changed, restore the original bytes and choose **Retry preview**.

In **Edit mask**, press **M** to cycle the cutout, red overlay and grayscale mask. Use **E** to erase or **R** to restore pixels from the original. Adjust the radius with **[** and **]**. **Space + drag** moves the view. **Remove piece** erases one isolated region. Even a faint connecting pixel can join two areas. Undo with **Ctrl/Cmd+Z**, redo with **Ctrl/Cmd+Shift+Z**.

Missing a carton? Choose **Trace box** (**B**) and click a contrasting part of a separate box on a plain backdrop. For touching products or complex scenes, use **Outline** (**P**) and click at least three corners.

Drag corners to adjust them. **Backspace** removes a point; **Esc** clears the outline. Restore or erase inside, or **Keep inside** to remove everything outside the outline. Include every item in a set. Each outline is one undo step.

Missing print? Choose **Fill gap** (**G**) and click the hole in the red overlay to restore enclosed pixels. If it reaches the background, use **Restore** or **Outline**. Check the edges.

**Save revision** writes new files and returns the photo to pending review. **Original mask** restores the first cutout.

## Decide and export

**A** approves; **F** flags. Repeat a key to undo that decision. Hold **Shift** with either key to advance to the next pending result.

For a group, use the checkboxes and Shift-click to select a range. Only pending, completed results are eligible. Confirm the count, warnings and listing coverage. Review recovered decisions individually.

**Export approved** verifies and copies every approved result in the batch, including approvals outside the current filter. The separate `approved.json` contains hashes and listing details. Treat it as private. No Shopify uploads occur.

## Continue later

**Batches** keeps 20 shortcuts. Name a batch with the pencil. Removing a shortcut leaves the folder on disk. Use **Open batch** to find it again.

To make a thumbnail set, filter to **Approved**, choose **Reuse cutouts** and change the layout. To try another model, choose **Run again** after changing **Local models**. Both make a new batch of matches. Running again on a reused batch starts from its cutout inputs. For the original photos, reopen the first batch.
