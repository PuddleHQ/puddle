// SPDX-License-Identifier: AGPL-3.0-or-later
// A recorded request path as the inbox shows it. The guest chooses the path and a path can hold a
// secret (`/bot<token>/send`, `/v1/keys/<key>`), so token-like runs are hidden until the
// user asks, and a long path is cut for display. The query string is never recorded.

/** Longest path drawn before "Show full". */
export const PATH_DISPLAY_CHARS = 120;

const TOKEN_PREFIX = /^(ghp_|gho_|ghs_|sk-|xox)/;
const TOKEN_SHAPE = /^[A-Za-z0-9_-]{24,}$/;

/** A run that looks like a credential: a known prefix, or 24 or more token characters mixing letters and digits. */
export function looksSecret(segment: string): boolean {
  if (TOKEN_PREFIX.test(segment)) return true;
  return (
    TOKEN_SHAPE.test(segment) &&
    /[0-9]/.test(segment) &&
    /[A-Za-z]/.test(segment)
  );
}

export interface PathPart {
  text: string;
  secret: boolean;
}

/** A run of token characters anywhere in a segment (`bot<token>` is one run), or a known prefix and what follows it. */
const RUN = /(?:ghp_|gho_|ghs_|sk-|xox)[A-Za-z0-9_-]*|[A-Za-z0-9_-]{24,}/g;

/** The path split into plain text and secret-looking runs; every character stays in some part. */
export function pathParts(path: string): PathPart[] {
  const parts: PathPart[] = [];
  let at = 0;
  for (const match of path.matchAll(RUN)) {
    const start = match.index;
    if (!looksSecret(match[0])) continue;
    if (start > at) parts.push({ text: path.slice(at, start), secret: false });
    parts.push({ text: match[0], secret: true });
    at = start + match[0].length;
  }
  if (at < path.length) parts.push({ text: path.slice(at), secret: false });
  return parts;
}

/** The path as drawn: hidden segments as an ellipsis unless revealed; cut at the limit unless `full`. */
export function displayPath(
  path: string,
  { reveal, full }: { reveal: boolean; full: boolean },
): { text: string; hidden: boolean; cut: boolean } {
  let hidden = false;
  let text = pathParts(path)
    .map((part) => {
      if (part.secret && !reveal) {
        hidden = true;
        return "…";
      }
      return part.text;
    })
    .join("");
  const cut = !full && text.length > PATH_DISPLAY_CHARS;
  if (cut) text = `${text.slice(0, PATH_DISPLAY_CHARS)}…`;
  return { text, hidden, cut };
}
