import { feedItems, rssFeed } from "@hmziqrs/brand-core/feed";
import type { APIRoute } from "astro";
import { siteIndex } from "#src/lib/site-index";
import site from "#src/site";

export const GET: APIRoute = async () => {
  const channel = {
    title: site.feeds?.title ?? site.name,
    link: `${site.url}/blog/`,
    description: site.description,
    language: site.lang,
    selfUrl: site.feeds?.rss ?? "/feed.xml",
    author: site.author?.name,
  };
  return new Response(rssFeed(channel, feedItems(await siteIndex(), { locale: site.lang, site })), {
    headers: { "content-type": "application/rss+xml; charset=utf-8" },
  });
};
