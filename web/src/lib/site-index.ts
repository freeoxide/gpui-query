import { parseMarkdown } from "@hmziqrs/brand-core/markdown/extract";
import { artFor } from "@hmziqrs/brand-core/motion/line-art";
import type { SiteEntry } from "@hmziqrs/brand-core/site-index";
import type { PostItem } from "@hmziqrs/brand-core/vocabulary";
import { getCollection, render, type CollectionEntry } from "astro:content";
import site from "#src/site";
import { docsPath } from "#src/lib/docs-site";
import { faqBody } from "#src/lib/faq";
import { legalBody, legalPages } from "#src/lib/legal";
import { pageMeta } from "#src/lib/page-meta";
import { changelogBody } from "#src/lib/release";

const LOCALES = [site.lang];

export async function blogEntries(): Promise<CollectionEntry<"blog">[]> {
  const entries = await getCollection("blog", (entry) => !entry.data.draft);
  return entries.sort((a, b) => b.data.date.localeCompare(a.data.date, site.lang));
}

export async function postItem({ id, data, body = "" }: CollectionEntry<"blog">): Promise<PostItem> {
  const { minutes } = await parseMarkdown(body);
  return {
    title: data.title,
    summary: data.description,
    date: data.date,
    updated: data.updated,
    topic: data.category,
    tags: data.tags,
    href: site.link(`/blog/${id}`),
    minutes,
    art: data.art ?? artFor(id),
  };
}

async function blogIndexEntry(entry: CollectionEntry<"blog">): Promise<SiteEntry> {
  const { id, data, body = "" } = entry;
  await render(entry);
  return {
    slug: `blog/${id}`,
    kind: "blog",
    title: data.title,
    description: data.description,
    path: `/blog/${id}/`,
    locales: LOCALES,
    body,
    html: entry.rendered?.html,
    date: data.date,
    updated: data.updated,
    topic: data.category,
    tags: data.tags,
    author: data.author,
  };
}

function docsIndexEntry({ id, data, body = "" }: CollectionEntry<"docs">): SiteEntry {
  const path = docsPath(id);
  return {
    slug: path.replace(/^\/|\/$/g, ""),
    kind: "docs",
    title: data.title,
    description: data.lede,
    path,
    locales: LOCALES,
    body,
    section: data.group,
    order: data.order,
  };
}

const page = (path: string, title: string, description: string, body: string): SiteEntry => ({
  slug: path.replace(/^\/|\/$/g, ""),
  kind: "page",
  title,
  description,
  path,
  locales: LOCALES,
  body,
});

const listLinks = (entries: readonly SiteEntry[]) =>
  entries
    .map(({ title, path, description }) => `- [${title}](${site.url}${path})${description ? `: ${description}` : ""}`)
    .join("\n");

const homeBody = (docs: readonly SiteEntry[]) =>
  `## Documentation\n\n${listLinks(docs)}\n\n## Links\n\n- [GitHub](${site.github ?? site.url}): Source code and issues\n- [Blog](${site.url}/blog/)\n- [Changelog](${site.url}/changelog/)\n- [FAQ](${site.url}/faq/)`;

async function buildSiteIndex(): Promise<readonly SiteEntry[]> {
  const posts = await Promise.all((await blogEntries()).map(blogIndexEntry));
  const docs = (await getCollection("docs", (entry) => !entry.data.draft))
    .sort((a, b) => a.data.order - b.data.order)
    .map(docsIndexEntry);
  const { blog, changelog, faq } = pageMeta;
  return [
    page("/", site.name, site.description ?? "", homeBody(docs)),
    page("/blog/", blog.title, blog.description, listLinks(posts)),
    page("/changelog/", changelog.title, changelog.description, changelogBody),
    page("/faq/", faq.title, faq.description, faqBody),
    ...Object.values(legalPages).map((doc) => page(`/${doc.slug}/`, doc.title, doc.description, legalBody(doc))),
    ...posts,
    ...docs,
  ];
}

let cached: Promise<readonly SiteEntry[]> | undefined;

export function siteIndex(): Promise<readonly SiteEntry[]> {
  cached ??= buildSiteIndex();
  return cached;
}
