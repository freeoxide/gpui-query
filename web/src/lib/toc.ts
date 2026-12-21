import { tocFrom, type HeadingInfo } from "@hmziqrs/brand-core/scroll-spy";
import type { TocItem } from "@hmziqrs/brand-core/vocabulary";

// why: Astro collects heading text after the kit appends its "#" anchor link, so the marker has to come off here.
export const tocItems = (headings: readonly HeadingInfo[]): TocItem[] =>
  tocFrom(headings.map((heading) => ({ ...heading, text: heading.text.replace(/\s*#$/, "") })));
