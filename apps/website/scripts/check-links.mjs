// Checks every internal link and anchor in the built site, in the HTML pages and
// in the Markdown versions. Fails if one leads nowhere.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const SITE = "https://fennio.dev";
const dist = fileURLToPath(new URL("../dist", import.meta.url));

const files = readdirSync(dist, { recursive: true, withFileTypes: true })
  .filter((entry) => entry.isFile())
  .map((entry) => join(entry.parentPath, entry.name).slice(dist.length));

/** The address of a built file, as a visitor would type it. */
const address = (file) => file.replace(/index\.html$/, "");

/** The built file behind an address, if there is one. */
function target(path) {
  const file = decodeURI(path);
  if (file.endsWith("/")) return existsSync(join(dist, file, "index.html")) ? `${file}index.html` : undefined;
  return files.includes(file) ? file : undefined;
}

const anchors = new Map();
function hasAnchor(file, id) {
  if (!anchors.has(file)) {
    const text = readFileSync(join(dist, file), "utf8");
    anchors.set(file, new Set([...text.matchAll(/\sid="([^"]+)"/g)].map((m) => m[1])));
  }
  return anchors.get(file).has(id);
}

const broken = [];
let checked = 0;
// The "not found" page only links to itself.
const pages = files.filter((f) => /\.(html|md|txt)$/.test(f) && f !== "/404.html");
for (const file of pages) {
  const text = readFileSync(join(dist, file), "utf8");
  const links = file.endsWith(".html")
    ? [...text.matchAll(/\s(?:href|src)="([^"]*)"/g)].map((m) => m[1].replaceAll("&amp;", "&"))
    : [...text.matchAll(/\]\(([^)\s]+)\)/g)].map((m) => m[1]);
  for (const link of links) {
    const url = new URL(link, SITE + address(file));
    if (url.origin !== SITE) continue;
    checked += 1;
    const found = target(url.pathname);
    const id = decodeURIComponent(url.hash.slice(1));
    // An anchor in a Markdown version belongs to a heading of the HTML page.
    const page = found?.endsWith(".md") ? target(`${url.pathname.slice(0, -3)}/`) : found;
    if (!found) broken.push(`${file}: ${link}`);
    else if (id && !(page && hasAnchor(page, id))) broken.push(`${file}: ${link} (no such heading)`);
  }
}

if (checked === 0) broken.push("no links found, is the site built?");
if (broken.length > 0) {
  console.error(`Broken links:\n  ${broken.join("\n  ")}`);
  process.exit(1);
}
console.log(`${checked} internal links lead somewhere`);
