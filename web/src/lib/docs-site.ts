import { docsSiteFromEntries, type DocsSiteData } from "@hmziqrs/brand-core/docs-reference";
import { getCollection } from "astro:content";
import site from "../site";

export const docsPath = (id: string): string => (id === "index" ? "/docs/" : `/docs/${id}/`);

async function buildDocsSite(): Promise<DocsSiteData> {
  const entries = await getCollection("docs");
  const docs = docsSiteFromEntries(
    entries.map(({ id, data }) => ({
      id,
      locale: site.lang,
      slugPath: id,
      filePath: `${id}.md`,
      data: { title: data.title, lede: data.lede, section: data.group, order: data.order, draft: data.draft },
    })),
    {
      product: site.name,
      base: site.url,
      github: site.github ?? site.url,
      branch: "master",
      contentDir: "web/src/content/docs",
      locales: [site.lang],
    },
  );
  // why: the kit's sidebar marks a menu link with an empty slug as external, and docsHref() resolves "index" to the docs root.
  const menu = docs.menu.map((group) => ({
    ...group,
    pages: group.pages.map((link) => (link.slug === "" ? { ...link, slug: "index" } : link)),
  }));
  return { ...docs, menu, menus: { [site.lang]: menu } };
}

let cached: Promise<DocsSiteData> | undefined;

export function docsSite(): Promise<DocsSiteData> {
  cached ??= buildDocsSite();
  return cached;
}
