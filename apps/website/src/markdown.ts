/** Plain Markdown versions of the pages, for agents and other programs. */

const SITE = "https://fennio.dev";

export const markdownResponse = (text: string) =>
  new Response(text, {
    headers: { "Content-Type": "text/markdown; charset=utf-8" },
  });

/** A docs page without what only the website understands. */
export function plainMarkdown(title: string, description: string, body: string) {
  const text = body
    .replace(/^<!--.*?-->\n+/gm, "")
    // Notes become quotes: `:::caution[Title]` … `:::`
    .replace(
      /^:::(\w+)(?:\[(.*)\])?\n([\s\S]*?)^:::$/gm,
      (_, kind: string, heading: string | undefined, inside: string) =>
        [`**${heading ?? kind[0].toUpperCase() + kind.slice(1)}**`, "", ...inside.trim().split("\n")]
          .map((line) => `> ${line}`.trimEnd())
          .join("\n"),
    )
    // Links to other pages lead to their Markdown versions.
    .replace(/\]\((\/[^)#]*)\/(#[^)]*)?\)/g, (_, path: string, anchor = "") =>
      `](${SITE}${path}.md${anchor})`,
    )
    .replace(/\]\((\/[^)]*)\)/g, `](${SITE}$1)`);
  return `# ${title}\n\n${description}\n\n${text.trim()}\n`;
}
