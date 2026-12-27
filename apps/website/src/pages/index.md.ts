import type { APIRoute } from "astro";

import * as page from "../landing";
import { markdownResponse, plainMarkdown } from "../markdown";

/** The landing page as Markdown. */
export const GET: APIRoute = () => {
  const example = page.example.map((s) => `# ${s.text}\n${s.command}`).join("\n\n");
  const groups = page.groups.map(({ name, text, commands }) => {
    const list = commands.map(
      ([command, what]) => `- [${command}](/reference/commands/#fennio-${command}): ${what}`,
    );
    return `### ${name}\n\n${text}\n\n${list.join("\n")}`;
  });
  const limits = page.limits.map(
    ({ name, text, link: [href, label] }) => `- **${name}.** ${text} [${label}](${href})`,
  );
  const agents = page.agents.map(([href, name, how]) => `- [${name}](${href}): ${how}`);

  return markdownResponse(
    plainMarkdown(
      page.title,
      page.introduction,
      [
        `## Install\n\n\`\`\`sh\n${page.install}\n\`\`\`\n\n[Other ways to install](/start/install/)`,
        `## Rename a function, and get it back\n\n\`\`\`sh\n${example}\n\`\`\``,
        `## What it does\n\n${groups.join("\n\n")}`,
        `## Know before you rely on it\n\n${limits.join("\n")}`,
        `## Connect your agent\n\n${agents.join("\n")}`,
        "All pages: https://fennio.dev/llms.txt",
      ].join("\n\n"),
    ),
  );
};
