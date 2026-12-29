import { parseMarkdown } from "@hmziqrs/brand-core/markdown/extract";
import { expect, test } from "bun:test";
import { Glob } from "bun";
import { faqBody } from "../src/lib/faq";
import { legalBody, legalPages } from "../src/lib/legal";

const root = new URL("../src/content/", import.meta.url).pathname;
const files = [...new Glob("{blog,docs}/**/*.md").scanSync(root)];
const routeOf = (file: string) => `/${file.replace(/\.md$/, "").replace(/(^|\/)index$/, "")}/`;

const anchors = new Map<string, Set<string>>(
  ["/", "/blog/", "/changelog/", "/faq/", "/privacy/", "/terms/"].map((route) => [route, new Set()]),
);
const bodies = new Map<string, string>([["/faq/", faqBody]]);
for (const doc of Object.values(legalPages)) bodies.set(`/${doc.slug}/`, legalBody(doc));

for (const file of files) {
  const body = await Bun.file(root + file).text();
  const { headings } = await parseMarkdown(body, {});
  anchors.set(routeOf(file), new Set(headings.map((heading) => heading.id)));
  bodies.set(routeOf(file), body);
}

const prose = (body: string) => body.replace(/^([ \t]*>?[ \t]*)```[\s\S]*?^\1```/gm, "");
const linksIn = (body: string) =>
  [...prose(body).matchAll(/\]\(([/#][^)\s]*)\)|^\[[^\]]+\]:\s*(\/\S+)/gm)].map((match) => match[1] ?? match[2] ?? "");

test("content is present", () => {
  expect(files.length).toBeGreaterThanOrEqual(22);
});

test.each([...bodies.keys()])("internal links on %s resolve", (route) => {
  const broken = linksIn(bodies.get(route) ?? "").filter((link) => {
    const [path = "", hash] = link.split("#");
    const target = anchors.get(path === "" ? route : path);
    return !target || (hash !== undefined && !target.has(hash));
  });
  expect(broken).toEqual([]);
});
