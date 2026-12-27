import { defineRouteMiddleware } from "@astrojs/starlight/route-data";

export const onRequest = defineRouteMiddleware((context) => {
  const { entry, head } = context.locals.starlightRoute;

  // Other products have similar names, so page titles always say what this is.
  for (const { tag, attrs, content } of head) {
    if (tag === "meta" && attrs?.property === "og:site_name") {
      attrs.content = "fennio, file tools for AI agents";
    }
    if (tag === "title" && content) {
      head[head.findIndex((h) => h.tag === "title")].content =
        `${entry.data.title} | fennio, file tools for AI agents`;
    }
  }

  // Tells agents where the Markdown version of the page is.
  if (entry.id === "404") return;
  head.push({
    tag: "link",
    attrs: { rel: "alternate", type: "text/markdown", href: `/${entry.id}.md` },
  });
});
