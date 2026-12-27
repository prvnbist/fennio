import starlight from "@astrojs/starlight";
import { defineConfig } from "astro/config";

export default defineConfig({
  site: "https://fennio.dev",
  integrations: [
    starlight({
      title: "fennio",
      description: "fennio, file tools for AI agents",
    }),
  ],
});
