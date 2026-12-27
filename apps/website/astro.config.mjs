import { satteri } from "@astrojs/markdown-satteri";
import starlight from "@astrojs/starlight";
import { defineConfig } from "astro/config";

import { sections } from "./src/sections.mjs";

export default defineConfig({
  site: "https://fennio.dev",
  markdown: {
    // Would turn `--apply` in running text into a dash.
    processor: satteri({ features: { smartPunctuation: false } }),
  },
  integrations: [
    starlight({
      title: "fennio",
      description: "fennio, file tools for AI agents",
      logo: { src: "./src/assets/mark.svg", alt: "" },
      favicon: "/favicon.svg",
      social: [
        {
          icon: "github",
          label: "GitHub",
          href: "https://github.com/prvnbist/fennio",
        },
      ],
      customCss: ["./src/styles/theme.css", "./src/styles/docs.css"],
      // Takes the place of the "Edit page" link.
      components: { EditLink: "./src/components/MarkdownLink.astro" },
      routeMiddleware: "./src/route-data.ts",
      sidebar: sections.map(({ label, pages }) => ({ label, items: pages })),
    }),
  ],
});
