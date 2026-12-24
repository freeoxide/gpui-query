import { llmsSectionsFromIndex, llmsText } from "@hmziqrs/brand-core/llms";
import type { APIRoute } from "astro";
import { siteIndex } from "#src/lib/site-index";
import site from "#src/site";

export const GET: APIRoute = async () => {
  const { name, description, url, github = url } = site;
  const sections = [
    { title: "Install", note: "`cargo add gpui-query`" },
    ...llmsSectionsFromIndex(await siteIndex(), {
      locale: site.lang,
      links: [{ title: "GitHub", url: github, description: "Source code and issues" }],
    }),
  ];
  return new Response(llmsText({ name, description, url, sections }), {
    headers: { "content-type": "text/plain; charset=utf-8" },
  });
};
