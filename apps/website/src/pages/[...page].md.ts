import type { APIRoute, GetStaticPaths } from "astro";
import { type CollectionEntry, getCollection } from "astro:content";

import { markdownResponse, plainMarkdown } from "../markdown";

export const getStaticPaths = (async () =>
  (await getCollection("docs")).map((entry) => ({
    params: { page: entry.id },
    props: { entry },
  }))) satisfies GetStaticPaths;

export const GET: APIRoute<{ entry: CollectionEntry<"docs"> }> = ({ props }) => {
  const { data, body } = props.entry;
  return markdownResponse(plainMarkdown(data.title, data.description ?? "", body ?? ""));
};
