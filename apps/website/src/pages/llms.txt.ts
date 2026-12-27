import type { APIRoute } from "astro";
import { getEntry } from "astro:content";

import { sections } from "../sections.mjs";

export const GET: APIRoute = async () => {
  const lines = [
    "# fennio, file tools for AI agents",
    "",
    "> One command-line program and MCP server for macOS. It searches, reads and changes files, records its own changes so that they can be undone, takes checkpoints of folders, and runs commands with a time limit.",
    "",
    "On a Mac with fennio installed, `fennio guide` prints short instructions for agents.",
  ];
  for (const { label, pages } of sections) {
    lines.push("", `## ${label}`, "");
    for (const page of pages) {
      const entry = await getEntry("docs", page);
      if (!entry) throw new Error(`no page ${page}`);
      const { title, description } = entry.data;
      lines.push(`- [${title}](https://fennio.dev/${page}.md): ${description}`);
    }
  }
  return new Response(`${lines.join("\n")}\n`, {
    headers: { "Content-Type": "text/plain; charset=utf-8" },
  });
};
