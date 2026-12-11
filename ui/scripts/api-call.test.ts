// SPDX-License-Identifier: AGPL-3.0-or-later
import { Worker } from "node:worker_threads";
import { afterEach, describe, expect, it } from "vitest";
import { apiCall } from "../../crates/puddle-app/e2e/api-call.mjs";

// The app's API closes a keep-alive connection idle for 10 s; this server does it after 100 ms.
const IDLE_CLOSE_MS = 100;

let server: Worker | undefined;

// An HTTP/1.1 server that answers like the API (hyper: no Keep-Alive header) and drops a connection
// that has sent nothing for IDLE_CLOSE_MS, as the API's header read timeout does. It runs on a
// thread of its own, so it closes on time while the test blocks its own event loop. The answer
// echoes the request line, the authorization and connection headers, the client port and the body.
const SERVER = `
const { createServer } = require("node:net");
const { parentPort, workerData } = require("node:worker_threads");
const server = createServer((socket) => {
  let idle;
  const arm = () => { clearTimeout(idle); idle = setTimeout(() => socket.destroy(), workerData.idleMs); };
  let buffered = "";
  socket.on("data", (chunk) => {
    buffered += chunk.toString("utf8");
    const head = buffered.indexOf("\\r\\n\\r\\n");
    if (head < 0) return;
    const lines = buffered.slice(0, head).split("\\r\\n");
    const header = (name) => lines.find((l) => l.toLowerCase().startsWith(name + ":"))?.slice(name.length + 1).trim();
    const length = Number(header("content-length") ?? 0);
    if (buffered.length < head + 4 + length) return;
    const [method, path] = lines[0].split(" ");
    const body = buffered.slice(head + 4, head + 4 + length);
    buffered = buffered.slice(head + 4 + length);
    const answer = JSON.stringify({ method, path, auth: header("authorization"), connection: header("connection"), port: socket.remotePort, body });
    socket.write("HTTP/1.1 200 OK\\r\\nContent-Type: application/json\\r\\nContent-Length: " + Buffer.byteLength(answer) + "\\r\\n\\r\\n" + answer);
    arm();
  });
  socket.on("error", () => {});
  socket.on("close", () => clearTimeout(idle));
  arm();
});
server.listen(0, "127.0.0.1", () => parentPort.postMessage(server.address().port));
`;

async function idleClosingApi(): Promise<string> {
  server = new Worker(SERVER, {
    eval: true,
    workerData: { idleMs: IDLE_CLOSE_MS },
  });
  const port = await new Promise<number>((resolve) =>
    server!.once("message", resolve),
  );
  return `http://127.0.0.1:${port}`;
}

/** What `spawnSync` does to the soak script: the event loop reads nothing for `ms`. */
function blockEventLoop(ms: number) {
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
}

afterEach(async () => {
  await server?.terminate();
  server = undefined;
});

describe("apiCall", () => {
  it("sends the token and the JSON body and parses the answer", async () => {
    const base = await idleClosingApi();
    const reply = await apiCall(
      base,
      "t0k",
      "POST",
      "/api/workspaces/w1/attach",
      { mode: "browser" },
    );
    expect(reply.status).toBe(200);
    expect(reply.json).toMatchObject({
      method: "POST",
      path: "/api/workspaces/w1/attach",
      auth: "Bearer t0k",
      body: '{"mode":"browser"}',
    });
  });

  it("answers a call made after the API closed the idle connection while the event loop was blocked", async () => {
    const base = await idleClosingApi();
    expect((await apiCall(base, "t", "GET", "/api/health")).status).toBe(200);
    blockEventLoop(IDLE_CLOSE_MS * 5);
    expect(
      (await apiCall(base, "t", "POST", "/api/workspaces/w1/attach", {}))
        .status,
    ).toBe(200);
  });

  it("opens a connection of its own for every call and asks the API to close it", async () => {
    const base = await idleClosingApi();
    const first = (await apiCall(base, "t", "GET", "/api/health")).json as {
      port: number;
      connection: string;
    };
    const second = (await apiCall(base, "t", "GET", "/api/health")).json as {
      port: number;
      connection: string;
    };
    expect(first.connection).toBe("close");
    expect(second.port).not.toBe(first.port);
  });
});
