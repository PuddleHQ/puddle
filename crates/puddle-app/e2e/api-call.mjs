// SPDX-License-Identifier: AGPL-3.0-or-later
// One call to the app's API on a connection of its own.
//
// The API closes a keep-alive connection that sits idle for 10 s (HEADER_READ_TIMEOUT in
// crates/puddle-api/src/server.rs). On Windows, `fetch` kept such a connection in its pool after
// the API had closed it (the socket in CLOSE_WAIT) and sent the next call on it, which failed with
// ECONNRESET while the app was fine: the soak's editor rounds after a first editor window that took
// over 10 s to show. A connection per call has nothing stale to reuse.

import { request } from "node:http";

/**
 * Sends `method path` with the bearer `token` to the API at `base` (`http://127.0.0.1:<port>`),
 * `body` as JSON when given, and resolves with the status, the body text and the body parsed as
 * JSON (undefined when it is not).
 */
export function apiCall(base, token, method, path, body, timeoutMs = 120_000) {
  const payload = body === undefined ? undefined : JSON.stringify(body);
  const headers = { Authorization: `Bearer ${token}`, Connection: "close" };
  if (payload !== undefined) {
    headers["Content-Type"] = "application/json";
    headers["Content-Length"] = Buffer.byteLength(payload);
  }
  return new Promise((resolve, reject) => {
    const req = request(new URL(path, base), { method, headers, agent: false, timeout: timeoutMs }, (res) => {
      const chunks = [];
      res.on("data", (chunk) => chunks.push(chunk));
      res.on("error", reject);
      res.on("end", () => {
        const text = Buffer.concat(chunks).toString("utf8");
        let json;
        try {
          json = JSON.parse(text);
        } catch {
          json = undefined;
        }
        resolve({ status: res.statusCode, body: text, json });
      });
    });
    req.on("timeout", () => req.destroy(new Error(`${method} ${path}: no answer in ${Math.round(timeoutMs / 1000)} s`)));
    req.on("error", reject);
    req.end(payload);
  });
}
