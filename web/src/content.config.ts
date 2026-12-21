import { createBlogSchema, createDocsSchema } from "@hmziqrs/brand-core/content-schemas";
import { glob } from "astro/loaders";
import { defineCollection } from "astro:content";

export const collections = {
  blog: defineCollection({
    loader: glob({ pattern: "**/*.md", base: "./src/content/blog" }),
    schema: createBlogSchema(),
  }),
  docs: defineCollection({
    loader: glob({ pattern: "**/*.md", base: "./src/content/docs" }),
    schema: createDocsSchema(),
  }),
};
