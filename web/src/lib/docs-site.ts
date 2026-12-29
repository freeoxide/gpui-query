import { getCollection } from "astro:content";
import {
  docsForLocale,
  docsSearchItems,
  docsSiteFromEntries,
  type DocsSearchItem,
  type DocsSiteData,
} from "@hmziqrs/brand-core/docs-reference";
import site from "#src/site";

export const docsPath = (id: string): string => (id === "index" || id === "" ? "/docs/" : `/docs/${id}/`);

async function build(): Promise<DocsSiteData> {
  const entries = await getCollection("docs");
  return docsSiteFromEntries(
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
      github: site.github ?? "",
      branch: "master",
      contentDir: "web/src/content/docs",
      locales: [site.lang],
      trailingSlash: site.trailingSlash,
    },
  );
}

let cached: Promise<DocsSiteData> | undefined;

export function docsSite(): Promise<DocsSiteData> {
  cached ??= build();
  return cached;
}

export async function searchItems(): Promise<DocsSearchItem[]> {
  const { order, pages } = docsForLocale(await docsSite(), site.lang);
  const ordered = order.flatMap((slug) => pages[slug] ?? []);
  return docsSearchItems(ordered, site.lang, ({ slug }) => docsPath(slug));
}
