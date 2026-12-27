// The words on the landing page, shared with its Markdown version.
import rename from "./examples/rename.sh?raw";

export const title = "fennio, file tools for AI agents";
export const headline = "File tools for AI\u00a0agents, with a way\u00a0back";
export const introduction =
  "fennio is one program for macOS that your agent uses to search, read and change files. It records the changes it makes, so you can undo them. It can also save a whole folder before risky work.";
export const install = "curl -fsSL https://fennio.dev/install.sh | sh";

/** What the files look like after each step: one letter per file. */
const steps = [
  {
    files: "ssssssss",
    text: "Saves the folder as it is now, so there is a way back whatever changes it.",
  },
  {
    files: ".f.ff.f.",
    text: "Shows the whole function around each use, to check what should change.",
  },
  {
    files: ".p.pp.p.",
    text: "Previews the new name in every file. Nothing has changed yet.",
  },
  {
    files: ".c.cc.c.",
    text: "Changes the files together, and prints the command that undoes it.",
  },
  {
    files: ".c.cc.c.",
    text: "Runs the tests and stops them after two minutes. The full output is kept.",
  },
  {
    files: "........",
    text: "The tests failed? One command puts every file back.",
  },
];

const commands = rename.trim().split("\n");
if (commands.length !== steps.length) throw new Error("rename.sh and its steps differ");
export const example = commands.map((command, i) => ({ command, ...steps[i] }));

export const groups = [
  {
    name: "Find and read",
    text: "Get the part of a file that matters. Long results are cut short, and say how to see the rest.",
    commands: [
      ["find", "Find files and folders by name"],
      ["grep", "Search inside files, with the function around each match"],
      ["view", "Read a range of lines, or one function by name"],
      ["outline", "List the functions and types in a file"],
      ["tree", "Show a folder as a tree"],
      ["info", "Show size, type, line count and hash"],
    ],
  },
  {
    name: "Change",
    text: "An edit has to match the file exactly. If it doesn't, nothing changes and the error says why.",
    commands: [
      ["edit", "Replace exact text in one file"],
      ["write", "Create a file"],
      ["replace", "Make the same change in many files, after a preview"],
      ["apply", "Make different changes that succeed or fail together"],
      ["mkdir", "Create a folder"],
      ["cp", "Copy a file or folder"],
      ["mv", "Move or rename a file or folder"],
      ["rm", "Move files or folders to the Trash"],
    ],
  },
  {
    name: "Recover and run",
    text: "Go back one change, or go back to how a whole folder was.",
    commands: [
      ["history", "List the changes made with fennio"],
      ["undo", "Revert a change"],
      ["checkpoint", "Save a folder and restore it later"],
      ["run", "Run a command with a time limit"],
      ["jobs", "Look at and stop commands in the background"],
    ],
  },
] as const;

export const limits = [
  {
    name: "Undo covers fennio's own changes",
    text: "Edits that your agent makes with its other tools are not recorded. Take a checkpoint first to cover those.",
    link: ["/guides/undo-and-checkpoints/", "Undo and checkpoints"],
  },
  {
    name: "Only fennio rm is protected",
    text: "fennio rm uses the Trash and refuses to touch important folders. Plain rm, scripts and other programs still delete for good.",
    link: ["/guides/undo-and-checkpoints/#delete-safely", "Delete safely"],
  },
  {
    name: "Commands are not held back",
    text: "fennio run is not a sandbox. A command can reach outside the folders you allow, so the MCP server leaves it off unless you turn it on.",
    link: ["/guides/running-commands/#what-run-does-not-protect", "What run does not protect"],
  },
  {
    name: "History can hold secrets",
    text: "To undo a change, fennio keeps the old contents on your Mac. That can include passwords and keys that were in those files.",
    link: ["/reference/storage-and-privacy/", "Storage and privacy"],
  },
] as const;

export const agents = [
  ["/start/claude-code/", "Claude Code", "Runs fennio in its shell"],
  ["/start/codex/", "Codex", "Runs fennio in its shell"],
  ["/start/cursor/", "Cursor", "Runs fennio in its terminal"],
  ["/start/claude-desktop/", "Claude Desktop", "Connects over MCP"],
  ["/start/your-own-agent/", "Your own agent", "Command line or MCP"],
] as const;
