import { llmsSectionsFromIndex, llmsText } from "@hmziqrs/brand-core/llms";
import type { APIRoute } from "astro";
import { siteIndex } from "#src/lib/site-index";
import site, { installCommand } from "#src/site";

export const GET: APIRoute = async () => {
  const { name, description, url, github = url } = site;
  const sections = [
    { title: "Install", note: `\`${installCommand}\`` },
    ...llmsSectionsFromIndex(await siteIndex(), {
      locale: site.lang,
      baseLocale: site.lang,
      links: [{ title: "GitHub", url: github, description: "Source code and issues" }],
    }),
  ];
  return new Response(llmsText({ name, description, url, sections }), {
    headers: { "content-type": "text/plain; charset=utf-8" },
  });
};
