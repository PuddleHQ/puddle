// SPDX-License-Identifier: AGPL-3.0-or-later
// Finds copy that explains what a screen or a rule did before a change. The UI and the user-facing docs
// say only what happens now; the history goes in the release notes.

// Phrases that only make sense against an earlier behaviour. Plain state wording such as "no longer exists"
// or "is now the default" is not in the list.
const HISTORY = [
  /\bused to\b/i,
  /\bpreviously\b/i,
  /\bformerly\b/i,
  /\banymore\b/i,
  /\b(workspaces|sets|rules|files) made before\b/i,
  /\b(older|earlier) (versions?|releases?)\b/i,
  /\bwritten by (older|earlier)\b/i,
  /\bhas been (changed|renamed|moved|replaced|removed)\b/i,
  /\bnow (runs|uses|works|opens|starts|applies|keeps|reads)\b/i,
  /\b(Puddle|it|this) no longer (does|did|keeps|uses|runs|needs|asks|shows|has|stores|waits?)\b/i,
  /\bno longer (wait|waits)\b/i,
  /\bsince (this|the) (update|version|release|upgrade)\b/i,
];

export type Finding = { line: number; phrase: string; text: string };

// Drops the comments, which may name the history, and keeps the text a user reads.
function withoutComments(source: string, markdown: boolean): string {
  if (markdown) return source;
  const blank = (m: string) => m.replace(/[^\n]/g, " ");
  return source
    .replace(/<!--[\s\S]*?-->/g, blank)
    .replace(/\/\*[\s\S]*?\*\//g, blank)
    .replace(
      /(^|[^:"'`])\/\/[^\n]*/g,
      (m, p: string) => p + blank(m.slice(p.length)),
    );
}

export function findHistoryCopy(source: string, markdown = false): Finding[] {
  const found: Finding[] = [];
  withoutComments(source, markdown)
    .split("\n")
    .forEach((text, i) => {
      for (const re of HISTORY) {
        const hit = re.exec(text);
        if (hit) found.push({ line: i + 1, phrase: hit[0], text: text.trim() });
      }
    });
  return found;
}
