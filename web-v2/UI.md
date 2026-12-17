# Website UI conventions

The public site lives in `web-v2`. These rules apply to every route, including the map workspace and embedded views.

## Components

- Use the local shadcn components in `src/components/ui`. Compose shared patterns in `components/common` and page-specific ones in `features`. Extend a primitive once when a new variant is needed.
- Use Button for actions, with asChild for links styled as buttons. Use a real link for navigation. Keep the correct form type and visible keyboard focus. Icon buttons need a localized accessible name.
- Use SearchField for page searches, Command for keyboard search and Select or Combobox for choices. Keep one search field per collection, with secondary filters grouped together and active choices removable.
- Use ScrollArea for bounded panels and wide tables, PanArea for drag-to-pan content, and ModalBody inside dialogs. Keep normal document scrolling. Pass scroll listeners and refs to the viewport. Keep keyboard navigation and native touch scrolling working.
- Use the shared Pager centered below results. Link to real page URLs, preserve query state and reset the page when filters change. Keep the result count with the results.
- Keep semantic structure, links, chart marks, map canvases and data visualizations in their appropriate native elements. Build their controls with the same primitives as the rest of the site.

## Layout and motion

- Use theme tokens, the shared type scale and the same page gutters. Allow flex and grid children to shrink. Wrap long identifiers and badges, keep wide tables inside their own viewport and preserve full text on detail pages.
- Keep result summaries compact. Reserve the same lines for titles and descriptions across rows. Make the full title available by keyboard and on touch.
- Reserve space for loading data, fonts, media, counts and feedback. Keep previous results during page changes. Avoid animating dimensions or position in layout. Prefer short opacity and transform transitions and respect reduced motion.
- Put every primary destination in the shared navigation definition. Include it in mobile navigation and keyboard search. Keep commands and search results keyboard accessible.

## Before merging

Run `pnpm test`, `pnpm lint` and `pnpm build` from this package. Check affected routes in light and dark themes, English, Sinhala and Tamil, at phone and desktop widths. Check cold loads on a slow connection, long labels, empty results, keyboard focus, Escape, history, copied links and reduced motion. A page must never need horizontal scrolling to reach an action.

The UI check in `pnpm test` scans TypeScript outside `components/ui` for raw form and table controls, direct Radix or cmdk imports, skeleton classes and custom scrolling utilities. It cannot verify visual fit, focus order, or the behavior of controls rendered by a third-party library. Test those in the browser.
